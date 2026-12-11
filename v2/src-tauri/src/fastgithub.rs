//! FastGithub hosts 优化核心（G28，C# `FastGithubKernel` 的核心逻辑移植）。
//!
//! 21 个域名完整列表（以内核为准）：上游 Yoolk233/FastGithub v1.2.0
//! `Core/Config.cs` 的 `Domains`（与 v1.2.2 同一份列表，已逐项核对）；
//! 内核包 SHA256 与 C# `FastGithubKernel.AssetSha256` 一致（`6c87cb9d…`），
//! 解包后 exe SHA256 与 `ExeSha256`（`c29a97f9…`）一致。候选 IP 池同为
//! 该文件的 `Pool()`，按域名查表、未列出的域名落默认池
//!（`185.199.108/109/110/111.133`，githubusercontent 系）。
//! 测速候选 = DNS 解析结果 + 修复池；只有真的替换/删除才写 hosts
//!（C# `SaveCache` 同款：无变化不写盘）。
//!
//! - 测速：TCP 建连 :443，1500ms 超时，并行；
//! - 校验：`curl --resolve <host>:443:<ip> https://<host><path>`，
//!   只算 2xx/3xx 为可用（C# `HostCheck.Ok` 同款，404 黑节点要换 IP 或摘掉）；
//! - 写 hosts：标记段 `# ==== FastGithub BEGIN (auto generated) ====` …
//!   `# ==== FastGithub END ====`
//!   （`#FG# ` 前缀，旧版 GitHub optimize 段一并清理）；
//! - 权限：写 hosts 需管理员/root，无权限返回明确错误；
//! - 测速部分跨平台可做，写 hosts 在 Linux 上需 root（`/etc/hosts`）。
//!
//! 测速表仍按原版只显示 5 行（D1 定论）：`NetworkToolkit.MeasureHosts`
//! 的 5 个域名（konami.net、efootball.konami.net、github.com、
//! api.github.com、raw.githubusercontent.com）；21 个是内核一键加速的
//! 域名数，不要把 21 行全摊到表上。

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// 测速线程 panic 的累计次数（P2-12：与“真不通”分开计数，排障时可区分；
/// `speedtest_thread_panics()` 读它）。
static SPEEDTEST_THREAD_PANICS: AtomicU64 = AtomicU64::new(0);

/// 测速线程 panic 的累计次数（P2-12）。
/// 诊断计数器：当前只被单测读它；生产代码用 `MeasureOutcome::ThreadPanic` 分流处理
///（见 `apply` 里每域的 notes），这里不另接调用方。
#[allow(dead_code)]
#[must_use]
pub fn speedtest_thread_panics() -> u64 {
    SPEEDTEST_THREAD_PANICS.load(Ordering::SeqCst)
}

/// hosts 标记段（与 C# `MarkBegin/MarkEnd` 一字不差）。
pub const MARK_BEGIN: &str = "# ==== FastGithub BEGIN (auto generated) ====";
pub const MARK_END: &str = "# ==== FastGithub END ====";
/// 旧版 GitHub optimize 段的标记（清理用，C# `LegacyBegin/LegacyEnd`）。
pub const LEGACY_BEGIN: &str = "# ==== GitHub optimize BEGIN ====";
pub const LEGACY_END: &str = "# ==== GitHub optimize END ====";

/// 内核接管的 21 个域名 + 校验路径（上游 Yoolk233/FastGithub v1.2.0
/// `Core/Config.cs` 的 `Domains`，顺序与内核一致）。
/// 校验路径：C# `CriticalHosts` 口径——raw.githubusercontent.com 用
/// `/dotnet/runtime/main/README.md`（根路径常年 404，会把好节点误判
/// 为黑节点），其余域名用 `/`。
pub const KERNEL_DOMAINS: &[(&str, &str)] = &[
    ("github.com", "/"),
    ("api.github.com", "/"),
    (
        "raw.githubusercontent.com",
        "/dotnet/runtime/main/README.md",
    ),
    ("gist.github.com", "/"),
    ("gist.githubusercontent.com", "/"),
    ("codeload.github.com", "/"),
    ("objects.githubusercontent.com", "/"),
    ("avatars.githubusercontent.com", "/"),
    ("avatars0.githubusercontent.com", "/"),
    ("avatars1.githubusercontent.com", "/"),
    ("camo.githubusercontent.com", "/"),
    ("user-images.githubusercontent.com", "/"),
    ("private-user-images.githubusercontent.com", "/"),
    ("cloud.githubusercontent.com", "/"),
    ("media.githubusercontent.com", "/"),
    ("raw.github.com", "/"),
    ("github.githubassets.com", "/"),
    ("github.io", "/"),
    ("pages.github.com", "/"),
    ("education.github.com", "/"),
    ("uploads.github.com", "/"),
];

/// 测速表固定 5 行（D1 定论，C# `NetworkToolkit.MeasureHosts`）：
/// 21 个是内核一键加速的域名数，测速表只列这 5 个；5 个域名都在
/// `KERNEL_DOMAINS` 里（见单测），前端 `GithubSpeedPage.tsx` 的
/// `SPEED_DOMAINS` 与此同款。
///
/// 内核候选 IP 池（上游 Yoolk233/FastGithub v1.2.0 `Core/Config.cs` 的
/// `Pool()` 原样移植；未列出的域名落默认池）。
#[must_use]
pub fn repair_pool(host: &str) -> &'static [&'static str] {
    match host {
        "github.com" => &[
            "20.27.177.113",
            "20.27.177.115",
            "20.27.177.116",
            "20.233.83.145",
            "140.82.112.3",
            "140.82.113.3",
            "140.82.114.3",
            "4.237.22.38",
            "20.200.245.247",
            "20.207.73.82",
            "20.26.156.215",
        ],
        "api.github.com" => &[
            "20.205.243.168",
            "20.27.177.116",
            "140.82.112.6",
            "140.82.113.6",
            "140.82.114.6",
            "140.82.116.6",
        ],
        "codeload.github.com" => &[
            "20.205.243.165",
            "20.27.177.115",
            "140.82.112.9",
            "140.82.113.9",
            "140.82.114.9",
        ],
        "gist.github.com" => &[
            "20.205.243.166",
            "20.205.243.167",
            "20.27.177.113",
            "140.82.112.3",
            "140.82.113.3",
            "140.82.114.3",
            "20.200.245.247",
        ],
        "education.github.com" => &["140.82.114.22", "140.82.113.21"],
        "uploads.github.com" => &["20.205.243.161"],
        "github.githubassets.com" => &[
            "185.199.108.215",
            "185.199.109.215",
            "185.199.110.215",
            "185.199.111.215",
        ],
        "github.io" | "pages.github.com" => &[
            "185.199.108.153",
            "185.199.109.153",
            "185.199.110.153",
            "185.199.111.153",
        ],
        _ => &[
            "185.199.108.133",
            "185.199.109.133",
            "185.199.110.133",
            "185.199.111.133",
        ],
    }
}

/// 测速超时（C# `ProbeTimeout` 口径）。
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
/// 校验超时（C# `CurlTimeoutSeconds=10`）。
pub const VERIFY_TIMEOUT_SECS: u64 = 10;

/// Windows 目录（P2-24）：依次读 `%SystemRoot%`、`%windir%`，再调系统 API
/// `GetWindowsDirectoryW`；都取不到返回 `None`，调用方诚实报错，
/// 不再硬编码 `C:\Windows`（系统盘非 C 盘的机器会找错位置）。
#[cfg(target_os = "windows")]
fn windows_dir() -> Option<PathBuf> {
    for var in ["SystemRoot", "windir"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Some(PathBuf::from(v));
            }
        }
    }
    use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
    let mut buf = [0u16; 260];
    let len = unsafe { GetWindowsDirectoryW(Some(&mut buf)) };
    if len == 0 || len as usize >= buf.len() {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..len as usize]);
    if s.trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

/// hosts 文件路径（Windows：`%SystemRoot%\System32\drivers\etc\hosts`；Linux：`/etc/hosts`）。
/// Windows 目录无法确定时返回 `None`（P2-24：调用方诚实报错，不硬编码盘符）。
#[must_use]
pub fn hosts_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows_dir().map(|sysroot| {
            sysroot
                .join("System32")
                .join("drivers")
                .join("etc")
                .join("hosts")
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        Some(PathBuf::from("/etc/hosts"))
    }
}

/// 从 hosts 文本里读出标记段内的域名→IP（无段返回空 map）。
#[must_use]
pub fn parse_block(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim_start_matches('\u{feff}').trim();
        if t == MARK_BEGIN {
            inside = true;
            continue;
        }
        if t == MARK_END {
            break;
        }
        if !inside || t.starts_with('#') || t.is_empty() {
            continue;
        }
        let parts: Vec<&str> = t.split_whitespace().collect();
        if parts.len() >= 2 {
            map.insert(parts[1].to_string(), parts[0].to_string());
        }
    }
    map
}

/// 剥掉完整的受管段，不改变其他行、换行或 UTF-8 BOM。
/// 不成对、串用或嵌套的标记都拒绝修改，绝不猜测受管范围。
pub fn strip_block(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut expected_end = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start_matches('\u{feff}').trim();
        match t {
            MARK_BEGIN | LEGACY_BEGIN if expected_end.is_none() => {
                if line.starts_with('\u{feff}') {
                    out.push('\u{feff}');
                }
                expected_end = Some(if t == MARK_BEGIN { MARK_END } else { LEGACY_END });
            }
            MARK_END | LEGACY_END if expected_end == Some(t) => expected_end = None,
            MARK_BEGIN | LEGACY_BEGIN | MARK_END | LEGACY_END => {
                return Err("hosts 受管标记不成对或嵌套，已保留原文件".into());
            }
            _ if expected_end.is_none() && !t.starts_with("#FG#") => out.push_str(line),
            _ => {}
        }
    }
    if expected_end.is_some() {
        return Err("hosts 受管段缺少结束标记，已保留原文件".into());
    }
    Ok(out)
}

fn read_hosts_for_change(path: &std::path::Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|e| format!("无法读取或解码 hosts（{}），未改动原文件：{e}", path.display()))
}

fn replace_hosts(path: &std::path::Path, contents: &str) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("tmp-fg-{}-{id}", std::process::id()));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&temp)
        .map_err(|e| format!("无法创建 hosts 临时文件（{}）：{e}", temp.display()))?;
    let prepared = file.write_all(contents.as_bytes()).and_then(|()| file.sync_all());
    drop(file); // Windows 应先关闭句柄再替换
    let result = prepared.and_then(|()| std::fs::rename(&temp, path));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("写入或替换 hosts 失败（{}）：{e}", path.display()));
    }
    Ok(())
}

/// 生成标记段文本（域名按字母序，稳定可 diff）。
#[must_use]
pub fn build_block(map: &HashMap<String, String>) -> String {
    let mut lines = vec![MARK_BEGIN.to_string()];
    let mut hosts: Vec<_> = map.iter().collect();
    hosts.sort();
    for (host, ip) in hosts {
        lines.push(format!("{ip} {host} #FG#"));
    }
    lines.push(MARK_END.to_string());
    lines.join("\n") + "\n"
}

/// 修复池候选里挑一个可用的：按 (可用, 延迟) 排序，取最快可用；全不可用返回 None。
#[must_use]
pub fn pick_repair_candidate(checks: &[(&str, Option<u64>)]) -> Option<String> {
    let mut ok: Vec<(&str, u64)> = checks
        .iter()
        .filter_map(|(ip, ms)| ms.map(|m| (*ip, m)))
        .collect();
    ok.sort_by_key(|(_, ms)| *ms);
    ok.first().map(|(ip, _)| ip.to_string())
}

/// TCP 测速一个候选 IP（:443，超时 `PROBE_TIMEOUT`）。返回 `Some(毫秒)` 或 `None`。
fn probe_ip(ip: &str, port: u16) -> Option<u64> {
    use std::net::{SocketAddr, TcpStream};
    let addr: SocketAddr = format!("{ip}:{port}").parse().ok()?;
    let start = Instant::now();
    TcpStream::connect_timeout(&addr, PROBE_TIMEOUT).ok()?;
    Some(start.elapsed().as_millis() as u64)
}

/// 单域名测速结果（P2-12：测速线程 panic 与“真不通”是两种状态，分开计数/展示）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeasureOutcome {
    /// 测到可用 IP（最快 IP，延迟 ms）。
    Ok(String, u64),
    /// 候选全部真不通（DNS/TCP 失败）。
    Unreachable,
    /// 有候选的测速线程 panic（无一测到可用 IP；见日志与 `speedtest_thread_panics()`）。
    ThreadPanic,
}

/// 对一个域名测速：DNS 解析候选 + 修复池候选并行测，取最快可用 IP。
/// 返回 [`MeasureOutcome`]；全不可用时区分“真不通”与“测速线程 panic”。
pub fn measure_host(host: &str) -> MeasureOutcome {
    let mut candidates: Vec<String> = Vec::new();
    // DNS 解析（v2-net：8s 上限，失败即空）。
    for ip in v2_net::resolve_domain_timeout(host, Duration::from_secs(8)) {
        candidates.push(ip.to_string());
    }
    for ip in repair_pool(host) {
        candidates.push(ip.to_string());
    }
    candidates.sort();
    candidates.dedup();
    if candidates.is_empty() {
        return MeasureOutcome::Unreachable;
    }
    let mut panics = 0u32;
    let results = probe_candidates(host, &candidates, &mut panics, |ip| probe_ip(ip, 443));
    let mut ok: Vec<(String, u64)> = results
        .into_iter()
        .filter_map(|(ip, ms)| ms.map(|m| (ip, m)))
        .collect();
    ok.sort_by_key(|(_, ms)| *ms);
    match ok.into_iter().next() {
        Some((ip, ms)) => MeasureOutcome::Ok(ip, ms),
        None if panics > 0 => MeasureOutcome::ThreadPanic,
        None => MeasureOutcome::Unreachable,
    }
}

/// 并行测一批候选 IP（每 IP 一个线程；`probe` 为单 IP 测速函数）。
/// 返回 `(IP, 延迟)` 列表与 panic 的线程数（P2-12：panic 的线程单独计数，
/// 不与“真不通”混淆；`host` 只用于日志）。
fn probe_candidates<F>(
    host: &str,
    candidates: &[String],
    panics: &mut u32,
    probe: F,
) -> Vec<(String, Option<u64>)>
where
    F: Fn(&str) -> Option<u64> + Sync,
{
    // 测速闭包要分给 N 个线程：直接捕获 `probe` 会被 `move` 闭包按值搬走
    //（`FnMut` 的 map 里搬一次就没了，E0507）。只搬共享引用（`&F` 是 Copy），
    // 线程间共享读——`F: Sync` 已保证这点。
    let probe = &probe;
    std::thread::scope(|s| {
        candidates
            .iter()
            .map(|ip| {
                let ip = ip.clone();
                (
                    ip.clone(),
                    s.spawn(move || (ip.clone(), probe(&ip))),
                )
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(ip, h)| {
                h.join().unwrap_or_else(|payload| {
                    // P2-12：测速线程 panic 不是“不通”——记日志（域名+IP+panic 文本）
                    // 并单独计数，排障时能与真不通区分。
                    *panics += 1;
                    SPEEDTEST_THREAD_PANICS.fetch_add(1, Ordering::SeqCst);
                    crate::file_log::write(
                        "warn",
                        &format!(
                            "FastGithub 测速线程 panic（域名 {host}，IP {ip}）：{}；该 IP 按未测处理",
                            panic_payload_text(&payload)
                        ),
                    );
                    (String::new(), None)
                })
            })
            .collect()
    })
}

/// 线程 join 失败时 panic 负载的可读文本（`&str` / `String` 常见两种）。
fn panic_payload_text(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "未知 panic".to_string()
    }
}

/// 真实 HTTPS 验收（C# `HostCheck`）：`curl --resolve host:443:ip`，
/// 只算 2xx/3xx 为可用。返回 `(可用, http 状态码或错误)`。
/// curl 在这里保留：`--resolve` 钉 IP 直连 + SNI/证书校验，ureq 没有
/// 等价接口；但必须加 `CREATE_NO_WINDOW`，否则每次验收都闪一个
/// 空白 curl.exe 控制台窗口。
pub fn check_host(host: &str, ip: &str, path: &str) -> (bool, String) {
    let mut cmd = Command::new("curl");
    v2_core::hide_console_window(&mut cmd);
    let out = cmd
        .args([
            "-sS",
            "--max-time",
            &VERIFY_TIMEOUT_SECS.to_string(),
            "-o",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "-w",
            "%{http_code}",
            "--resolve",
            &format!("{host}:443:{ip}"),
            &format!("https://{host}{path}"),
        ])
        .output();
    match out {
        Ok(o) => {
            let code = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let ok = code.starts_with('2') || code.starts_with('3');
            (ok, code)
        }
        Err(e) => (false, format!("curl 不可用：{e}")),
    }
}

/// 写 hosts：读 → 剥旧段 → 追加新段 → 原子替换（同目录 tmp + rename）。
/// 无变化时不写盘。无权限时返回明确错误（Windows 需管理员，Linux 需 root）。
pub fn write_block(map: &HashMap<String, String>) -> Result<String, String> {
    let path = hosts_path()
        .ok_or_else(|| "无法确定 Windows 目录（SystemRoot 未设置），写 hosts 失败".to_string())?;
    let old = read_hosts_for_change(&path)?;
    let mut text = strip_block(&old)?;
    if &parse_block(&old) == map {
        return Ok("hosts 已是最新，无需写入".to_string());
    }
    if !text.is_empty() && text != "\u{feff}" && !text.ends_with('\n') {
        text.push('\n');
    }
    let block = build_block(map);
    if old.contains("\r\n") {
        text.push_str(&block.replace('\n', "\r\n"));
    } else {
        text.push_str(&block);
    }
    replace_hosts(&path, &text)?;
    flush_dns();
    Ok(format!(
        "已写入 {} 条 hosts 映射（{}）",
        map.len(),
        path.display()
    ))
}

/// 刷新 DNS 缓存（Windows：`ipconfig /flushdns`；Linux：尽力而为，失败忽略）。
/// ipconfig 是控制台程序：不加 `CREATE_NO_WINDOW` 会闪一个黑窗口。
fn flush_dns() {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("ipconfig");
        v2_core::hide_console_window(&mut cmd);
        let _ = cmd.args(["/flushdns"]).output();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = Command::new("resolvectl").args(["flush-caches"]).output();
    }
}

/// 测速 + 写 hosts（设置页“应用优化”）。
/// 返回 `(写入条数, 每域名耗时说明)`；全部测不到时返回 Err。
/// 按内核 21 个域名全量测速（单域名最坏 DNS 8s + 多 IP 并行测速，
/// 21 个域名最长数分钟，与 C# 内核 `--apply` 4 分钟超时同量级）。
pub fn apply() -> Result<(usize, Vec<String>), String> {
    let mut map: HashMap<String, String> = HashMap::new();
    let mut notes: Vec<String> = Vec::new();
    for (host, _) in KERNEL_DOMAINS {
        match measure_host(host) {
            MeasureOutcome::Ok(ip, ms) => {
                notes.push(format!("{host} → {ip}（{ms}ms）"));
                map.insert(host.to_string(), ip);
            }
            MeasureOutcome::Unreachable => {
                notes.push(format!("{host} → 测速失败（跳过）"))
            }
            MeasureOutcome::ThreadPanic => {
                notes.push(format!("{host} → 测速线程异常（跳过，见日志）"))
            }
        }
    }
    if map.is_empty() {
        return Err("21 个域名全部测速失败（网络不通或 DNS 失败），未写 hosts".to_string());
    }
    let msg = write_block(&map)?;
    notes.push(msg);
    Ok((map.len(), notes))
}

/// 校验修复（设置页“验证/修复”）：逐个 hosts 标记段里的域名用
/// `curl --resolve` 真实验收；失败的换修复池候选（最快 <1200ms 优先），
/// 候选全不行就摘掉该域名；只有真的替换/删除才写 hosts
///（C# `RepairFailedHostsAsync` 同款）。按标记段里实际有的域名走，
/// 不只限 4 个关键域名——21 个域名加速后段里有 21 条，都要验。
pub fn verify_and_repair() -> Result<(usize, Vec<String>), String> {
    let path = hosts_path()
        .ok_or_else(|| "无法确定 Windows 目录（SystemRoot 未设置），校验 hosts 失败".to_string())?;
    let old = read_hosts_for_change(&path)?;
    strip_block(&old)?;
    let mut map = parse_block(&old);
    if map.is_empty() {
        return Err("hosts 里没有 FastGithub 标记段，先点“应用优化”".to_string());
    }
    let mut notes: Vec<String> = Vec::new();
    let mut changed = false;
    // 标记段里的域名逐个验（排序后稳定）；校验路径按内核表查，未列出的用 `/`。
    let mut hosts: Vec<String> = map.keys().cloned().collect();
    hosts.sort();
    for host in &hosts {
        let Some(ip) = map.get(host).cloned() else {
            continue;
        };
        let check_path = KERNEL_DOMAINS
            .iter()
            .find(|(h, _)| *h == host.as_str())
            .map(|(_, p)| *p)
            .unwrap_or("/");
        let (ok, code) = check_host(host, &ip, check_path);
        if ok {
            notes.push(format!("{host} {ip} 正常（HTTP {code}）"));
            continue;
        }
        // 换修复池候选：先测速，取最快可用的。
        let pool = repair_pool(host);
        let checks: Vec<(&str, Option<u64>)> =
            pool.iter().map(|ip| (*ip, probe_ip(ip, 443))).collect();
        match pick_repair_candidate(&checks) {
            Some(new_ip) => {
                let (ok2, code2) = check_host(host, &new_ip, check_path);
                if ok2 {
                    map.insert(host.to_string(), new_ip.clone());
                    changed = true;
                    notes.push(format!(
                        "{host} {ip} 失效（HTTP {code}）→ 已换 {new_ip}（HTTP {code2}）"
                    ));
                } else {
                    map.remove(host);
                    changed = true;
                    notes.push(format!(
                        "{host} {ip} 失效且候选 {new_ip} 也不可用（HTTP {code2}），已摘掉"
                    ));
                }
            }
            None => {
                map.remove(host);
                changed = true;
                notes.push(format!(
                    "{host} {ip} 失效（HTTP {code}），修复池全部不可用，已摘掉"
                ));
            }
        }
    }
    if !changed {
        return Ok((map.len(), notes));
    }
    let msg = write_block(&map)?;
    notes.push(msg);
    Ok((map.len(), notes))
}

/// 还原：剥掉标记段（+ 旧版段），刷新 DNS。
pub fn restore() -> Result<String, String> {
    let path = hosts_path()
        .ok_or_else(|| "无法确定 Windows 目录（SystemRoot 未设置），还原 hosts 失败".to_string())?;
    let old = read_hosts_for_change(&path)?;
    let text = strip_block(&old)?;
    if text == old {
        return Ok("hosts 里没有 FastGithub 标记段，无需还原".to_string());
    }
    replace_hosts(&path, &text)?;
    flush_dns();
    Ok("已清除 FastGithub hosts 标记段并刷新 DNS".to_string())
}

/// 当前标记段状态（设置页展示用；Windows 目录无法确定时按“无标记段”返回空表）。
#[must_use]
pub fn status() -> HashMap<String, String> {
    let Some(path) = hosts_path() else {
        return HashMap::new();
    };
    let text = std::fs::read_to_string(path).unwrap_or_default();
    parse_block(&text)
}

// ---------------------------------------------------------------------------
// Tauri 命令（设置页调用；测速可能耗时数秒，属设置页一次性操作）
// ---------------------------------------------------------------------------

/// FastGithub 测速结果（设置页展示用）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct FastGithubResult {
    pub ok: bool,
    pub count: usize,
    pub notes: Vec<String>,
}

/// 测速 + 写 hosts（`fastgithub_apply`）。
/// async + `spawn_blocking`：21 个域名 × 多 IP 并行 TCP 测速，
/// 最长数十秒；同步命令会把 UI 线程堵死（与 `check_update` 同类问题）。
/// P1-7：阻塞任务 panic 转成 `Err`，前端 `invoke()` 收到 reject 而不是永久挂起。
#[tauri::command(rename_all = "snake_case")]
pub async fn fastgithub_apply() -> Result<FastGithubResult, String> {
    // `apply()` 本身返回 `Result`：外层 `?` 是 Join 失败（panic），内层 `?` 是应用失败。
    let result = tauri::async_runtime::spawn_blocking(apply)
        .await
        .map_err(|e| format!("FastGithub 应用任务失败：{e}"))?;
    let (count, notes) = result?;
    Ok(FastGithubResult {
        ok: true,
        count,
        notes,
    })
}

/// 校验修复（`fastgithub_verify`）：逐个关键域名真实验收，失效的换 IP 或摘掉。
/// async + `spawn_blocking`：同上，逐域名 curl 验收最长数十秒。
/// P1-7：同上，panic 转 `Err`。
#[tauri::command(rename_all = "snake_case")]
pub async fn fastgithub_verify() -> Result<FastGithubResult, String> {
    // 同上：外层 `?` 是 Join 失败（panic），内层 `?` 是校验失败。
    let result = tauri::async_runtime::spawn_blocking(verify_and_repair)
        .await
        .map_err(|e| format!("FastGithub 校验任务失败：{e}"))?;
    let (count, notes) = result?;
    Ok(FastGithubResult {
        ok: true,
        count,
        notes,
    })
}

/// 还原 hosts（`fastgithub_restore`）：清除标记段并刷新 DNS。
#[tauri::command(rename_all = "snake_case")]
pub async fn fastgithub_restore() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(restore)
        .await
        .map_err(|e| format!("FastGithub 还原任务失败：{e}"))?
}

/// 当前标记段（`fastgithub_status`）：域名→IP 的 map。
#[tauri::command(rename_all = "snake_case")]
pub fn fastgithub_status() -> HashMap<String, String> {
    status()
}

/// 域名测速结果行（域名测速页展示用）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct GithubHostResult {
    pub domain: String,
    pub ip: Option<String>,
    pub latency_ms: Option<u64>,
    pub status: String,
}

/// 测速取消标志（`measure_github_hosts_cancel` 置起；测速循环每域名间检查，
/// 与 `BotHost.measure_cancel` 同款 `AtomicBool` 模式）。
static MEASURE_CANCEL: AtomicBool = AtomicBool::new(false);

/// 取消域名测速（`measure_github_hosts_cancel`）。
#[tauri::command(rename_all = "snake_case")]
pub fn measure_github_hosts_cancel() {
    MEASURE_CANCEL.store(true, Ordering::SeqCst);
}

/// 域名测速（D5）：入参域名列表（域名测速页固定传 5 个），逐个 DNS + TCP 443
/// 测速（`measure_host`）；`probe` 为真时追加 HTTPS 复验（`check_host`，
/// FastGithub `--selftest` 的等价做法：TCP 初筛 + HTTPS 复验），只测速不改 hosts。
/// async + `spawn_blocking`：单域名最坏 DNS 8s + 多 IP 串行测速，5 个域名
/// 最长数十秒；同步命令会把 UI 线程堵死。
#[tauri::command(rename_all = "snake_case")]
pub async fn measure_github_hosts(
    domains: Vec<String>,
    probe: bool,
) -> Result<Vec<GithubHostResult>, String> {
    MEASURE_CANCEL.store(false, Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || {
        let mut out: Vec<GithubHostResult> = Vec::new();
        for domain in domains {
            if MEASURE_CANCEL.load(Ordering::SeqCst) {
                out.push(GithubHostResult {
                    domain,
                    ip: None,
                    latency_ms: None,
                    status: "已取消".to_string(),
                });
                continue;
            }
            match measure_host(&domain) {
                MeasureOutcome::Ok(ip, ms) => {
                    let status = if probe {
                        let path = KERNEL_DOMAINS
                            .iter()
                            .find(|(h, _)| *h == domain)
                            .map(|(_, p)| *p)
                            .unwrap_or("/");
                        let (ok, code) = check_host(&domain, &ip, path);
                        if ok {
                            "正常".to_string()
                        } else {
                            format!("复验失败（{code}）")
                        }
                    } else {
                        "正常".to_string()
                    };
                    out.push(GithubHostResult {
                        domain,
                        ip: Some(ip),
                        latency_ms: Some(ms),
                        status,
                    });
                }
                MeasureOutcome::Unreachable => out.push(GithubHostResult {
                    domain,
                    ip: None,
                    latency_ms: None,
                    status: "无响应".to_string(),
                }),
                // P2-12：测速线程 panic 与“无响应”是两种状态，行状态要分开写。
                MeasureOutcome::ThreadPanic => out.push(GithubHostResult {
                    domain,
                    ip: None,
                    latency_ms: None,
                    status: "测速线程异常（见日志）".to_string(),
                }),
            }
        }
        out
    })
    .await
    .map_err(|e| format!("测速任务失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_path_resolves_without_hardcoded_drive() {
        // P2-24：不再硬编码 C:\Windows；Linux 上为 /etc/hosts。
        let path = hosts_path().expect("应能确定 hosts 路径");
        assert!(path.ends_with("hosts"), "路径应以 hosts 结尾：{}", path.display());
        #[cfg(not(target_os = "windows"))]
        assert_eq!(path, PathBuf::from("/etc/hosts"));
        #[cfg(target_os = "windows")]
        assert!(
            path.to_string_lossy().contains("System32"),
            "Windows 路径应走 SystemRoot 下的 System32：{}",
            path.display()
        );
    }

    #[test]
    fn probe_panic_is_counted_apart_from_unreachable() {
        // P2-12：一个 IP 的测速线程 panic、其余真不通时，panic 单独计数，
        // 结果里该 IP 为未测（None），不与“不通”混淆。
        let before = speedtest_thread_panics();
        let mut panics = 0u32;
        let results = probe_candidates(
            "example.invalid",
            &["10.0.0.1".to_string(), "10.0.0.2".to_string()],
            &mut panics,
            |ip| {
                if ip == "10.0.0.1" {
                    panic!("boom-probe-test");
                }
                None
            },
        );
        assert_eq!(panics, 1, "panic 的线程应计 1 次");
        assert!(
            speedtest_thread_panics() > before,
            "全局 panic 计数应增长"
        );
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|(_, ms)| ms.is_none()));
        assert!(results.iter().any(|(ip, _)| ip.is_empty()), "panic 的 IP 记为空串");
    }

    #[test]
    fn panic_payload_text_reads_str_and_string() {
        let s: Box<dyn std::any::Any + Send> = Box::new("oops");
        assert_eq!(panic_payload_text(&s), "oops");
        let s: Box<dyn std::any::Any + Send> = Box::new("oops".to_string());
        assert_eq!(panic_payload_text(&s), "oops");
        let s: Box<dyn std::any::Any + Send> = Box::new(42u32);
        assert_eq!(panic_payload_text(&s), "未知 panic");
    }

    #[test]
    fn block_roundtrip_keeps_other_lines() {
        let mut map = HashMap::new();
        map.insert("github.com".to_string(), "20.205.243.166".to_string());
        map.insert("api.github.com".to_string(), "20.26.156.215".to_string());
        let text = "127.0.0.1 localhost\n".to_string() + &build_block(&map);
        assert_eq!(parse_block(&text), map);
        let stripped = strip_block(&text).unwrap();
        assert_eq!(stripped, "127.0.0.1 localhost\n");
        assert!(
            strip_block("127.0.0.1 localhost\n#FG# 1.2.3.4 github.com\n").unwrap().contains("127.0.0.1")
        );
        assert!(!strip_block("127.0.0.1 localhost\n#FG# 1.2.3.4 github.com\n").unwrap().contains("#FG#"));
    }

    #[test]
    fn malformed_hosts_markers_are_rejected_and_unrelated_content_keeps_bytes() {
        for broken in [
            format!("localhost\n{MARK_BEGIN}\nkeep this block"),
            format!("{MARK_BEGIN}\n{LEGACY_END}"),
            format!("{MARK_END}\nlocalhost"),
        ] {
            assert!(strip_block(&broken).is_err());
        }
        let mixed = format!("\u{feff}first\r\n{MARK_BEGIN}\r\n{MARK_END}\r\nlast");
        assert_eq!(strip_block(&mixed).unwrap(), "\u{feff}first\r\nlast");
    }

    #[test]
    fn pick_repair_candidate_prefers_fastest_ok() {
        let checks = [
            ("20.205.243.166", Some(800)),
            ("20.26.156.215", Some(120)),
            ("20.27.177.113", None),
        ];
        assert_eq!(
            pick_repair_candidate(&checks).as_deref(),
            Some("20.26.156.215")
        );
        assert!(pick_repair_candidate(&[("1.1.1.1", None)]).is_none());
    }

    #[test]
    fn kernel_domains_are_21_and_match_upstream() {
        // 上游 Yoolk233/FastGithub v1.2.0 `Core/Config.cs` 的 `Domains`：
        // 21 个，顺序与内核一致；每个域名都有修复池（未列出的落默认池）。
        assert_eq!(KERNEL_DOMAINS.len(), 21);
        assert_eq!(KERNEL_DOMAINS[0].0, "github.com");
        assert_eq!(KERNEL_DOMAINS[20].0, "uploads.github.com");
        for (host, _) in KERNEL_DOMAINS {
            assert!(!repair_pool(host).is_empty(), "{host} 应有修复池");
        }
        // 测速表仍是 5 行（D1 定论），不随 21 个域名膨胀；5 个域名
        // 都在内核 21 个域名里（konami 系两个域名不在内核表里，
        // 只走测速不走加速）。
        for host in ["github.com", "api.github.com", "raw.githubusercontent.com"] {
            assert!(
                KERNEL_DOMAINS.iter().any(|(h, _)| *h == host),
                "{host} 应在内核 21 个域名里"
            );
        }
    }
}
