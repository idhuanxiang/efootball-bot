//! 采样与自学习（G25，C# `DatasetSampleWriter` 的落盘口径）。
//!
//! - 手动采样：`manual_sample_start` 后 worker 每拍按间隔（`FrameDump.IntervalMs`，
//!   最小 2000ms）把帧环里的最新帧存为 PNG 到 `data/captures/<yyyyMMdd>/HHmmss-<n>.png`；
//! - 可疑帧自动收集：`LearningConfig.CollectSuspicious` 开启时，
//!   出错/陈旧重建/可疑页时按 kind 节流（`ThrottleSeconds`）存到 `data/suspicious/`，
//!   并追加当日 `prompt.md`（未知页提示，需人工标注）；
//! - 单日上限：`LearningConfig.MaxFramesPerDay`（默认 4000，C# 同款），超限停存并记日志；
//! - 注意：任务要求存 JPG，但 `jpeg-encoder` 不在本地 registry、离线拉不到，
//!   这里用 PNG（无损，C# `DatasetSampleWriter` 也是 PNG + YOLO `.txt` +
//!   `.meta.json`；本波只落图 + meta，不写 YOLO 标注——标注需引擎的
//!   `FrameQualityFilter`/`AutoLabelGuard`，属引擎侧，见报告）；
//! - TeachingController（录制/复现）本波不做：需引擎决策拦截，属引擎侧。
//!
//! 注意：本模块的公开面只在 Windows 运行时（+ 单测）可达，Linux 构建不走
//! 这些路径——`dead_code` 是预期内的，`allow` 在此是有意的。
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::frame_ring::FrameRing;

/// 手动采样状态（宿主持有；worker 每拍读它）。
#[derive(Debug)]
pub struct SamplingState {
    pub active: bool,
    pub interval_ms: i64,
    pub last_saved: Option<Instant>,
    pub saved_today: u32,
    pub day: String,
    throttle: HashMap<String, Instant>,
}

impl SamplingState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            active: false,
            interval_ms: 5000,
            last_saved: None,
            saved_today: 0,
            day: String::new(),
            throttle: HashMap::new(),
        }
    }

    /// 今天是否已到上限（`max_per_day` 由 `LearningConfig` 传）。
    fn day_rollover(&mut self, max_per_day: u32) -> bool {
        let today = chrono::Local::now().format("%Y%m%d").to_string();
        if self.day != today {
            self.day = today;
            self.saved_today = 0;
            self.throttle.clear();
        }
        self.saved_today >= max_per_day
    }

    /// 手动采样是否到点了（未激活 / 未到间隔 / 已到上限 → false）。
    pub fn manual_due(&mut self, now: Instant, max_per_day: u32) -> bool {
        if !self.active || self.day_rollover(max_per_day) {
            return false;
        }
        match self.last_saved {
            Some(t) => {
                now.duration_since(t) >= Duration::from_millis(self.interval_ms.max(2000) as u64)
            }
            None => true,
        }
    }

    /// 可疑帧是否可存（按 kind 节流 `throttle_secs` 秒 + 单日上限）。
    pub fn suspicious_due(
        &mut self,
        kind: &str,
        now: Instant,
        throttle_secs: u64,
        max_per_day: u32,
    ) -> bool {
        if self.day_rollover(max_per_day) {
            return false;
        }
        match self.throttle.get(kind) {
            Some(t) if now.duration_since(*t) < Duration::from_secs(throttle_secs.max(1)) => false,
            _ => {
                self.throttle.insert(kind.to_string(), now);
                true
            }
        }
    }

    /// 记一次落盘成功。
    pub fn note_saved(&mut self, now: Instant) {
        self.last_saved = Some(now);
        self.saved_today += 1;
    }
}

pub type SharedSampling = Arc<Mutex<SamplingState>>;

#[must_use]
pub fn new_sampling() -> SharedSampling {
    Arc::new(Mutex::new(SamplingState::new()))
}

/// 从帧环取最新帧落盘。返回落盘路径；无帧返回 `None`（调用方不报错）。
/// `kind` 为 `manual` 时进 `captures/<日期>/`，其余进 `suspicious/` 并追加 prompt。
pub fn save_latest_frame(
    data_dir: &Path,
    ring: &FrameRing,
    kind: &str,
    detail: &str,
) -> Option<PathBuf> {
    let frame = ring.lock().ok().and_then(|g| g.clone())?;
    let now = chrono::Local::now();
    let dir = if kind == "manual" {
        data_dir
            .join("captures")
            .join(now.format("%Y%m%d").to_string())
    } else {
        data_dir.join("suspicious")
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let n = now.format("%H%M%S").to_string();
    let name = if kind == "manual" {
        format!("{n}.png")
    } else {
        format!("{n}-{kind}.png")
    };
    let path = dir.join(name);
    if std::fs::write(&path, &frame.png).is_err() {
        return None;
    }
    // meta（与 C# `.meta.json` 同口径的最小集：时间/尺寸/是否黑帧/说明）。
    let meta = serde_json::json!({
        "at": now.format("%Y-%m-%d %H:%M:%S").to_string(),
        "kind": kind,
        "width": frame.width,
        "height": frame.height,
        "black": frame.black,
        "detail": detail,
    });
    let _ = std::fs::write(path.with_extension("meta.json"), meta.to_string());
    if kind != "manual" {
        let prompt = dir.join(format!("{}-prompt.md", now.format("%Y%m%d")));
        let line = format!(
            "- {} `{}` {}：{}\n",
            now.format("%H:%M:%S"),
            path.file_name().unwrap_or_default().to_string_lossy(),
            kind,
            detail
        );
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&prompt)
        {
            let _ = f.write_all(line.as_bytes());
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_ring::{new_frame_ring, LatestFrame};

    #[test]
    fn sampling_state_throttles_and_caps() {
        let mut s = SamplingState::new();
        let t0 = Instant::now();
        assert!(!s.manual_due(t0, 4000), "未激活不采");
        s.active = true;
        s.interval_ms = 5000;
        assert!(s.manual_due(t0, 4000));
        s.note_saved(t0);
        assert!(
            !s.manual_due(t0 + Duration::from_secs(4), 4000),
            "间隔未到不采"
        );
        assert!(s.manual_due(t0 + Duration::from_secs(5), 4000));
        // 可疑帧按 kind 节流 60s。
        assert!(s.suspicious_due("stale", t0, 60, 4000));
        assert!(!s.suspicious_due("stale", t0 + Duration::from_secs(30), 60, 4000));
        assert!(s.suspicious_due("error", t0 + Duration::from_secs(30), 60, 4000));
        // 单日上限。
        s.saved_today = 4000;
        assert!(!s.manual_due(t0 + Duration::from_secs(10), 4000));
    }

    #[test]
    fn save_latest_frame_writes_png_and_meta() {
        let ring = new_frame_ring();
        let dir = std::env::temp_dir().join(format!("v2-sample-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            save_latest_frame(&dir, &ring, "manual", "x").is_none(),
            "无帧不写盘"
        );
        *ring.lock().unwrap() = Some(LatestFrame {
            png: b"\x89PNG\r\n\x1a\n".to_vec(),
            width: 640,
            height: 360,
            black: false,
            at: std::time::SystemTime::now(),
        });
        let path = save_latest_frame(&dir, &ring, "manual", "手动采样").unwrap();
        assert!(path.exists());
        assert!(path.with_extension("meta.json").exists());
        let sus = save_latest_frame(&dir, &ring, "stale", "陈旧帧重建").unwrap();
        assert!(sus.parent().unwrap().ends_with("suspicious"));
        assert!(dir
            .join("suspicious")
            .join(format!(
                "{}-prompt.md",
                chrono::Local::now().format("%Y%m%d")
            ))
            .exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
