//! Windows saved-account rotation. Steam owns authentication throughout.
use std::{collections::HashSet, ops::Range};

pub const MIN_QUEUE_ACCOUNTS: usize = 2;
pub fn validate_start_account_count(count: usize) -> Result<(), String> {
    if count < MIN_QUEUE_ACCOUNTS {
        return Err(format!("自动换号：至少需要 {MIN_QUEUE_ACCOUNTS} 个有效 Steam 账号（当前 {count} 个）"));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn queue_account_count_boundaries() {
    for count in [0, 1, 2, 4, 5, 20, 25] {
        assert_eq!(validate_start_account_count(count).is_ok(), count >= 2);
    }
    let keys = (1..=25).map(|id| (STEAM_ID_BASE + id).to_string()).collect::<Vec<_>>();
    assert_eq!(account_order(&keys.join(",")).unwrap(), (1..=25).collect::<Vec<_>>());
    let (valid, skipped) = retain_remembered(vec![9, 2], &[2]);
    assert_eq!(skipped, vec![9]);
    assert!(validate_start_account_count(valid.len()).is_err());
    let (valid, _) = retain_remembered(vec![9, 2, 3, 4, 5], &[2, 3, 4, 5]);
    assert_eq!(valid, vec![2, 3, 4, 5]);
    assert!(validate_start_account_count(valid.len()).is_ok());
}

/// An existing game window does not establish account ownership.
#[cfg(any(windows, test))]
fn prepare_fresh_game(
    mut verify: impl FnMut() -> Result<(), String>,
    close_existing: impl FnOnce() -> Result<(), String>,
    launch: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    verify()?;
    close_existing()?;
    verify()?;
    launch()
}

#[cfg(test)]
#[test]
fn fresh_game_never_reuses_old_window_or_launches_after_failed_close_or_identity_change() {
    use std::cell::{Cell, RefCell};
    for fail_at in [None, Some("first verification"), Some("close"), Some("second verification")] {
        let steps = RefCell::new(Vec::new());
        let previously_verified = Cell::new(false);
        let step = |stage: &'static str| {
            steps.borrow_mut().push(stage);
            if Some(stage) == fail_at { Err(stage.to_owned()) } else { Ok(()) }
        };
        let outcome = prepare_fresh_game(
            || step(if previously_verified.replace(true) { "second verification" } else { "first verification" }),
            || step("close"),
            || step("launch"),
        );
        let all = ["first verification", "close", "second verification", "launch"];
        let expected = fail_at.and_then(|fail| all.iter().position(|s| *s == fail)).map_or(all.len(), |i| i + 1);
        assert_eq!(steps.into_inner(), all[..expected]);
        assert_eq!(outcome.err().as_deref(), fail_at);
    }
}

const STEAM_ID_BASE: u64 = 76561197960265728;

/// Keep the selected, currently logged-in account first. When logged out,
/// or when that identity is not selected, preserve the saved order.
pub fn prioritize_current(ids: &mut [u32], current: Option<u32>) {
    if let Some(index) = current.and_then(|id| ids.iter().position(|candidate| *candidate == id)) {
        ids[..=index].rotate_right(1);
    }
}

#[cfg(any(windows, test))]
fn reuse_game_or_launch(
    mut verify: impl FnMut() -> Result<(), String>,
    game_running: impl FnOnce() -> Result<bool, String>,
    wait_for_window: impl FnOnce() -> Result<(), String>,
    launch: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    verify()?;
    if game_running()? {
        wait_for_window()?;
    } else {
        verify()?;
        launch()?;
    }
    verify()
}

/// Stable separation of selected accounts; never enroll an unselected identity.
pub fn retain_remembered(ids: Vec<u32>, remembered: &[u32]) -> (Vec<u32>, Vec<u32>) {
    ids.into_iter().partition(|id| remembered.contains(id))
}

pub fn account_order(text: &str) -> Result<Vec<u32>, String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for item in text.split(|c: char| c.is_whitespace() || c == ',' || c == '，') {
        if item.is_empty() {
            continue;
        }
        let id = item
            .parse::<u64>()
            .ok()
            .and_then(account_id)
            .ok_or("自动换号：请输入有效的 17 位 SteamID64")?;
        if !seen.insert(id) {
            return Err("自动换号：账号不能重复".into());
        }
        ids.push(id);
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
    has_auto_login_field: bool,
    close_at: usize,
}

impl SavedUser<'_> {
    fn usable_login(&self) -> Option<&str> {
        self.login.filter(|n| {
            self.remember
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
            has_auto_login_field: false,
            close_at: 0,
        };
        loop {
            let key = kv.token().ok_or(INVALID)?;
            if key.value == "}" {
                user.close_at = key.span.start;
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
                || key.value.eq_ignore_ascii_case("AllowAutoLogin")
            {
                if !matches!(value.value, "0" | "1") {
                    return Err(INVALID.into());
                }
                user.has_auto_login_field |= !key.value.eq_ignore_ascii_case("MostRecent");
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
        if !user.has_auto_login_field && user.id == target {
            edited.insert_str(user.close_at, "\n\t\t\"AutoLogin\"\t\"1\"\n\t");
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginProgress {
    Wait,
    Confirmed,
    NotConfirmed,
}

/// Only a running Steam client without a verified login can be skipped.
/// A wrong identity, a dead client or a surprise game are hard stops.
fn check_login_progress(
    observed: Option<u32>,
    target: u32,
    deadline: bool,
    steam_running: bool,
    game_running: bool,
) -> Result<LoginProgress, String> {
    if verified_login(observed, target)? {
        if game_running {
            return Err("游戏在登录核验前已自行启动，未恢复任务".into());
        }
        return Ok(LoginProgress::Confirmed);
    }
    if !deadline {
        return Ok(LoginProgress::Wait);
    }
    if !steam_running {
        return Err("Steam 客户端未成功启动，停止换号".into());
    }
    if game_running {
        return Err("Steam 登录未核验但游戏正在运行，停止换号".into());
    }
    Ok(LoginProgress::NotConfirmed)
}

#[cfg(windows)]
pub enum SwitchOutcome {
    GameStarted,
    LoginNotConfirmed,
}

#[cfg(any(windows, test))]
fn read_cached_avatar_png(dir: &std::path::Path, id: &str) -> Option<Vec<u8>> {
    use std::{fs, io::Read};
    const MAX_BYTES: u64 = 512 * 1024;
    if id.len() != 17
        || !id.bytes().all(|b| b.is_ascii_digit())
        || account_id(id.parse().ok()?).is_none()
    {
        return None;
    }
    let root = fs::canonicalize(dir).ok()?;
    let path = fs::canonicalize(root.join(format!("{id}.png"))).ok()?;
    if path.parent()? != root || !fs::metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES || bytes.get(..16)? != b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    ((1..=1024).contains(&width) && (1..=1024).contains(&height)).then_some(bytes)
}

#[cfg(windows)]
#[path = "steam_rotation/platform.rs"]
mod platform;
#[cfg(windows)]
pub use platform::{
    active_user, cached_avatar, list_saved, prepare_game, prepare_current_game, remembered_ids, switch_and_launch,
    SteamInputSession,
};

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
    fn remember_state_is_independent_of_autologin_and_most_recent() {
        let legacy = VDF.replace("AutoLogin", "AllowAutoLogin");
        let (_, switched) = select_saved(&legacy, 2).unwrap();
        assert!(switched.contains("\"AllowAutoLogin\" \"1\""));
        let stale = VDF.replace("\"RememberPassword\" \"1\"", "\"RememberPassword\" \"0\"");
        assert!(select_saved(&stale, 1).is_err());
        let no_auto = VDF.replace(" \"AutoLogin\" \"0\"", "");
        let (_, regenerated) = select_saved(&no_auto, 2).unwrap();
        let users = parse_users(&regenerated).unwrap();
        assert!(users[1].has_auto_login_field);
    }

    #[test]
    fn dropping_unremembered_accounts_keeps_relative_order() {
        assert_eq!(
            retain_remembered(vec![9, 2, 7, 3], &[3, 2, 8]),
            (vec![2, 3], vec![9, 7])
        );
        assert_eq!(retain_remembered(vec![3, 9], &[]), (vec![], vec![3, 9]));
    }

    #[test]
    fn current_priority_is_stable_and_never_adds_an_unselected_id() {
        let original = [2, 3, 1, 4];
        let mut ids = original;
        prioritize_current(&mut ids, None);
        assert_eq!(ids, original);
        prioritize_current(&mut ids, Some(8));
        assert_eq!(ids, original);
        prioritize_current(&mut ids, Some(1));
        assert_eq!(ids, [1, 2, 3, 4]);
    }

    #[test]
    fn reuse_waits_for_the_open_game_and_launches_only_if_missing() {
        use std::cell::RefCell;
        for running in [true, false] {
            let actions = RefCell::new(Vec::new());
            reuse_game_or_launch(
                || { actions.borrow_mut().push("verify"); Ok(()) },
                || Ok(running),
                || { actions.borrow_mut().push("wait"); Ok(()) },
                || { actions.borrow_mut().push("launch"); Ok(()) },
            ).unwrap();
            let expected = if running { &["verify", "wait", "verify"][..] }
                else { &["verify", "verify", "launch", "verify"][..] };
            assert_eq!(actions.into_inner(), expected);
        }
        assert!(reuse_game_or_launch(
            || Err("Steam 账号已变化".into()),
            || panic!("must not inspect or use a game after identity verification fails"),
            || panic!("must not reuse a game after identity verification fails"),
            || panic!("must not launch after identity verification fails"),
        ).is_err());
    }

    #[test]
    fn avatar_cache_only_accepts_bounded_png_for_an_exact_steam_id() {
        let root = std::env::temp_dir().join(format!("efb-avatar-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let id = "76561197960265729";
        let file = root.join(format!("{id}.png"));
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x40\0\0\0\x40";
        std::fs::write(&file, png).unwrap();
        assert_eq!(
            read_cached_avatar_png(&root, id).as_deref(),
            Some(png.as_slice())
        );
        assert!(read_cached_avatar_png(&root, "../76561197960265729").is_none());
        assert!(read_cached_avatar_png(&root, "76561197960265730").is_none());
        let mut oversized = png.to_vec();
        oversized[16..20].copy_from_slice(&4096_u32.to_be_bytes());
        std::fs::write(&file, oversized).unwrap();
        assert!(read_cached_avatar_png(&root, id).is_none());
        std::fs::write(file, b"<svg />").unwrap();
        assert!(read_cached_avatar_png(&root, id).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unverified_login_skips_only_after_deadline_and_wrong_account_stops() {
        use LoginProgress::*;
        assert_eq!(check_login_progress(None, 2, false, true, false), Ok(Wait));
        assert_eq!(
            check_login_progress(None, 2, true, true, false),
            Ok(NotConfirmed)
        );
        assert!(check_login_progress(Some(1), 2, true, true, false).is_err());
        assert!(check_login_progress(None, 2, true, false, false).is_err());
        assert!(check_login_progress(None, 2, true, true, true).is_err());
        assert!(check_login_progress(Some(2), 2, true, true, true).is_err());
        assert_eq!(
            check_login_progress(Some(2), 2, false, true, false),
            Ok(Confirmed)
        );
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
