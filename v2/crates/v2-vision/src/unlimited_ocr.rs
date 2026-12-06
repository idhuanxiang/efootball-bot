//! Unlimited-OCR 外部 VLM 客户端（G34-③，对应 C# `UnlimitedOcrBackend.cs`）。
//!
//! 协议：OpenAI 兼容 `chat/completions`，每帧一张 PNG data URI + 提示词，
//! `temperature 0`，`max_tokens 4096`。构造期健康探测 GET `/v1/models`
//!（从 endpoint 推导，2s 超时，不可达即由调用方回退 Small）。
//! 输出解析 `parse_unlimited_markup`（见该函数文档）：
//! ① 实测主格式 `<|det|>类型 [x1,y1,x2,y2]<|/det|>正文`；
//! ② 官方 `<|ref|>正文<|/ref|><|det|>[[…]]<|/det|>`；
//! ③ 纯文本按行均分伪框；坐标 0~999 → /999 归一化。
//!
//! 定位说明（C# 备注原话）：逐帧 1~3s/帧（A100），与挂机 2s OCR 节流不在
//! 同一量级——定位为离线/校准可选的精度参照，不作为默认引擎。
//! 另注意：单帧请求超时取配置 `timeout_seconds`，但有效值夹到 ≤30s
//!（P1-6：120s 默认会让工作循环卡满两分钟）；服务端挂起时同步调用仍会
//! 阻塞到超时，停机信号要走 [`UnlimitedOcrClient::recognize_stop_aware`]，
//! 它在独立线程里跑请求、主调线程 50ms 一拍查停机信号，置位即放弃本帧。

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use v2_core::config::UnlimitedOcrConfig;

use crate::{Bgra, Word};

/// 健康探测超时（C# `UnlimitedOcrBackend` 构造期探测 2s）。
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// 坐标归一化分母（VLM 输出 0~999）。
const COORD_MAX: f32 = 999.0;

/// Unlimited-OCR 调用失败（调用方一律回退 PP-OCRv6 Small，不停机）。
#[derive(Debug)]
pub enum UnlimitedOcrError {
    /// HTTP 失败（含超时、非 2xx、连接失败；文本即原错）。
    Http(String),
    /// 响应不是合法 JSON 或缺 `choices[0].message.content`。
    BadResponse(String),
    /// 帧编码失败（BGRA 越界等）。
    Encode(String),
    /// 停机信号到达，识别被主动放弃（调用方不应再回退 ORT——停机优先）。
    Stopped,
}

impl fmt::Display for UnlimitedOcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(e) => write!(f, "HTTP 请求失败：{e}"),
            Self::BadResponse(e) => write!(f, "响应解析失败：{e}"),
            Self::Encode(e) => write!(f, "帧编码失败：{e}"),
            Self::Stopped => write!(f, "识别被停机信号中断"),
        }
    }
}

impl std::error::Error for UnlimitedOcrError {}

/// Unlimited-OCR（外部 VLM）客户端：构造期只存配置，`probe` 验活。
/// `Clone` 供 [`Self::recognize_stop_aware`] 把请求搬进独立线程。
#[derive(Clone)]
pub struct UnlimitedOcrClient {
    /// chat/completions 地址。
    endpoint: String,
    /// 健康探测地址（从 endpoint 推导的 `/v1/models`）。
    models_url: String,
    /// 服务端模型名。
    model: String,
    /// 解析提示词。
    prompt: String,
    /// 单帧请求超时（配置 `timeout_seconds`，下限 1s、上限 30s——
    /// P1-6：120s 默认会让工作循环卡满两分钟；VLM 逐帧 1~3s，
    /// 30s 已是 10 倍余量，超了就是服务端 hang 住）。
    timeout: Duration,
}

impl UnlimitedOcrClient {
    /// 从 `UnlimitedOcrConfig` 构造（不发请求；验活走 [`Self::probe`]）。
    #[must_use]
    pub fn from_config(cfg: &UnlimitedOcrConfig) -> Self {
        Self {
            models_url: models_url(&cfg.endpoint),
            endpoint: cfg.endpoint.clone(),
            model: cfg.model.clone(),
            prompt: cfg.prompt.clone(),
            timeout: Duration::from_secs(cfg.timeout_seconds.clamp(1, 30) as u64),
        }
    }

    /// 健康探测：GET `/v1/models`，2s 超时；2xx 即活。
    ///
    /// # Errors
    /// - 服务不可达 / 超时 / 非 2xx 时返回 [`UnlimitedOcrError::Http`]。
    pub fn probe(&self) -> Result<(), UnlimitedOcrError> {
        let resp = agent(PROBE_TIMEOUT)
            .get(&self.models_url)
            .header("Accept", "application/json")
            .call()
            .map_err(|e| UnlimitedOcrError::Http(e.to_string()))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(UnlimitedOcrError::Http(format!(
                "健康探测 HTTP {}",
                resp.status()
            )))
        }
    }

    /// 一帧识别：PNG 编码 → base64 data URI → POST chat/completions →
    /// 解析 markup 成 [`Word`]。
    ///
    /// # Errors
    /// - 编码 / HTTP / 响应解析失败时返回 [`UnlimitedOcrError`]，
    ///   调用方回退 PP-OCRv6 Small。
    pub fn recognize(&self, img: &Bgra<'_>) -> Result<Vec<Word>, UnlimitedOcrError> {
        let png = encode_png_rgb(img)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        let body = serde_json::json!({
            "model": self.model,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}},
                    {"type": "text", "text": self.prompt}
                ]
            }],
            "temperature": 0,
            "max_tokens": 4096
        });
        let mut resp = agent(self.timeout)
            .post(&self.endpoint)
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| UnlimitedOcrError::Http(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(UnlimitedOcrError::Http(format!(
                "识别 HTTP {}",
                resp.status()
            )));
        }
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| UnlimitedOcrError::Http(format!("响应读取失败：{e}")))?;
        let content = chat_content(&text)?;
        Ok(parse_unlimited_markup(&content))
    }

    /// 可中断的一帧识别（P1-6）：阻塞调用跑在独立线程里，主调线程
    /// 每 50ms 查一次 `should_stop`（与引擎 stop_flag 切片同口径）；
    /// 置位即放弃本帧并返回 [`UnlimitedOcrError::Stopped`]，调用方
    /// 不应再回退 ORT（停机优先）。被放弃的后台请求继续跑到自身
    /// 超时（≤30s）后自行结束，不阻塞调用方、不泄漏线程句柄
    ///（`JoinHandle` 丢弃即 detach）。
    ///
    /// # Errors
    /// - `should_stop` 置位时返回 [`UnlimitedOcrError::Stopped`]；
    /// - 其余失败与 [`Self::recognize`] 相同。
    pub fn recognize_stop_aware(
        &self,
        img: &Bgra<'_>,
        should_stop: &AtomicBool,
    ) -> Result<Vec<Word>, UnlimitedOcrError> {
        // `recognize` 借帧数据；线程要 `'static`，整帧拷一份再进去
        //（1280x720 BGRA 约 3.7MB，UnlimitedOcr 每帧最多 2s 一次，可接受）。
        let owned: Vec<u8> = img.data.to_vec();
        let (w, h, stride) = (img.w, img.h, img.stride);
        let client = self.clone();
        let handle = std::thread::spawn(move || {
            let frame = Bgra {
                data: &owned,
                w,
                h,
                stride,
            };
            client.recognize(&frame)
        });
        loop {
            if should_stop.load(Ordering::Relaxed) {
                eprintln!(
                    "[v2-vision] Unlimited-OCR 识别被停机信号中断（后台请求继续跑到超时后自行结束）"
                );
                return Err(UnlimitedOcrError::Stopped);
            }
            if handle.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        match handle.join() {
            Ok(result) => result,
            Err(_) => Err(UnlimitedOcrError::Http("识别线程 panic".to_string())),
        }
    }
}

/// 从 endpoint 推导 `/v1/models` 地址（C# `UnlimitedOcrBackend` 同款）：
/// 尾部是 `/chat/completions` 时替换成 `/models`，否则追加 `/models`。
#[must_use]
pub fn models_url(endpoint: &str) -> String {
    let base = endpoint.trim_end_matches('/');
    if let Some(prefix) = base.strip_suffix("/chat/completions") {
        format!("{prefix}/models")
    } else {
        format!("{base}/models")
    }
}

/// 取 chat/completions 响应的 `choices[0].message.content`（字符串型）。
fn chat_content(body: &str) -> Result<String, UnlimitedOcrError> {
    let v: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| UnlimitedOcrError::BadResponse(format!("JSON 解析失败：{e}")))?;
    v.get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .map(str::to_string)
        .ok_or_else(|| {
            UnlimitedOcrError::BadResponse("缺 choices[0].message.content（字符串）".to_string())
        })
}

/// BGRA 帧 → RGB PNG（VLM 只认 data URI 图片；C# 用 JPEG 质量 92，
/// Rust 侧无 JPEG 编码器，改用无损 PNG——体积更大但不丢字）。
fn encode_png_rgb(img: &Bgra<'_>) -> Result<Vec<u8>, UnlimitedOcrError> {
    let need = (img.h as u64)
        .saturating_mul(img.stride as u64)
        .min(usize::MAX as u64) as usize;
    if img.data.len() < need || img.w == 0 || img.h == 0 || img.stride < img.w.saturating_mul(4) {
        return Err(UnlimitedOcrError::Encode(format!(
            "BGRA 帧越界：{}x{} stride={} 数据 {} 字节",
            img.w,
            img.h,
            img.stride,
            img.data.len()
        )));
    }
    let mut buf = Vec::new();
    let mut enc = png::Encoder::new(&mut buf, img.w, img.h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .map_err(|e| UnlimitedOcrError::Encode(format!("PNG 头写入失败：{e}")))?;
    let mut rgb = Vec::with_capacity((img.w as usize) * (img.h as usize) * 3);
    for y in 0..img.h {
        for x in 0..img.w {
            let off = (y * img.stride + x * 4) as usize;
            let p = &img.data[off..off + 4];
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    writer
        .write_image_data(&rgb)
        .map_err(|e| UnlimitedOcrError::Encode(format!("PNG 数据写入失败：{e}")))?;
    drop(writer);
    Ok(buf)
}

/// 带 ureq 3 全局超时的 agent（与 `src-tauri/src/http_client.rs` 同款：
/// 只开 `native-tls`，须显式指定 NativeTls + PlatformVerifier，
/// 否则 HTTPS 请求在建传输层时 panic；HTTP 本地服务不受影响）。
fn agent(timeout: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .build(),
    )
}

/// 解析 VLM 返回的 markup 成归一化 [`Word`]（C# `UnlimitedOcrMarkup.Parse`）。
///
/// 按顺序试三种格式，首个非空结果为准：
/// ① `<|det|>类型 [x1,y1,x2,y2]<|/det|>正文`（实测主格式，可多段拼接）；
/// ② `<|ref|>正文<|/ref|><|det|>[[x1,y1,x2,y2],…]<|/det|>`（官方格式，
///    一段 ref 文本配多个框时每框各出一词——同一短语多次出现）；
/// ③ 无标记纯文本：按行均分伪框（x=0、w=1、行高 1/n）。
///
/// 坐标 0~999 → /999 归一化；框解析失败（缺数字、x2≤x1 等）跳过该框。
/// 有坐标的词 `score=1.0`（VLM 不给置信度，词典纠错按可信处理）；
/// 伪框词 `score=0.0`（无坐标，不参与纠错）。
#[must_use]
pub fn parse_unlimited_markup(text: &str) -> Vec<Word> {
    let words = parse_ref_format(text);
    if !words.is_empty() {
        return words;
    }
    let words = parse_det_format(text);
    if !words.is_empty() {
        return words;
    }
    parse_plain_lines(text)
}

/// 格式 ①：`<|det|>…[x1,y1,x2,y2]<|/det|>正文` 多段拼接。
fn parse_det_format(text: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<|det|>") {
        let after_open = &rest[start + "<|det|>".len()..];
        let Some(end) = after_open.find("<|/det|>") else {
            break;
        };
        let det = &after_open[..end];
        let body = &after_open[end + "<|/det|>".len()..];
        // 正文到下一段 `<|det|>`（或 `<|ref|>`）为止。
        let body_end = body
            .find("<|det|>")
            .into_iter()
            .chain(body.find("<|ref|>"))
            .min()
            .unwrap_or(body.len());
        let body_text = body[..body_end].trim();
        if let Some((x1, y1, x2, y2)) = find_box(det) {
            if !body_text.is_empty() {
                words.push(word_from_box(body_text, x1, y1, x2, y2));
            }
        }
        rest = &body[body_end..];
    }
    words
}

/// 格式 ②：`<|ref|>正文<|/ref|><|det|>[[…],[…]]<|/det|>` 成对出现。
fn parse_ref_format(text: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<|ref|>") {
        let after_open = &rest[start + "<|ref|>".len()..];
        let Some(ref_end) = after_open.find("<|/ref|>") else {
            break;
        };
        let ref_text = after_open[..ref_end].trim();
        let after_ref = &after_open[ref_end + "<|/ref|>".len()..];
        let Some(after_det) = after_ref.trim_start().strip_prefix("<|det|>") else {
            rest = after_ref;
            continue;
        };
        let Some(det_end) = after_det.find("<|/det|>") else {
            break;
        };
        let det = &after_det[..det_end];
        if !ref_text.is_empty() {
            for (x1, y1, x2, y2) in find_all_boxes(det) {
                words.push(word_from_box(ref_text, x1, y1, x2, y2));
            }
        }
        rest = &after_det[det_end + "<|/det|>".len()..];
    }
    words
}

/// 格式 ③：纯文本按行均分伪框。
fn parse_plain_lines(text: &str) -> Vec<Word> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let n = lines.len();
    if n == 0 {
        return Vec::new();
    }
    lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| Word {
            text: line.to_string(),
            x: 0.0,
            y: i as f32 / n as f32,
            w: 1.0,
            h: 1.0 / n as f32,
            score: 0.0,
        })
        .collect()
}

/// 在 `det` 片段里找第一个 `[x1,y1,x2,y2]`（方括号内 4 个整数）。
fn find_box(det: &str) -> Option<(i32, i32, i32, i32)> {
    find_all_boxes(det).into_iter().next()
}

/// 找片段里全部 `[x1,y1,x2,y2]`（`[[…],[…]]` 里的每个内层括号都算）。
fn find_all_boxes(det: &str) -> Vec<(i32, i32, i32, i32)> {
    let mut out = Vec::new();
    let bytes = det.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // `[[…],[…]]` 的外层 `[` 不是框：紧跟 `[` 的 `[` 直接跳过。
        if bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            i += 1;
            continue;
        }
        if bytes[i] == b'[' {
            if let Some(close) = det[i..].find(']') {
                let inner = &det[i + 1..i + close];
                let nums: Vec<i32> = inner
                    .split(',')
                    .map(str::trim)
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .unwrap_or_default();
                if nums.len() == 4 {
                    let (x1, y1, x2, y2) = (nums[0], nums[1], nums[2], nums[3]);
                    let (x1, y1, x2, y2) = (
                        x1.clamp(0, 999),
                        y1.clamp(0, 999),
                        x2.clamp(0, 999),
                        y2.clamp(0, 999),
                    );
                    if x2 > x1 && y2 > y1 {
                        out.push((x1, y1, x2, y2));
                    }
                }
                i += close + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// 框坐标 → 归一化 [`Word`]（0~999 → /999）。
fn word_from_box(text: &str, x1: i32, y1: i32, x2: i32, y2: i32) -> Word {
    Word {
        text: text.to_string(),
        x: x1 as f32 / COORD_MAX,
        y: y1 as f32 / COORD_MAX,
        w: (x2 - x1) as f32 / COORD_MAX,
        h: (y2 - y1) as f32 / COORD_MAX,
        score: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn models_url_derives_from_chat_completions_endpoint() {
        assert_eq!(
            models_url("http://127.0.0.1:10000/v1/chat/completions"),
            "http://127.0.0.1:10000/v1/models"
        );
        assert_eq!(
            models_url("http://127.0.0.1:10000/v1/chat/completions/"),
            "http://127.0.0.1:10000/v1/models"
        );
        assert_eq!(
            models_url("http://127.0.0.1:10000/v1"),
            "http://127.0.0.1:10000/v1/models"
        );
    }

    #[test]
    fn parse_det_format_single_and_multi() {
        let words = parse_unlimited_markup(
            "<|det|>text [10,20,110,60]<|/det|>对阵AI<|det|>text [200,20,300,60]<|/det|>我的联赛",
        );
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "对阵AI");
        assert!(approx(words[0].x, 10.0 / 999.0));
        assert!(approx(words[0].y, 20.0 / 999.0));
        assert!(approx(words[0].w, 100.0 / 999.0));
        assert_eq!(words[1].text, "我的联赛");
        assert_eq!(words[0].score, 1.0);
    }

    #[test]
    fn parse_det_format_skips_malformed_box() {
        // 框缺数字 → 跳过该段；第二段正常出词。
        let words = parse_unlimited_markup(
            "<|det|>text [10,20]<|/det|>丢弃<|det|>text [0,0,100,40]<|/det|>保留",
        );
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].text, "保留");
    }

    #[test]
    fn parse_ref_format_pairs_text_with_boxes() {
        let words = parse_unlimited_markup(
            "<|ref|>获得的主要奖励<|/ref|><|det|>[[100,200,400,240],[500,200,800,240]]<|/det|>",
        );
        assert_eq!(words.len(), 2);
        assert!(words.iter().all(|w| w.text == "获得的主要奖励"));
        assert!(approx(words[1].x, 500.0 / 999.0));
    }

    #[test]
    fn parse_ref_format_keeps_each_text_with_its_own_box() {
        let words = parse_unlimited_markup(concat!(
            "<|ref|>第一段<|/ref|><|det|>[[100,200,300,240]]<|/det|>",
            "<|ref|>第二段<|/ref|><|det|>[[500,600,800,640]]<|/det|>",
        ));
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "第一段");
        assert_eq!(words[1].text, "第二段");
        assert!(approx(words[0].x, 0.1));
        assert!(approx(words[1].x, 0.5));
    }

    #[test]
    fn parse_plain_text_falls_back_to_even_rows() {
        let words = parse_unlimited_markup("第一行\n第二行\n");
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "第一行");
        assert!(approx(words[0].y, 0.0));
        assert!(approx(words[1].y, 0.5));
        assert!(approx(words[1].h, 0.5));
        assert_eq!(words[0].score, 0.0);
        assert!(parse_unlimited_markup("   \n").is_empty());
    }

    #[test]
    fn encode_png_rgb_produces_png_signature() {
        // 2x1 BGRA：红（B=0,G=0,R=255）+ 绿（B=0,G=255,R=0）。
        let data = [0u8, 0, 255, 255, 0, 255, 0, 255];
        let img = Bgra {
            data: &data,
            w: 2,
            h: 1,
            stride: 8,
        };
        let png = encode_png_rgb(&img).expect("编码应成功");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(png.len() > 30);
    }

    /// 本地回环 HTTP 桩：接一个请求，按 `respond` 回包后关闭。
    /// ureq 发完请求即读响应；桩只读请求头 + Content-Length 体。
    fn serve_once<F>(respond: F) -> u16
    where
        F: FnOnce(&str) -> String + Send + 'static,
    {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定回环端口");
        let port = listener.local_addr().expect("取端口").port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("接受连接");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            // 读到请求头结束，再按 Content-Length 补读体。
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                    let len = head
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
            let body = respond(&req);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        });
        port
    }

    fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    fn client_on(port: u16) -> UnlimitedOcrClient {
        UnlimitedOcrClient::from_config(&UnlimitedOcrConfig {
            endpoint: format!("http://127.0.0.1:{port}/v1/chat/completions"),
            model: "Unlimited-OCR".to_string(),
            prompt: "document parsing.".to_string(),
            timeout_seconds: 10,
            extra: Default::default(),
        })
    }

    #[test]
    fn probe_succeeds_against_local_models_endpoint() {
        let port = serve_once(|req| {
            assert!(req.starts_with("GET /v1/models "));
            r#"{"data":[]}"#.to_string()
        });
        client_on(port).probe().expect("本地桩应探活成功");
    }

    #[test]
    fn recognize_parses_canned_chat_response() {
        let port = serve_once(|req| {
            assert!(req.starts_with("POST /v1/chat/completions "));
            assert!(req.contains("data:image/png;base64,"));
            assert!(req.contains("document parsing."));
            r#"{"choices":[{"message":{"content":"<|det|>text [10,20,110,60]<|/det|>对阵AI"}}]}"#
                .to_string()
        });
        // 1x1 全黑 BGRA 帧。
        let data = [0u8, 0, 0, 255];
        let img = Bgra {
            data: &data,
            w: 1,
            h: 1,
            stride: 4,
        };
        let words = client_on(port).recognize(&img).expect("本地桩应识别成功");
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].text, "对阵AI");
    }

    #[test]
    fn probe_fails_when_nothing_listens() {
        // 未监听端口：探活须失败（不 panic），调用方据此回退 Small。
        let client = client_on(1);
        assert!(client.probe().is_err());
    }

    /// 只接受连接、读完请求后挂起 `hang` 再关闭（模拟 VLM 服务 hang 住）。
    fn serve_hanging(hang: Duration) -> u16 {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定回环端口");
        let port = listener.local_addr().expect("取端口").port();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                    let len = head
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
            // 读完请求后挂起不回包。
            std::thread::sleep(hang);
            let _ = stream.write_all(b"");
        });
        port
    }

    #[test]
    fn from_config_clamps_timeout_to_30s_max_and_1s_min() {
        // P1-6：配置写 120 也不再生效 120s；写 0 不会变成 0 超时。
        let mk = |secs: i32| {
            UnlimitedOcrClient::from_config(&UnlimitedOcrConfig {
                timeout_seconds: secs,
                ..UnlimitedOcrConfig::default()
            })
        };
        assert_eq!(mk(120).timeout, Duration::from_secs(30));
        assert_eq!(mk(300).timeout, Duration::from_secs(30));
        assert_eq!(mk(5).timeout, Duration::from_secs(5));
        assert_eq!(mk(0).timeout, Duration::from_secs(1));
        assert_eq!(mk(-3).timeout, Duration::from_secs(1));
    }

    #[test]
    fn recognize_returns_within_timeout_when_server_hangs() {
        // P1-6：服务端 hang 住时同步调用必须在超时内返回，不无限阻塞。
        let port = serve_hanging(Duration::from_secs(20));
        let client = UnlimitedOcrClient::from_config(&UnlimitedOcrConfig {
            endpoint: format!("http://127.0.0.1:{port}/v1/chat/completions"),
            model: "Unlimited-OCR".to_string(),
            prompt: "document parsing.".to_string(),
            timeout_seconds: 2,
            extra: Default::default(),
        });
        let data = [0u8, 0, 0, 255];
        let img = Bgra {
            data: &data,
            w: 1,
            h: 1,
            stride: 4,
        };
        let start = std::time::Instant::now();
        let err = client.recognize(&img).unwrap_err();
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(15),
            "服务端 hang 住时识别应在超时内返回，实际 {elapsed:?}，错误：{err}"
        );
        assert!(matches!(err, UnlimitedOcrError::Http(_)), "应为 HTTP 超时错误：{err}");
    }

    #[test]
    fn recognize_stop_aware_abandons_hanging_request() {
        // P1-6：停机信号到达即放弃本帧，不等 10s 客户端超时。
        let port = serve_hanging(Duration::from_secs(20));
        let client = UnlimitedOcrClient::from_config(&UnlimitedOcrConfig {
            endpoint: format!("http://127.0.0.1:{port}/v1/chat/completions"),
            model: "Unlimited-OCR".to_string(),
            prompt: "document parsing.".to_string(),
            timeout_seconds: 10,
            extra: Default::default(),
        });
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let setter = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            setter.store(true, Ordering::Relaxed);
        });
        let data = [0u8, 0, 0, 255];
        let img = Bgra {
            data: &data,
            w: 1,
            h: 1,
            stride: 4,
        };
        let start = std::time::Instant::now();
        let err = client
            .recognize_stop_aware(&img, &flag)
            .unwrap_err();
        let elapsed = start.elapsed();
        assert!(
            matches!(err, UnlimitedOcrError::Stopped),
            "停机信号应返回 Stopped，实际：{err}"
        );
        assert!(
            elapsed < Duration::from_secs(8),
            "停机后应在远小于 10s 超时内返回，实际 {elapsed:?}"
        );
    }
}
