/// `a.b.c` 形式的版本号比较（缺段按 0；非数字段按 0）：-1/0/1。
pub(super) fn compare_versions(a: &str, b: &str) -> i32 {
    fn split_ver(s: &str) -> (&str, Option<&str>) {
        let s = s.trim().trim_start_matches(['v', 'V']);
        match s.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (s, None),
        }
    }
    let parse_core = |core: &str| -> Vec<u64> {
        core.split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let ((ca, pa), (cb, pb)) = (split_ver(a), split_ver(b));
    let (va, vb) = (parse_core(ca), parse_core(cb));
    let n = va.len().max(vb.len());
    for i in 0..n {
        let (x, y) = (
            va.get(i).copied().unwrap_or(0),
            vb.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return if x > y { 1 } else { -1 };
        }
    }
    match (pa, pb) {
        (None, None) => 0,
        (None, Some(_)) => 1,
        (Some(_), None) => -1,
        (Some(sa), Some(sb)) => {
            let mut ia = sa.split('.');
            let mut ib = sb.split('.');
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return 0,
                    (None, Some(_)) => return -1,
                    (Some(_), None) => return 1,
                    (Some(xa), Some(xb)) => {
                        let cmp = match (xa.parse::<u64>(), xb.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na.cmp(&nb),
                            _ => xa.cmp(xb),
                        };
                        if cmp != std::cmp::Ordering::Equal {
                            return if cmp == std::cmp::Ordering::Greater {
                                1
                            } else {
                                -1
                            };
                        }
                    }
                }
            }
        }
    }
}

/// 把 `CHANGELOG.md` 的 `## ...` 标题解析成 `(版本, 该节正文)` 列表。
/// 版本取标题里第一个 `v?数字.数字...` 形 token；无版本 token 的节跳过。
pub(super) fn parse_changelog(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut cur: Option<(String, String)> = None;
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if let Some((v, body)) = cur.take() {
                out.push((v, body));
            }
            let version = title
                .split_whitespace()
                .find_map(|tok| {
                    let t = tok.trim_matches(|c| c == '[' || c == ']' || c == '(' || c == ')');
                    let t = t.trim_start_matches('v');
                    let ok = !t.is_empty()
                        && t.chars().next().is_some_and(|c| c.is_ascii_digit())
                        && t.contains('.')
                        && t.chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
                    ok.then_some(t.to_string())
                })
                .unwrap_or_default();
            if version.is_empty() {
                cur = None;
            } else {
                cur = Some((version, String::new()));
            }
            continue;
        }
        if let Some((_, body)) = cur.as_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some((v, body)) = cur.take() {
        out.push((v, body));
    }
    out
}


/// Prefer the current executable's extracted payload to a stale installation
/// resource left by a portable/differential updater. Never return an older log
/// as though it belonged to the running version.
pub(super) fn load_changelog_sections(
    embedded_dir: Option<&std::path::Path>,
    resource_dir: Option<&std::path::Path>,
    fallback_files: &[std::path::PathBuf],
    current: &str,
    mut read: impl FnMut(&std::path::Path) -> std::io::Result<String>,
) -> Result<Vec<(String, String)>, String> {
    let current = current.trim().trim_start_matches(['v', 'V']);
    let candidates = embedded_dir.into_iter().chain(resource_dir)
        .map(|dir| dir.join("CHANGELOG.md"))
        .chain(fallback_files.iter().cloned());
    for path in candidates {
        let Ok(text) = read(&path) else { continue; };
        let sections = parse_changelog(&text);
        if sections.iter().any(|(v, body)| v == current && !body.trim().is_empty()) {
            return Ok(sections);
        }
    }
    Err(format!("更新日志缺少当前版本 {current}，请重新获取完整资源"))
}

#[cfg(test)]
mod resource_selection_tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn portable_update_prefers_current_embedded_log() {
        let install = Path::new("install");
        let bundle = Path::new("bundle");
        let sections = load_changelog_sections(Some(bundle), Some(install), &[], "4.0.5", |path| {
            Ok(if path.starts_with(bundle) {
                "## v4.0.5\ncurrent\n## v4.0.4\nprevious\n".into()
            } else {
                "## v4.0.3\nstale\n".into()
            })
        }).unwrap();
        assert_eq!(sections[0].0, "4.0.5");
        assert!(sections[0].1.contains("current"));
    }

    #[test]
    fn installed_and_development_resources_must_match_current_version() {
        let install = Path::new("install");
        let fallback = PathBuf::from("repo/CHANGELOG.md");
        let read = |path: &Path| Ok(if path == fallback.as_path() {
            "## v4.0.5\nnew\n".into()
        } else {
            "## v4.0.4\nold\n".into()
        });
        assert_eq!(
            load_changelog_sections(
                None,
                Some(install),
                std::slice::from_ref(&fallback),
                "4.0.5",
                read,
            )
            .unwrap()[0]
                .0,
            "4.0.5"
        );
        assert_eq!(load_changelog_sections(None, Some(install), &[], "4.0.4", read).unwrap()[0].0, "4.0.4");
    }

    #[test]
    fn stale_missing_or_empty_current_log_is_an_error() {
        let install = Path::new("install");
        for text in ["## v4.0.4\nold\n", "## v4.0.5\n\n", ""] {
            assert!(load_changelog_sections(None, Some(install), &[], "4.0.5",
                |_| Ok(text.into())).is_err());
        }
        assert!(load_changelog_sections(None, Some(install), &[], "4.0.5",
            |_| Err(std::io::ErrorKind::NotFound.into())).is_err());
    }
}
