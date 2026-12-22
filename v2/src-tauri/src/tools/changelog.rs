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

