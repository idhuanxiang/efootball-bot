//! C edition's CPU SimdPaddle implementation lives in a packaged .NET worker.
//! No shell, no socket, one persistent process, bounded requests and responses.
use crate::{Bgra, Word};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
};
use std::time::{Duration, Instant};

const MAX_FRAME: usize = 64 * 1024 * 1024;
const MAX_RESPONSE: usize = 1024 * 1024;
const FRAME_TIMEOUT: Duration = Duration::from_secs(15);
const START_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_POLL: Duration = Duration::from_millis(25);

type Result<T> = std::result::Result<T, SimdError>;

#[derive(Debug)]
pub(crate) enum SimdError {
    Stopped,
    Failed(String),
}

impl std::fmt::Display for SimdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped => f.write_str("收到停机信号"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl From<io::Error> for SimdError {
    fn from(value: io::Error) -> Self {
        Self::Failed(value.to_string())
    }
}

struct Request {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    reply: SyncSender<Result<Vec<Word>>>,
}

pub(crate) struct SimdPaddle {
    child: Child,
    requests: SyncSender<Request>,
}

impl SimdPaddle {
    pub(crate) fn start(
        exe: &Path,
        models: &Path,
        tier: v2_core::config::OcrModelTier,
        det_limit: u32,
    ) -> Result<Self> {
        // Prevent implicit executable search when a caller passes a bare name.
        if !exe.is_absolute() || !exe.is_file() {
            return Err(SimdError::Failed("缺少随包 SimdPaddle OCR 助手".into()));
        }
        let mut cmd = Command::new(exe);
        cmd.arg(models)
            .arg(if tier == v2_core::config::OcrModelTier::Tiny {
                "tiny"
            } else {
                "small"
            })
            .arg(det_limit.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn()?;
        let mut input = child.stdin.take().expect("requested piped stdin");
        let mut output = BufReader::new(child.stdout.take().expect("requested piped stdout"));
        let (requests, pending) = mpsc::sync_channel::<Request>(1);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        // Keep process ownership on caller thread: timeout/stop can kill the
        // child even when the IO thread is blocked writing a frame or reading.
        let result = std::thread::Builder::new()
            .name("simd-paddle-pipe".into())
            .spawn(move || {
                let mut magic = [0; 4];
                let ready = output.read_exact(&mut magic).and_then(|_| {
                    if magic == *b"SPD1" {
                        Ok(())
                    } else {
                        Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "SimdPaddle 协议版本不匹配",
                        ))
                    }
                });
                let ok = ready.is_ok();
                if ready_tx.send(ready.map_err(SimdError::from)).is_err() || !ok {
                    return;
                }
                for req in pending {
                    let result = exchange(&mut input, &mut output, &req);
                    let ok = result.is_ok();
                    if req.reply.send(result).is_err() || !ok {
                        break;
                    }
                }
            });
        let worker = Self { child, requests };
        result?;
        wait_response(ready_rx, START_TIMEOUT, None)?;
        Ok(worker)
    }

    pub(crate) fn recognize(&self, img: &Bgra<'_>, stop: Option<&AtomicBool>) -> Result<Vec<Word>> {
        if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(SimdError::Stopped);
        }
        let pixels = pack_bgra(img)?;
        let (reply, response) = mpsc::sync_channel(1);
        self.requests
            .try_send(Request {
                width: img.w,
                height: img.h,
                pixels,
                reply,
            })
            .map_err(|e| SimdError::Failed(format!("SimdPaddle 请求队列不可用：{e}")))?;
        wait_response(response, FRAME_TIMEOUT, stop)
    }
}

impl Drop for SimdPaddle {
    fn drop(&mut self) {
        // Forced close unblocks both pipes; the IO thread is never joined on
        // the bot thread. Reap the process after a successful termination.
        if self.child.kill().is_ok() {
            let _ = self.child.wait();
        } else {
            let _ = self.child.try_wait();
        }
    }
}

fn wait_response<T>(
    rx: Receiver<Result<T>>,
    timeout: Duration,
    stop: Option<&AtomicBool>,
) -> Result<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(SimdError::Stopped);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(SimdError::Failed("SimdPaddle OCR 助手超时".into()));
        }
        let interval = if stop.is_some() {
            remaining.min(STOP_POLL)
        } else {
            remaining
        };
        match rx.recv_timeout(interval) {
            Ok(reply) => return reply,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(SimdError::Failed("SimdPaddle OCR 助手已退出".into()));
            }
        }
    }
}

fn pack_bgra(img: &Bgra<'_>) -> Result<Vec<u8>> {
    let row = img.w as usize * 4;
    let stride = img.stride as usize;
    let height = img.h as usize;
    if img.w == 0
        || img.h == 0
        || img.w > 8192
        || img.h > 8192
        || stride < row
        || row * height > MAX_FRAME
        || (height - 1).saturating_mul(stride).saturating_add(row) > img.data.len()
    {
        return Err(SimdError::Failed("SimdPaddle 收到无效 BGRA 帧".into()));
    }
    if stride == row {
        return Ok(img.data[..row * height].to_vec());
    }
    let mut packed = Vec::with_capacity(row * height);
    for y in 0..height {
        packed.extend_from_slice(&img.data[y * stride..y * stride + row]);
    }
    Ok(packed)
}

fn exchange(input: &mut impl Write, output: &mut impl Read, req: &Request) -> Result<Vec<Word>> {
    let mut header = [0; 8];
    header[..4].copy_from_slice(&req.width.to_le_bytes());
    header[4..].copy_from_slice(&req.height.to_le_bytes());
    input.write_all(&header)?;
    input.write_all(&req.pixels)?;
    input.flush()?;
    let mut len = [0; 4];
    output.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len == 0 || len > MAX_RESPONSE {
        return Err(SimdError::Failed("SimdPaddle 响应长度超过限制".into()));
    }
    let mut payload = vec![0; len];
    output.read_exact(&mut payload)?;
    decode_words(&payload)
}

fn decode_words(payload: &[u8]) -> Result<Vec<Word>> {
    let json: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|e| SimdError::Failed(format!("SimdPaddle 响应损坏：{e}")))?;
    let bad = || SimdError::Failed("SimdPaddle 返回无效词框".into());
    let rows = json.as_array().ok_or_else(bad)?;
    if rows.len() > 4096 {
        return Err(bad());
    }
    rows.iter()
        .map(|value| {
            let frac = |key: &str| {
                value
                    .get(key)
                    .and_then(|x| x.as_f64())
                    .filter(|x| (0.0..=1.0).contains(x))
                    .map(|x| x as f32)
                    .ok_or_else(bad)
            };
            let text = value
                .get("text")
                .and_then(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(bad)?
                .to_owned();
            Ok(Word {
                text,
                x: frac("x")?,
                y: frac("y")?,
                w: frac("w")?,
                h: frac("h")?,
                // SimdPaddle's RecognitionScore is a native raw score
                // (on current models usually >1); match C, don't re-scale.
                score: value
                    .get("score")
                    .and_then(|x| x.as_f64())
                    .map(|x| x as f32)
                    .filter(|x| x.is_finite())
                    .ok_or_else(bad)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_padded_bgra_without_reading_final_padding() {
        let source = [1, 2, 3, 4, 99, 5, 6, 7, 8];
        let image = Bgra {
            data: &source,
            w: 1,
            h: 2,
            stride: 5,
        };
        assert_eq!(pack_bgra(&image).unwrap(), [1, 2, 3, 4, 5, 6, 7, 8]);
        let invalid = Bgra {
            data: &source[..8],
            ..image
        };
        assert!(pack_bgra(&invalid).is_err());
    }

    #[test]
    fn rejects_corrupt_and_oversized_response() {
        let req = Request {
            width: 1,
            height: 1,
            pixels: vec![0; 4],
            reply: mpsc::sync_channel(1).0,
        };
        let size = ((MAX_RESPONSE + 1) as u32).to_le_bytes();
        assert!(exchange(&mut Vec::new(), &mut size.as_slice(), &req).is_err());
        assert!(decode_words(br#"[{"text":"a","x":2}]"#).is_err());
        assert!(decode_words(b"[]").unwrap().is_empty());
    }

    #[test]
    fn actual_c_backend_reads_weekly_settings_with_both_tiers() {
        let Some(exe) = std::env::var_os("EFOOTBALL_SIMD_WORKER_SOURCE") else {
            eprintln!("Set EFOOTBALL_SIMD_WORKER_SOURCE to run the packaged worker smoke test");
            return;
        };
        let exe = std::fs::canonicalize(exe).unwrap();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let models = repo.join("src/EfootballBot/models").canonicalize().unwrap();
        let path = repo.join("tests/EfootballBot.Tests/TestData/weekly/weekly_event_settings.png");
        let (pixels, w, h) = crate::load_image_bgra(&path).unwrap();
        let img = Bgra {
            data: &pixels,
            w,
            h,
            stride: w * 4,
        };
        use v2_core::config::OcrModelTier::{Small, Tiny};
        for tier in [Small, Tiny] {
            let mut helper = SimdPaddle::start(&exe, &models, tier, 0).unwrap();
            for expected in ["活动设置", "赛事等级"] {
                let words = helper.recognize(&img, None).unwrap();
                assert!(
                    words.iter().any(|w| w.text == expected && w.h > 0.0),
                    "missing {expected} for {tier:?}: {words:?}"
                );
                // Current C model emits raw, not necessarily probability scores.
                assert!(words.iter().all(|w| w.score.is_finite()));
            }
            helper.child.kill().unwrap();
            helper.child.wait().unwrap();
            assert!(matches!(
                helper.recognize(&img, None),
                Err(SimdError::Failed(_))
            ));
        }
    }

    #[test]
    fn cancelled_or_unanswered_worker_is_bounded() {
        let (_tx, rx) = mpsc::sync_channel::<Result<()>>(1);
        let stopped = AtomicBool::new(true);
        assert!(matches!(
            wait_response(rx, FRAME_TIMEOUT, Some(&stopped)),
            Err(SimdError::Stopped)
        ));
        let (_tx, rx) = mpsc::sync_channel::<Result<()>>(1);
        assert!(matches!(
            wait_response(rx, Duration::from_millis(1), None),
            Err(SimdError::Failed(_))
        ));
    }
}
