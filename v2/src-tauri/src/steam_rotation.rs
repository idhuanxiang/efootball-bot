//! Windows saved-account rotation. Steam owns authentication throughout.
use std::ops::Range;

const STEAM_ID_BASE: u64 = 76561197960265728;

/// Effective run order. Never add an account that wasn't selected.
pub fn prioritize_current(ids: &mut [u32], manual_order: bool, current: u32) {
    if !manual_order {
        if let Some(index) = ids.iter().position(|id| *id == current) {
            ids[..=index].rotate_right(1);
        }
    }
}

pub fn account_order(text: &str) -> Result<Vec<u32>, String> {
    let mut ids = Vec::new();
    for item in text.split(|c: char| c.is_whitespace() || c == ',' || c == '，') {
        if item.is_empty() {
            continue;
        }
        let id = item
            .parse::<u64>()
            .ok()
            .and_then(account_id)
            .ok_or("自动换号：请输入有效的 17 位 SteamID64")?;
        if ids.contains(&id) {
            return Err("自动换号：账号不能重复".into());
        }
        ids.push(id);
    }
    if !(1..=20).contains(&ids.len()) {
        return Err("自动换号：请按顺序填写 1–20 个 SteamID64".into());
    }
    Ok(ids)
}
#[cfg(windows)]
pub fn steam_id64(id: u32) -> String {
    (STEAM_ID_BASE + u64::from(id)).to_string()
}

fn account_id(id: u64) -> Option<u32> {
    u32::try_from(id.checked_sub(STEAM_ID_BASE)?)
        .ok()
        .filter(|id| *id != 0)
}

#[derive(Debug)]
struct Field<'a> {
    value: &'a str,
    span: Range<usize>,
}
struct Kv<'a> {
    text: &'a str,
    pos: usize,
}
impl<'a> Kv<'a> {
    fn skip(&mut self) {
        loop {
            let rest = &self.text[self.pos..];
            self.pos += rest.len()
                - rest
                    .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                    .len();
            let rest = &self.text[self.pos..];
            if !rest.starts_with("//") {
                return;
            }
            self.pos += rest.find('\n').unwrap_or(rest.len());
        }
    }
    fn token(&mut self) -> Option<Field<'a>> {
        self.skip();
        let start = self.pos;
        let b = self.text.as_bytes();
        match *b.get(start)? {
            b'{' | b'}' => {
                self.pos += 1;
                Some(Field {
                    value: &self.text[start..self.pos],
                    span: start..self.pos,
                })
            }
            b'"' => {
                let mut end = start + 1;
                while let Some(ch) = b.get(end) {
                    if *ch == b'"' {
                        self.pos = end + 1;
                        return Some(Field {
                            value: &self.text[start + 1..end],
                            span: start + 1..end,
                        });
                    }
                    end += if *ch == b'\\' { 2 } else { 1 };
                }
                None
            }
            _ => None,
        }
    }
}

struct SavedUser<'a> {
    id: u32,
    login: Option<&'a str>,
    persona: Option<&'a str>,
    remember: bool,
    markers: Vec<Range<usize>>,
}

impl SavedUser<'_> {
    fn usable_login(&self) -> Option<&str> {
        self.login.filter(|n| {
            self.remember
                && !self.markers.is_empty()
                && !n.is_empty()
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
    }
}

fn parse_users(text: &str) -> Result<Vec<SavedUser<'_>>, String> {
    const INVALID: &str = "Steam 账号列表格式不受支持，未改动";
    let mut kv = Kv { text, pos: 0 };
    if kv.token().ok_or(INVALID)?.value != "users" || kv.token().ok_or(INVALID)?.value != "{" {
        return Err(INVALID.into());
    }
    let mut users: Vec<SavedUser<'_>> = Vec::new();
    loop {
        let key = kv.token().ok_or(INVALID)?;
        if key.value == "}" {
            break;
        }
        let id = key
            .value
            .parse::<u64>()
            .ok()
            .and_then(account_id)
            .ok_or(INVALID)?;
        if users.iter().any(|user| user.id == id) || kv.token().ok_or(INVALID)?.value != "{" {
            return Err(INVALID.into());
        }
        let mut user = SavedUser {
            id,
            login: None,
            persona: None,
            remember: false,
            markers: Vec::new(),
        };
        loop {
            let key = kv.token().ok_or(INVALID)?;
            if key.value == "}" {
                break;
            }
            let value = kv.token().ok_or(INVALID)?;
            if matches!(value.value, "{" | "}") {
                return Err(INVALID.into());
            }
            if key.value.eq_ignore_ascii_case("AccountName") {
                user.login = Some(value.value);
            } else if key.value.eq_ignore_ascii_case("PersonaName") {
                user.persona = Some(value.value);
            } else if key.value.eq_ignore_ascii_case("RememberPassword") {
                user.remember = value.value == "1";
            } else if key.value.eq_ignore_ascii_case("MostRecent")
                || key.value.eq_ignore_ascii_case("AutoLogin")
            {
                if !matches!(value.value, "0" | "1") {
                    return Err(INVALID.into());
                }
                user.markers.push(value.span);
            }
        }
        users.push(user);
    }
    kv.skip();
    if kv.pos != text.len() {
        return Err(INVALID.into());
    }
    Ok(users)
}

fn select_saved(text: &str, target: u32) -> Result<(String, String), String> {
    let users = parse_users(text)?;
    let name = users
        .iter()
        .find(|user| user.id == target)
        .and_then(SavedUser::usable_login)
        .ok_or("目标账号未被 Steam 记住；请先在 Steam 登录并勾选记住我")?
        .to_string();
    let mut edited = text.to_string();
    for user in users.into_iter().rev() {
        let mark = if user.id == target { "1" } else { "0" };
        for range in user.markers.into_iter().rev() {
            edited.replace_range(range, mark);
        }
    }
    Ok((name, edited))
}

fn verified_login(observed: Option<u32>, expected: u32) -> Result<bool, String> {
    match observed {
        Some(id) if id != expected => Err("Steam 登录的是其他账号，未启动游戏".into()),
        Some(_) => Ok(true),
        None => Ok(false),
    }
}

#[cfg(windows)]
#[path = "steam_rotation/platform.rs"]
mod platform;
#[cfg(windows)]
pub use platform::{active_user, list_saved, prepare_game, switch_and_launch, validate_saved};

#[cfg(test)]
mod tests {
    use super::*;
    const VDF: &str = r#"
    "users"
    {
        "76561197960265729" { "AccountName" "alpha" "RememberPassword" "1" "MostRecent" "1" "AutoLogin" "1" }
        "76561197960265730" { "AccountName" "bravo" "RememberPassword" "1" "AutoLogin" "0"
           // preserve real display names, not used for identity
           "PersonaName" "同名\"昵称" }
    }"#;
    #[test]
    fn supports_new_and_old_markers_without_rewriting_other_fields() {
        let (name, changed) = select_saved(VDF, 2).unwrap();
        assert_eq!(name, "bravo");
        assert_eq!(
            changed,
            VDF.replacen("\"MostRecent\" \"1\"", "\"MostRecent\" \"0\"", 1)
                .replacen("\"AutoLogin\" \"1\"", "\"AutoLogin\" \"0\"", 1)
                .replace(
                    "\"AccountName\" \"bravo\" \"RememberPassword\" \"1\" \"AutoLogin\" \"0\"",
                    "\"AccountName\" \"bravo\" \"RememberPassword\" \"1\" \"AutoLogin\" \"1\""
                )
        );
    }
    #[test]
    fn optional_priority_is_stable_and_never_adds_an_unselected_id() {
        let original = [2, 3, 1, 4];
        let mut ids = original;
        prioritize_current(&mut ids, true, 1);
        assert_eq!(ids, original);
        prioritize_current(&mut ids, false, 8);
        assert_eq!(ids, original);
        prioritize_current(&mut ids, false, 1);
        assert_eq!(ids, [1, 2, 3, 4]);
    }

    #[test]
    fn only_confirmed_target_can_start_the_game() {
        assert_eq!(verified_login(None, 2), Ok(false));
        assert!(verified_login(Some(1), 2).is_err());
        assert_eq!(verified_login(Some(2), 2), Ok(true));
    }

    #[test]
    fn refuses_unknown_or_unsaved_accounts_and_incomplete_config() {
        assert!(select_saved(VDF, 3).is_err());
        assert!(select_saved(
            &VDF.replace("\"RememberPassword\" \"1\"", "\"RememberPassword\" \"0\""),
            2
        )
        .is_err());
        assert!(select_saved(&VDF[..VDF.len() - 1], 2).is_err());
        assert!(account_order("76561197960265729,76561197960265729").is_err());
        assert_eq!(
            account_order("76561197960265730，\n76561197960265729").unwrap(),
            vec![2, 1]
        );
    }
}
