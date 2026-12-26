//! 进程内 HTTP（ureq 3，阻塞式）：替代 curl 子进程。
//!
//! 背景：更新检查 / 通知推送 / 模型包下载原来调 `curl` 子进程，Windows 上
//! 没加 `CREATE_NO_WINDOW`，每次请求都闪一个空白 `curl.exe` 控制台窗口
//!（真机截图实锤：标题 `C:\Windows\system32\curl.exe` 的黑窗口常驻），
//! 长下载（300s 超时）时窗口一直挂着；`check_update` 还是同步命令，
//! 最长 30s 内整个 UI 线程被堵死，连带 `get_changelog` / `get_config`
//! 的"读取中…"也转个不停。改成进程内请求后：无子进程、无窗口，
//! 调用方仍按原来的超时口径（GET 15s、通知 8s、下载 300s）走。
//! 唯一保留 curl 的是 `fastgithub::check_host`（`curl --resolve` 钉 IP
//! 验收，ureq 没有等价的按 IP 直连 + SNI 校验接口），那里只补窗口隐藏。
//! ureq 已是 ort 的依赖（`Cargo.lock` 里有 3.5.2），直接依赖零新增传递依赖。

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::time::{Duration, Instant};

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// 下载体积上限 512 MiB（P1-13）：整包安装器约 135MB、模型包（ppocr-v6.zip）
/// 数十 MB、差量补丁更小，512MB 留足余量；超过即中止，防损坏/被劫持的上游
/// 无限写盘（旧版只认 300s 超时，最长 300s 不停写盘可写满磁盘）。
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
/// GET/POST 响应体上限 16 MiB（P1-13）：更新清单/通知响应只有几 KB~几十 KB，
/// 16MB 已是数量级余量；超过即中止，防 `read_to_string` 无界增长内存。
pub const MAX_BODY_BYTES: u64 = 16 * 1024 * 1024;

/// 带全局超时的 agent（整个操作含重定向与读响应体，口径与原来
/// `curl --max-time N` 一致）。
fn agent(timeout_secs: u64) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(timeout_secs)))
            // Cargo.toml 只开 `native-tls`（不拉 rustls、不改锁文件）；
            // 但 ureq 3 默认的 TLS provider 仍是 Rustls，不显式指定时
            // 每个 HTTPS 请求都在建传输层时 panic（`uri scheme is https,
            // provider is Rustls but feature is not enabled: rustls`，
            // ureq-3.5.2 `unversioned/transport/mod.rs:517`，P0）。
            // 显式走 NativeTls：Windows 用 SChannel、Linux 用 OpenSSL。
            // root_certs 也必须显式指定 PlatformVerifier：TlsConfig 默认
            // 是 WebPki（只认 Mozilla 根证书、禁用系统根），公司代理
            // MITM 证书、用户自签 CA 都会校验失败；PlatformVerifier 走
            // 系统证书库（Windows 证书存储 / OpenSSL 默认路径 +
            // SSL_CERT_FILE），证书验证口径与原来 curl 一致。
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .build(),
    )
}

/// GET 取响应体（非 2xx / 超时 / 非 UTF-8 一律 Err；调用方不得把失败
/// 当成"无更新/发送成功"，与原来 `curl_get` 的契约一致）。
/// 响应体上限见 [`MAX_BODY_BYTES`]。
pub fn http_get(url: &str, timeout_secs: u64) -> Result<String, String> {
    http_get_capped(url, timeout_secs, MAX_BODY_BYTES)
}

/// `http_get` 的可配上限版（单测用小上限验证截断；生产走 [`MAX_BODY_BYTES`]）。
pub fn http_get_capped(url: &str, timeout_secs: u64, max_bytes: u64) -> Result<String, String> {
    let resp = agent(timeout_secs)
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "efootball-bot-v2")
        .call()
        .map_err(|e| format!("请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("请求失败（HTTP {}）", resp.status()));
    }
    read_body_capped(resp.into_body(), max_bytes)
}

/// POST JSON 取响应体（通知推送用；契约与原来 `curl_post` 一致）。
/// 响应体上限见 [`MAX_BODY_BYTES`]。
pub fn http_post_json(url: &str, body: &str, timeout_secs: u64) -> Result<String, String> {
    http_post_json_capped(url, body, timeout_secs, MAX_BODY_BYTES)
}

/// `http_post_json` 的可配上限版（单测用小上限验证截断）。
pub fn http_post_json_capped(
    url: &str,
    body: &str,
    timeout_secs: u64,
    max_bytes: u64,
) -> Result<String, String> {
    let resp = agent(timeout_secs)
        .post(url)
        .header("Content-Type", "application/json")
        .header("User-Agent", "efootball-bot-v2")
        .send(body)
        .map_err(|e| format!("请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("请求失败（HTTP {}）", resp.status()));
    }
    read_body_capped(resp.into_body(), max_bytes)
}

/// 有界读响应体：`Content-Length` 超上限直接拒（不读体）；否则最多读
/// `max_bytes + 1` 字节，超限即 Err（分块传输无 `Content-Length` 时也兜底）。
fn read_body_capped(body: ureq::Body, max_bytes: u64) -> Result<String, String> {
    if let Some(len) = body.content_length() {
        if len > max_bytes {
            return Err(format!(
                "响应体过大（Content-Length {len} 字节，超过上限 {max_bytes} 字节），已拒绝"
            ));
        }
    }
    let mut limited = body.into_reader().take(max_bytes.saturating_add(1));
    let mut text = String::new();
    limited
        .read_to_string(&mut text)
        .map_err(|e| format!("响应读取失败：{e}"))?;
    if text.len() as u64 > max_bytes {
        return Err(format!("响应体过大（超过上限 {max_bytes} 字节），已中止"));
    }
    Ok(text)
}

/// 流式下载到 `dst`（先落临时文件由调用方负责，`dst` 已是临时路径）。
/// `on_progress(已下载字节, 总字节)` 每 250ms 回调一次 + 结束时一次；
/// 总字节拿不到时传 `None`。超时口径与原来 `curl --max-time 300` 一致
///（整个下载含重定向与读体；慢速大文件同样会在 300s 时断开——与旧行为一致）。
/// 失败时调用方删临时文件（与原来 `curl_download_with_progress` 的契约一致）。
/// 体积上限见 [`MAX_DOWNLOAD_BYTES`]（P1-13）。
pub fn http_download<F>(
    url: &str,
    dst: &Path,
    timeout_secs: u64,
    on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    http_download_capped(url, dst, timeout_secs, MAX_DOWNLOAD_BYTES, on_progress)
}

/// `http_download` 的可配上限版（单测用小上限验证截断；生产走 [`MAX_DOWNLOAD_BYTES`]）。
pub fn http_download_capped<F>(
    url: &str,
    dst: &Path,
    timeout_secs: u64,
    max_bytes: u64,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let resp = agent(timeout_secs)
        .get(url)
        .header("User-Agent", "efootball-bot-v2")
        .call()
        .map_err(|e| format!("下载失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载失败（HTTP {}）", resp.status()));
    }
    let body = resp.into_body();
    let total = body.content_length();
    // P1-13：Content-Length 超上限直接拒，不落盘（响应头撒谎时流式检查再兜底）。
    if let Some(len) = total {
        if len > max_bytes {
            return Err(format!(
                "下载文件过大（Content-Length {len} 字节，超过上限 {max_bytes} 字节），已拒绝"
            ));
        }
    }
    let mut reader = body.into_reader();
    let mut file = File::create(dst).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();
    on_progress(0, total);
    let mut buf = [0u8; 65536];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                file.write_all(&buf[..n])
                    .map_err(|e| format!("写临时文件失败：{e}"))?;
                downloaded += n as u64;
                // P1-13：流式兜底——Content-Length 缺失或撒谎时，超限即中止
                //（失败时调用方删临时文件，与旧契约一致）。
                if downloaded > max_bytes {
                    return Err(format!(
                        "下载文件过大（已下载 {downloaded} 字节，超过上限 {max_bytes} 字节），已中止"
                    ));
                }
                if last_emit.elapsed() >= Duration::from_millis(250) {
                    last_emit = Instant::now();
                    on_progress(downloaded, total);
                }
            }
            Err(e) => return Err(format!("下载失败（读响应中断）：{e}")),
        }
    }
    file.flush().map_err(|e| format!("写临时文件失败：{e}"))?;
    on_progress(downloaded, total);
    Ok(())
}

fn parse_content_range(header: Option<&str>) -> Option<(u64, u64, Option<u64>)> {
    let raw = header?.trim();
    let rest = raw.strip_prefix("bytes ")
        .or_else(|| raw.strip_prefix("BYTES "))
        .or_else(|| raw.strip_prefix("Bytes "))?;
    let (range_part, total_part) = rest.split_once('/')?;
    let (start_str, end_str) = range_part.trim().split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    let end = end_str.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    let total = if total_part.trim() == "*" {
        None
    } else {
        Some(total_part.trim().parse::<u64>().ok()?)
    };
    if total.is_some_and(|n| end >= n) { return None; }
    Some((start, end.checked_add(1)?, total))
}

/// 支持 HTTP Range 断点续传与有限次数自动重试的流式下载（用于整包更新下载）。
pub fn http_download_resumable<F>(
    url: &str,
    dst: &Path,
    timeout_secs: u64,
    max_retries: usize,
    on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    http_download_resumable_capped(url, dst, timeout_secs, MAX_DOWNLOAD_BYTES, max_retries, on_progress)
}

pub fn http_download_resumable_capped<F>(
    url: &str,
    dst: &Path,
    timeout_secs: u64,
    max_bytes: u64,
    max_retries: usize,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let mut last_err = String::new();
    for attempt in 0..=max_retries {
        let existing = std::fs::metadata(dst).map(|m| m.len())
            .ok().filter(|n| *n < max_bytes).unwrap_or(0);
        let mut req = agent(timeout_secs)
            .get(url)
            .header("User-Agent", "efootball-bot-v2");
        if existing > 0 {
            req = req.header("Range", &format!("bytes={existing}-"));
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::StatusCode(416)) if existing > 0 => {
                let _ = std::fs::remove_file(dst);
                last_err = "下载断点范围无效（HTTP 416），将从头重试".to_string();
                if attempt < max_retries {
                    continue;
                }
                return Err(last_err);
            }
            Err(e) => {
                last_err = format!("下载失败：{e}");
                if attempt < max_retries {
                    std::thread::sleep(Duration::from_millis(500 * (attempt as u64 + 1)));
                    continue;
                }
                return Err(last_err);
            }
        };
        let status = resp.status().as_u16();
        if status == 416 && existing > 0 {
            let _ = std::fs::remove_file(dst);
            last_err = "下载断点范围无效（HTTP 416），将从头重试".to_string();
            if attempt < max_retries {
                continue;
            }
            return Err(last_err);
        }
        if !resp.status().is_success() {
            return Err(format!("下载失败（HTTP {}）", resp.status()));
        }
        let range = if status == 206 {
            let parsed = parse_content_range(
                resp.headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok()),
            );
            match parsed {
                Some((start, end, total)) if existing > 0 && start == existing => Some((end, total)),
                _ => {
                    let _ = std::fs::remove_file(dst);
                    last_err = "服务端返回的断点范围与本地文件不一致，将从头重试".to_string();
                    if attempt < max_retries {
                        continue;
                    }
                    return Err(last_err);
                }
            }
        } else {
            None
        };
        let is_partial = range.is_some();
        let range_total = range.and_then(|(_, total)| total);
        let body = resp.into_body();
        let content_len = body.content_length();
        let total = if is_partial {
            range_total.or_else(|| content_len.map(|n| existing.saturating_add(n)))
        } else {
            content_len
        };
        if let Some(len) = total {
            if len > max_bytes {
                return Err(format!(
                    "下载文件过大（Content-Length {len} 字节，超过上限 {max_bytes} 字节），已拒绝"
                ));
            }
        }
        let mut file = if is_partial {
            std::fs::OpenOptions::new()
                .append(true)
                .open(dst)
                .map_err(|e| format!("打开断点临时文件失败：{e}"))?
        } else {
            File::create(dst).map_err(|e| format!("创建临时文件失败：{e}"))?
        };
        let mut downloaded: u64 = if is_partial { existing } else { 0 };
        let mut reader = body.into_reader();
        let mut last_emit = Instant::now();
        on_progress(downloaded, total);
        let mut buf = [0u8; 65536];
        let mut stream_err: Option<String> = None;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    file.write_all(&buf[..n])
                        .map_err(|e| format!("写临时文件失败：{e}"))?;
                    downloaded += n as u64;
                    if downloaded > max_bytes {
                        return Err(format!(
                            "下载文件过大（已下载 {downloaded} 字节，超过上限 {max_bytes} 字节），已中止"
                        ));
                    }
                    if last_emit.elapsed() >= Duration::from_millis(250) {
                        last_emit = Instant::now();
                        on_progress(downloaded, total);
                    }
                }
                Err(e) => {
                    stream_err = Some(format!("下载失败（读响应中断）：{e}"));
                    break;
                }
            }
        }
        file.flush().map_err(|e| format!("写临时文件失败：{e}"))?;
        drop(file);
        if stream_err.is_none() {
            if let Some((end, full)) = range {
                if downloaded != end {
                    let _ = std::fs::remove_file(dst);
                    stream_err = Some("分段长度与响应头不一致，重新下载".into());
                } else if full != Some(downloaded) {
                    if full.is_none() { let _ = std::fs::remove_file(dst); }
                    stream_err = Some("分段未覆盖完整更新包，继续下载".into());
                }
            } else if total.is_some_and(|n| n != downloaded) {
                stream_err = Some("下载未完成，继续下载".into());
            }
        }
        if let Some(err) = stream_err {
            last_err = err;
            if attempt < max_retries {
                std::thread::sleep(Duration::from_millis(500 * (attempt as u64 + 1)));
                continue;
            }
            return Err(last_err);
        }
        on_progress(downloaded, total);
        return Ok(());
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// 起一个只回固定响应的本地 HTTP 服务器（单连接即退，测试不碰外网）。
    /// `status` 如 200；`body` 为响应体；`delay_ms` 为响应前等待（超时测试用）。
    fn serve_once(
        status: u16,
        body: &'static [u8],
        delay_ms: u64,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("本地监听应成功");
        let addr = listener.local_addr().expect("应有地址");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("应接受连接");
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            let reason = match status {
                200 => "OK",
                404 => "Not Found",
                _ => "Error",
            };
            let header = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        });
        (format!("http://{addr}/"), handle)
    }

    #[test]
    fn get_returns_body_and_rejects_non_2xx() {
        let (url, h) = serve_once(200, b"{\"ok\":true}", 0);
        assert_eq!(http_get(&url, 5).as_deref(), Ok("{\"ok\":true}"));
        h.join().unwrap();
        let (url, h) = serve_once(404, b"nope", 0);
        assert!(http_get(&url, 5).is_err(), "404 应返回 Err");
        h.join().unwrap();
    }

    #[test]
    fn post_json_round_trips_body() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("本地监听应成功");
        let addr = listener.local_addr().expect("应有地址");
        let h = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("应接受连接");
            // 一次 read 可能只拿到请求头（ureq 分两次写头和体），按
            // Content-Length 循环读到完整请求体再断言。
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = stream.read(&mut chunk).expect("应读到请求");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).into_owned();
                if let Some(pos) = text.find("\r\n\r\n") {
                    let header = &text[..pos];
                    let len = header
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&buf).into_owned();
            assert!(req.starts_with("POST /"), "应为 POST 请求：{req}");
            assert!(req.contains("\"title\":\"x\""), "应带上 JSON 体：{req}");
            let body = b"{\"errcode\":0}";
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
        });
        let got = http_post_json(&format!("http://{addr}/"), "{\"title\":\"x\"}", 5).unwrap();
        assert_eq!(got, "{\"errcode\":0}");
        h.join().unwrap();
    }

    #[test]
    fn download_writes_file_and_reports_progress() {
        let body: &[u8] = &[b'x'; 200_000];
        let (url, h) = serve_once(200, body, 0);
        let dir = {
            static N: AtomicUsize = AtomicUsize::new(0);
            std::env::temp_dir().join(format!(
                "v2-http-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ))
        };
        std::fs::create_dir_all(&dir).unwrap();
        let dst = dir.join("dl.bin");
        let calls = Arc::new(AtomicUsize::new(0));
        let calls2 = Arc::clone(&calls);
        http_download(&url, &dst, 10, move |_, _| {
            calls2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("本地下载应成功");
        assert_eq!(std::fs::metadata(&dst).unwrap().len(), 200_000);
        assert!(
            calls.load(Ordering::SeqCst) >= 2,
            "进度至少回调开始与结束两次"
        );
        h.join().unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_rejects_oversized_content_length() {
        // P1-13：响应头宣称 1_000_000 字节、实际只发 10 字节：上限 100 应在
        // 读体前就拒掉，而不是等读完才发现。
        let (url, h) = serve_with_declared_length(1_000_000, b"0123456789");
        let err = http_get_capped(&url, 5, 100).expect_err("超限 Content-Length 应拒");
        assert!(err.contains("过大"), "错误应说明过大：{err}");
        h.join().unwrap();
    }

    #[test]
    fn get_rejects_body_over_cap_without_length() {
        // P1-13：分块传输（无 Content-Length）、实际 300 字节：上限 100 应
        // 在流式读到超限时中止，而不是把整包读进内存。
        let (url, h) = serve_chunked(300, 30);
        let err = http_get_capped(&url, 5, 100).expect_err("超限分块体应拒");
        assert!(err.contains("过大"), "错误应说明过大：{err}");
        h.join().unwrap();
    }

    #[test]
    fn get_accepts_body_at_cap() {
        let (url, h) = serve_once(200, b"0123456789", 0);
        assert_eq!(http_get_capped(&url, 5, 10).as_deref(), Ok("0123456789"));
        h.join().unwrap();
    }

    #[test]
    fn download_rejects_oversized_content_length_before_writing() {
        // P1-13：下载也一样——宣称超限时不落盘，目标文件不应被创建。
        let (url, h) = serve_with_declared_length(1_000_000, b"0123456789");
        let dst = std::env::temp_dir().join(format!("v2-dl-cap-test-{}-a.bin", std::process::id()));
        let _ = std::fs::remove_file(&dst);
        let err = http_download_capped(&url, &dst, 5, 100, |_, _| {})
            .expect_err("超限下载应拒");
        assert!(err.contains("过大"), "错误应说明过大：{err}");
        assert!(!dst.exists(), "拒下载前不应创建目标文件");
        h.join().unwrap();
    }

    #[test]
    fn download_aborts_stream_over_cap() {
        // P1-13：分块传输、实际 1MB、上限 100：流式读到超限即中止，
        // 不应把 1MB 全写进临时文件（读缓冲 64KB，首读后即应中止）。
        let (url, h) = serve_chunked(1_000_000, 8192);
        let dst = std::env::temp_dir().join(format!("v2-dl-cap-test-{}-b.bin", std::process::id()));
        let err = http_download_capped(&url, &dst, 5, 100, |_, _| {})
            .expect_err("超限下载流应中止");
        assert!(err.contains("过大"), "错误应说明过大：{err}");
        // 已落盘的部分由调用方按旧契约删除；这里只断言没把 1MB 全写完。
        let written = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
        assert!(
            written > 0 && written <= 65_536,
            "超限后首读即应中止，实际已写 {written} 字节"
        );
        std::fs::remove_file(&dst).ok();
        h.join().unwrap();
    }

    /// 宣称 `declared` 字节、实际只发 `body` 的本地服务器（测 Content-Length 超限前置拒绝）。
    fn serve_with_declared_length(
        declared: usize,
        body: &'static [u8],
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("本地监听应成功");
        let addr = listener.local_addr().expect("应有地址");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("应接受连接");
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        });
        (format!("http://{addr}/"), handle)
    }

    /// 分块传输的本地服务器（无 Content-Length；共发 `total` 字节，每块 `chunk` 字节）。
    fn serve_chunked(total: usize, chunk: usize) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("本地监听应成功");
        let addr = listener.local_addr().expect("应有地址");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("应接受连接");
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            );
            let piece = vec![b'x'; chunk];
            let mut remaining = total;
            while remaining > 0 {
                let n = remaining.min(chunk);
                // 客户端超限中止后写对端已关闭的 socket 会失败，忽略即可。
                let _ = stream.write_all(format!("{n:x}\r\n").as_bytes());
                let _ = stream.write_all(&piece[..n]);
                let _ = stream.write_all(b"\r\n");
                remaining -= n;
            }
            let _ = stream.write_all(b"0\r\n\r\n");
            let _ = stream.flush();
        });
        (format!("http://{addr}/"), handle)
    }

    #[test]
    fn get_times_out() {
        // 服务端 3s 才响应，1s 超时应先断开（全程约 1s，不是 3s）。
        let (url, h) = serve_once(200, b"late", 3000);
        let start = Instant::now();
        assert!(http_get(&url, 1).is_err(), "超时应返回 Err");
        assert!(
            start.elapsed() < Duration::from_millis(2500),
            "超时应在 1s 左右返回，实际 {:?}",
            start.elapsed()
        );
        h.join().unwrap();
    }

    /// 只接受一次连接就立刻关闭的本地监听（TCP 能通、TLS 握手必然失败）。
    /// 用来复现 P0：修前 `agent()` 默认 Rustls provider，HTTPS 在建传输层
    /// 时 panic（`uri scheme is https, provider is Rustls but feature is
    /// not enabled: rustls`，ureq-3.5.2 `unversioned/transport/mod.rs:517`）；
    /// 修后应返回 Err 而不是 panic。注意不能用 `https://127.0.0.1:1/` 这类
    /// 连不上的地址：TCP 先拒连，`?` 在走到 TLS 检查前就返回 Err，测不到 panic。
    fn serve_accept_then_close() -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("本地监听应成功");
        let addr = listener.local_addr().expect("应有地址");
        let handle = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
        });
        (format!("https://{addr}/"), handle)
    }

    #[test]
    fn https_returns_err_not_panic() {
        // GET / POST / 下载三条入口共用同一个 agent，逐条断言都不 panic。
        let (url, h) = serve_accept_then_close();
        assert!(
            http_get(&url, 5).is_err(),
            "TCP 通但 TLS 握手失败时 GET 应返回 Err"
        );
        h.join().unwrap();
        let (url, h) = serve_accept_then_close();
        assert!(
            http_post_json(&url, "{}", 5).is_err(),
            "TCP 通但 TLS 握手失败时 POST 应返回 Err"
        );
        h.join().unwrap();
        let (url, h) = serve_accept_then_close();
        let dst = std::env::temp_dir().join(format!("v2-https-test-{}-dl.bin", std::process::id()));
        let r = http_download(&url, &dst, 5, |_, _| {});
        assert!(
            r.is_err(),
            "TCP 通但 TLS 握手失败时下载应返回 Err，实际 {r:?}"
        );
        std::fs::remove_file(&dst).ok();
        h.join().unwrap();
    }

    #[test]
    fn resumable_download_recovers_via_http_206_range() {
        let full = b"0123456789ABCDEFGH";
        let split = 8usize;
        let listener = TcpListener::bind("127.0.0.1:0").expect("本地监听应成功");
        let addr = listener.local_addr().expect("应有地址");
        let handle = std::thread::spawn(move || {
            // Attempt 1: advertise full length, drop after `split` bytes.
            let (mut s1, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s1.read(&mut buf);
            let head1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                full.len()
            );
            s1.write_all(head1.as_bytes()).unwrap();
            s1.write_all(&full[..split]).unwrap();
            s1.flush().unwrap();
            drop(s1);

            // Attempt 2: expect Range: bytes=8- and return 206 with the remainder.
            let (mut s2, _) = listener.accept().unwrap();
            let n = s2.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            assert!(req.contains("range: bytes=8-"), "missing range header: {req}");
            let rest = &full[split..];
            let head2 = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                rest.len(),
                split,
                full.len() - 1,
                full.len()
            );
            s2.write_all(head2.as_bytes()).unwrap();
            s2.write_all(rest).unwrap();
            s2.flush().unwrap();
        });
        let dst = std::env::temp_dir().join(format!("v2-resume-test-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&dst);
        let url = format!("http://{addr}/payload.bin");
        let res = http_download_resumable(&url, &dst, 5, 2, |_, _| {});
        handle.join().unwrap();
        assert!(res.is_ok(), "resumable download failed: {res:?}");
        assert_eq!(std::fs::read(&dst).unwrap(), full);
        let _ = std::fs::remove_file(&dst);
    }

    #[test]
    fn resume_existing_file_and_continue_after_a_short_valid_range() {
        assert!(parse_content_range(Some("bytes 8-16/16")).is_none());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            for (start, part) in [(2, "cd"), (4, "ef")] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                assert!(String::from_utf8_lossy(&buf[..n]).to_lowercase()
                    .contains(&format!("range: bytes={start}-")));
                write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/6\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{part}", start + 1).unwrap();
            }
        });
        let dst = std::env::temp_dir().join(format!("efb-range-{}.part", std::process::id()));
        std::fs::write(&dst, b"ab").unwrap();
        http_download_resumable(&format!("http://{addr}/file"), &dst, 4, 1, |_, _| {}).unwrap();
        worker.join().unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"abcdef");
        std::fs::remove_file(dst).unwrap();
    }

    #[test]
    fn resumable_download_resets_on_http_416_and_mismatched_content_range() {
        let full = b"ABCDEFGHIJKLMNOPQRST";
        let listener = TcpListener::bind("127.0.0.1:0").expect("本地监听应成功");
        let addr = listener.local_addr().expect("应有地址");
        let handle = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            // Attempt 1: send 10 bytes then drop connection.
            let (mut s1, _) = listener.accept().unwrap();
            let _ = s1.read(&mut buf);
            let h1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                full.len()
            );
            s1.write_all(h1.as_bytes()).unwrap();
            s1.write_all(&full[..10]).unwrap();
            s1.flush().unwrap();
            drop(s1);

            // Attempt 2: reply 416 Range Not Satisfiable (must delete .part and restart).
            let (mut s2, _) = listener.accept().unwrap();
            let n2 = s2.read(&mut buf).unwrap();
            let req2 = String::from_utf8_lossy(&buf[..n2]).to_lowercase();
            assert!(req2.contains("range: bytes=10-"), "expected range=10-: {req2}");
            s2.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            s2.flush().unwrap();
            drop(s2);

            // Attempt 3: must NOT send Range; return full 200 OK.
            let (mut s3, _) = listener.accept().unwrap();
            let n3 = s3.read(&mut buf).unwrap();
            let req3 = String::from_utf8_lossy(&buf[..n3]).to_lowercase();
            assert!(!req3.contains("range:"), "should restart without range: {req3}");
            let h3 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                full.len()
            );
            s3.write_all(h3.as_bytes()).unwrap();
            s3.write_all(full).unwrap();
            s3.flush().unwrap();
        });
        let dst = std::env::temp_dir().join(format!("v2-resume-416-test-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&dst);
        let url = format!("http://{addr}/payload.bin");
        let res = http_download_resumable(&url, &dst, 5, 2, |_, _| {});
        handle.join().unwrap();
        assert!(res.is_ok(), "416 recovery failed: {res:?}");
        assert_eq!(std::fs::read(&dst).unwrap(), full);
        let _ = std::fs::remove_file(&dst);

        assert_eq!(parse_content_range(Some("bytes 8-15/16")), Some((8, 16, Some(16))));
        assert_eq!(parse_content_range(Some("bytes 8-15/*")), Some((8, 16, None)));
        assert_eq!(parse_content_range(Some("bytes 15-8/16")), None);
        assert_eq!(parse_content_range(Some("invalid")), None);
    }
}
