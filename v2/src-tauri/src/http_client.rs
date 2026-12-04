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
pub fn http_get(url: &str, timeout_secs: u64) -> Result<String, String> {
    let mut resp = agent(timeout_secs)
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "efootball-bot-v2")
        .call()
        .map_err(|e| format!("请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("请求失败（HTTP {}）", resp.status()));
    }
    resp.body_mut()
        .read_to_string()
        .map_err(|e| format!("响应读取失败：{e}"))
}

/// POST JSON 取响应体（通知推送用；契约与原来 `curl_post` 一致）。
pub fn http_post_json(url: &str, body: &str, timeout_secs: u64) -> Result<String, String> {
    let mut resp = agent(timeout_secs)
        .post(url)
        .header("Content-Type", "application/json")
        .header("User-Agent", "efootball-bot-v2")
        .send(body)
        .map_err(|e| format!("请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("请求失败（HTTP {}）", resp.status()));
    }
    resp.body_mut()
        .read_to_string()
        .map_err(|e| format!("响应读取失败：{e}"))
}

/// 流式下载到 `dst`（先落临时文件由调用方负责，`dst` 已是临时路径）。
/// `on_progress(已下载字节, 总字节)` 每 250ms 回调一次 + 结束时一次；
/// 总字节拿不到时传 `None`。超时口径与原来 `curl --max-time 300` 一致
///（整个下载含重定向与读体；慢速大文件同样会在 300s 时断开——与旧行为一致）。
/// 失败时调用方删临时文件（与原来 `curl_download_with_progress` 的契约一致）。
pub fn http_download<F>(
    url: &str,
    dst: &Path,
    timeout_secs: u64,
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
}
