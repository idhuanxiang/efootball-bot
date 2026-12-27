//! 采样与自学习（G25，C# `DatasetSampleWriter` 的落盘口径）。
//!
//! - 手动采样：`manual_sample_start` 后 worker 每拍按间隔（`FrameDump.IntervalMs`，
//!   最小 800ms）把当前推理所用的原帧移交给有界后台队列，存为 PNG 到 `data/captures/<yyyyMMdd>/`；
//! - 可疑帧自动收集：`LearningConfig.CollectSuspicious` 开启时，
//!   识别失败快照按 `ThrottleSeconds` 节流，由后台写入 `data/diagnostics/unpaired-sampling/`；
//!   这类截图只诊断、不导出训练标签。
//! - 单日上限：`LearningConfig.MaxFramesPerDay`（默认 4000，C# 同款），超限停存并记日志；
//! - 注意：任务要求存 JPG，但 `jpeg-encoder` 不在本地 registry、离线拉不到，
//!   这里用 PNG（无损，C# `DatasetSampleWriter` 也是 PNG + YOLO `.txt` +
//!   `.meta.json`）；YOLO 标注见本文件 `audit_labels` /
//!   `save_training_frame`（引擎提供同一次捕获的截图与识别结果）；
//! - TeachingController（录制/复现）本波不做：需引擎决策拦截，属引擎侧。
//!
//! YOLO 自动标注（G-YOLO.txt，C# `AutoLabelGuard.cs` + `DatasetSampleWriter.cs`
//! 的落盘口径）：
//!
//! - `audit_labels`：阈值 0.65/0.25（≥0.65 进 clean，0.25–0.65 隔离到 review
//!   目录，<0.25 丢弃）；坐标夹 0..1，w/h >0.002 才保留；
//! - 反标拦截：右下角（cx≥0.70，cy≥0.78）被误检为 `btn_back` 的框一律剔除
//!   （过场/赛中/加载页的「跳过」按钮；C# 注：真返回只在左下/左上角，
//!   右下角的 btn_back 必为误检）；拦截到跳过反标且无 clean 框、无菜单
//!   返回词、画面为 InMatch/Unknown 时整帧丢弃（不写 PNG 也不写 .txt）；
//! - `save_training_frame`：同 stem 写 `.txt`（clean 框每行
//!   `class cx cy w h`，6 位小数，与 `training/` 标注格式一致）+ `classes.txt`
//!   （目录首次写一份）；无 clean 框时不写 `.txt`；review 框写
//!   `review/<stem>.txt`，不混入 clean 集；写盘失败静默不中断主循环。
//!
//! 注意：本模块的公开面只在 Windows 运行时（+ 单测）可达，Linux 构建不走
//! 这些路径——`dead_code` 是预期内的，`allow` 在此是有意的。
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use v2_bot::{engine::TrainingFrame, match_brain::PageKind};
use v2_vision::{Detect, Frame, Word, YOLO_CLASSES_11};

use crate::frame_ring::{FrameRing, LatestFrame};

type CaptureTime = chrono::DateTime<chrono::Local>;
const MANUAL_QUEUE_CAPACITY: usize = 4;
const MIN_CONTINUOUS_SAMPLE_INTERVAL_MS: i64 = 800;

/// Continuous manual and automatic sampling share one minimum cadence.
pub(crate) fn normalized_interval_ms(interval_ms: i64) -> i64 {
    interval_ms.max(MIN_CONTINUOUS_SAMPLE_INTERVAL_MS)
}

/// 自动标注接受阈值（C# `AutoLabelGuard.AcceptThreshold` = 0.65）。
pub const LABEL_ACCEPT_THRESHOLD: f32 = 0.65;
/// 自动标注复核阈值（C# `AutoLabelGuard.ReviewThreshold` = 0.25）。
pub const LABEL_REVIEW_THRESHOLD: f32 = 0.25;

/// 一条清洗后的 YOLO 标注（C# `CleanYoloBox`）。
#[derive(Debug, Clone, PartialEq)]
pub struct CleanYoloBox {
    /// 类别 id（`YOLO_CLASSES_11` 下标，0–10）。
    pub class_id: usize,
    /// 检测置信度。
    pub score: f32,
    /// 中心 x（归一化，已夹 0..1）。
    pub cx: f64,
    /// 中心 y（归一化，已夹 0..1）。
    pub cy: f64,
    /// 宽（归一化，已夹 0..1，>0.002）。
    pub w: f64,
    /// 高（归一化，已夹 0..1，>0.002）。
    pub h: f64,
}

impl CleanYoloBox {
    /// YOLO 标注行（C# `ToYoloLine`）：`"{ClassId} {Cx:F6} {Cy:F6} {W:F6} {H:F6}"`。
    #[must_use]
    pub fn to_yolo_line(&self) -> String {
        to_yolo_line(self.class_id, self.cx, self.cy, self.w, self.h)
    }
}

/// YOLO 标注行（6 位小数，与 `training/` 的标注格式一致）。
#[must_use]
pub fn to_yolo_line(class_id: usize, cx: f64, cy: f64, w: f64, h: f64) -> String {
    format!("{class_id} {cx:.6} {cy:.6} {w:.6} {h:.6}")
}

/// 被质量/反标门控拦截的伪标签记录（C# `RejectedBoxRecord`）。
#[derive(Debug, Clone, PartialEq)]
pub struct RejectedBox {
    /// 类别 id。
    pub class_id: usize,
    /// 检测置信度。
    pub score: f32,
    /// 中心 x / 中心 y / 宽 / 高（归一化，已夹 0..1）。
    pub cx: f64,
    pub cy: f64,
    pub w: f64,
    pub h: f64,
    /// 拦截原因（目前只有 `mislabel_skip_as_btn_back`）。
    pub reason: &'static str,
}

/// 单帧自动标注校验结果（C# `LabelAuditResult`；`Detect` 未实现
/// `PartialEq`，故本 struct 也不派生它）。
#[derive(Debug, Clone, Default)]
pub struct LabelAudit {
    /// 可进 clean 集的框。
    pub clean: Vec<CleanYoloBox>,
    /// 待复核的框（0.25–0.65，写 `review/` 目录，不进 clean 集）。
    pub review: Vec<Detect>,
    /// 被拦截的伪标签。
    pub rejected: Vec<RejectedBox>,
    /// 整帧丢弃（跳过反标 + 无 clean 框 + 无菜单返回词 + InMatch/Unknown）。
    pub drop_frame: bool,
    /// 整帧丢弃原因（`drop_frame` 为真时为 `Some("mislabel_skip_as_btn_back")`）。
    pub drop_reason: Option<&'static str>,
    /// 是否需复核（未丢弃且 review 非空或拦截到跳过反标）。
    pub needs_review: bool,
    /// OCR 难例原因（`inspect_ocr_hard_case`，见该函数注释）。
    pub ocr_hard_reasons: Vec<String>,
}

/// 「跳过」词（C# `AutoLabelGuard.SkipTokens`）。
const SKIP_TOKENS: &[&str] = &[
    "跳过",
    "skip",
    "快进",
    "按住跳过",
    "长按跳过",
    "長押し",
    "スキップ",
];

/// 菜单返回词（C# `AutoLabelGuard.MenuGuardTokens`）。
const MENU_GUARD_TOKENS: &[&str] = &[
    "返回",
    "取消",
    "上一步",
    "后退",
    "back",
    "cancel",
    "关闭",
    "close",
];

/// 审核一帧的 YOLO 检测框与 OCR 结果（C# `AutoLabelGuard.Audit`）。
///
/// `screen` 只用于整帧丢弃判定（InMatch/Unknown 才丢；菜单页不丢——
/// 菜单页的右下角 btn_back 误检只剔框，不丢帧）。
#[must_use]
pub fn audit_labels(detects: &[Detect], words: &[Word], screen: PageKind) -> LabelAudit {
    let mut audit = LabelAudit::default();
    let has_skip_word = has_skip_word_in_bottom_right(words);
    let has_menu_back_word = has_menu_back_word(words);

    for d in detects {
        if d.s < LABEL_REVIEW_THRESHOLD {
            continue;
        }
        if !(0..YOLO_CLASSES_11.len() as i32).contains(&d.c) {
            continue;
        }
        let class_id = d.c as usize;
        // v2 Detect 是左上 + 宽高；C# 用中心点：换算后夹 0..1。
        let w = f64::from(d.w).clamp(0.0, 1.0);
        let h = f64::from(d.h).clamp(0.0, 1.0);
        let cx = (f64::from(d.x) + f64::from(d.w) / 2.0).clamp(0.0, 1.0);
        let cy = (f64::from(d.y) + f64::from(d.h) / 2.0).clamp(0.0, 1.0);
        if w <= 0.002 || h <= 0.002 {
            continue;
        }
        // 反标拦截：右下角 btn_back 必为「跳过」误检（C# `IsCutsceneSkipMislabel`：
        // 几何判定，screen/词路参数原样忽略——即使同页左下角有真「返回」，
        // 右下角的 btn_back 也必为误检）。
        if YOLO_CLASSES_11[class_id] == "btn_back" && cx >= 0.70 && cy >= 0.78 {
            audit.rejected.push(RejectedBox {
                class_id,
                score: d.s,
                cx,
                cy,
                w,
                h,
                reason: "mislabel_skip_as_btn_back",
            });
            continue;
        }
        if d.s >= LABEL_ACCEPT_THRESHOLD {
            audit.clean.push(CleanYoloBox {
                class_id,
                score: d.s,
                cx,
                cy,
                w,
                h,
            });
        } else {
            audit.review.push(d.clone());
        }
    }

    // 若拦截到了右下角「跳过」反标，且当前帧没有其他可靠菜单 UI（纯过场动画），整帧丢弃。
    let has_skip_mislabel = audit
        .rejected
        .iter()
        .any(|r| r.reason == "mislabel_skip_as_btn_back");
    audit.drop_frame = has_skip_mislabel
        && audit.clean.is_empty()
        && !has_menu_back_word
        && matches!(screen, PageKind::InMatch | PageKind::Unknown);
    audit.drop_reason = if audit.drop_frame {
        Some("mislabel_skip_as_btn_back")
    } else {
        None
    };
    audit.ocr_hard_reasons = inspect_ocr_hard_case(words);
    audit.needs_review = !audit.drop_frame && (!audit.review.is_empty() || has_skip_mislabel);
    let _ = has_skip_word;
    audit
}

/// 右下角（中心 x≥0.65，y≥0.72）有「跳过」词（C# `HasSkipWordInBottomRight`；
/// `audit_labels` 里按 C# 原样算出后忽略——拦截本身是几何判定，见 `audit_labels`）。
#[must_use]
pub fn has_skip_word_in_bottom_right(words: &[Word]) -> bool {
    words.iter().any(|w| {
        f64::from(w.x) + f64::from(w.w) / 2.0 >= 0.65
            && f64::from(w.y) + f64::from(w.h) / 2.0 >= 0.72
            && SKIP_TOKENS
                .iter()
                .any(|t| v2_bot::ocr_norm::normalize_text(&w.text).contains(t))
    })
}

/// 任意 OCR 词含菜单返回词（C# `HasMenuBackWord`）。
#[must_use]
pub fn has_menu_back_word(words: &[Word]) -> bool {
    words.iter().any(|w| {
        let norm = v2_bot::ocr_norm::normalize_text(&w.text);
        MENU_GUARD_TOKENS.iter().any(|t| norm.contains(t))
    })
}

/// 检测是否包含 OCR 难例特征（C# `AutoLabelGuard.InspectOcrHardCase`）：
/// 低置信度词（0 < score < 0.78 且 ≥2 字）、比分冒号/斜杠 + 数字、
/// 过长合行（≥24 字）；原因形如 `low_conf:N` / `hard_digits_low_conf` /
/// `long_line_low_conf`。
///
/// 注意：按 vision-core 文档 `Word.score` 是 softmax 概率均值（0~1，
/// 与 C# 置信度同口径）；但引擎 `observe` 的 G02 注释称实测有原始
/// logit 均值不在区间内的情况，故 0.78 门的计数只是近似——
/// `ocr_hard` 只作采样参考，不单独分桶。
#[must_use]
pub fn inspect_ocr_hard_case(words: &[Word]) -> Vec<String> {
    if words.is_empty() {
        return Vec::new();
    }
    let mut reasons = Vec::new();
    let mut low_conf_count = 0;
    let mut has_ratio_or_score = false;
    let mut has_long_line = false;
    for w in words {
        if w.score > 0.0 && w.score < 0.78 && w.text.trim().chars().count() >= 2 {
            low_conf_count += 1;
        }
        if !has_ratio_or_score
            && (w.text.contains('/') || w.text.contains(':'))
            && w.text.chars().any(|c| c.is_ascii_digit())
        {
            has_ratio_or_score = true;
        }
        if !has_long_line && w.text.chars().count() >= 24 {
            has_long_line = true;
        }
    }
    if low_conf_count > 0 {
        reasons.push(format!("low_conf:{low_conf_count}"));
    }
    if has_ratio_or_score && low_conf_count > 0 {
        reasons.push("hard_digits_low_conf".to_string());
    }
    if has_long_line && low_conf_count > 0 {
        reasons.push("long_line_low_conf".to_string());
    }
    reasons
}

/// 标注写盘结果（`write_labels`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelWrite {
    /// 写了 clean `.txt`（review 框如有也写了 `review/`）。
    Clean,
    /// 无 clean 框，只写了 `review/<stem>.txt`。
    ReviewOnly,
    /// 无框可写（clean/review 皆空），什么都没写。
    None,
    /// 整帧丢弃（调用方不应调本函数；防御性返回）。
    Dropped,
}

/// 按审核结果写标注（C# `DatasetSampleWriter` 的 YOLO 部分）：
/// clean 框写 `<dir>/<stem>.txt`，review 框写 `<dir>/review/<stem>.txt`，
/// `classes.txt` 每目录写一份（已存在不重写）；无 clean 框时不写 `.txt`
///（与 C# `yoloTxt is not null` 才写一致）。
/// P1-11：写盘失败返回 `Err`（调用方按“未保存”处理，不计 `note_saved`），
/// 不再静默返回 `Clean`/`ReviewOnly` 谎称已存——PNG 写成功、txt 没写成的
/// 样本会被当成“无目标的负样本”喂回去（`CleanBoxes.Count==0` 那条老坑），
/// 调用方收到 Err 后会把 PNG + meta 一并删掉，不留残缺样本。
pub fn write_labels(dir: &Path, stem: &str, audit: &LabelAudit) -> Result<LabelWrite, String> {
    if audit.drop_frame {
        return Ok(LabelWrite::Dropped);
    }
    if audit.clean.is_empty() && audit.review.is_empty() {
        return Ok(LabelWrite::None);
    }
    if !audit.clean.is_empty() {
        // 先校验目录中的 classes.txt 是否与正式 11 类一致，避免混写旧 9 类目录。
        write_classes_txt(dir)
            .map_err(|e| format!("classes.txt 校验或写入失败（{stem}.txt）：{e}"))?;
        let lines: Vec<String> = audit.clean.iter().map(CleanYoloBox::to_yolo_line).collect();
        // 标签写失败要留痕 + 返回 Err：调用方删 PNG，不留“无目标负样本”。
        if let Err(e) = std::fs::write(dir.join(format!("{stem}.txt")), lines.join("\n") + "\n") {
            crate::file_log::write(
                "warn",
                &format!("采样标签写入失败（该帧会被当成负样本）：{stem}.txt：{e}"),
            );
            return Err(format!("采样标签写入失败（{stem}.txt）：{e}"));
        }
        if !audit.review.is_empty() {
            write_review_txt(dir, stem, &audit.review)
                .map_err(|e| format!("review 标签写入失败（{stem}.txt）：{e}"))?;
        }
        Ok(LabelWrite::Clean)
    } else {
        write_review_txt(dir, stem, &audit.review)
            .map_err(|e| format!("review 标签写入失败（{stem}.txt）：{e}"))?;
        Ok(LabelWrite::ReviewOnly)
    }
}

/// review 框写 `<dir>/review/<stem>.txt`（同 clean 格式；`classes.txt` 同写一份）。
/// 失败返回 `Err`（P1-11：调用方按“未保存”处理）。
fn write_review_txt(dir: &Path, stem: &str, review: &[Detect]) -> std::io::Result<()> {
    let review_dir = dir.join("review");
    std::fs::create_dir_all(&review_dir)?;
    write_classes_txt(&review_dir)?;
    let lines: Vec<String> = review
        .iter()
        .filter(|d| (0..YOLO_CLASSES_11.len() as i32).contains(&d.c))
        .map(|d| {
            let w = f64::from(d.w).clamp(0.0, 1.0);
            let h = f64::from(d.h).clamp(0.0, 1.0);
            let cx = (f64::from(d.x) + f64::from(d.w) / 2.0).clamp(0.0, 1.0);
            let cy = (f64::from(d.y) + f64::from(d.h) / 2.0).clamp(0.0, 1.0);
            to_yolo_line(d.c as usize, cx, cy, w, h)
        })
        .collect();
    std::fs::write(
        review_dir.join(format!("{stem}.txt")),
        lines.join("\n") + "\n",
    )
}

/// `classes.txt`（正式 11 类 `YOLO_CLASSES_11` 顺序，每目录一份）。
/// 若目录已存在旧版本/不匹配的 `classes.txt`，拒绝覆盖或混写并返回 `InvalidData`。
fn write_classes_txt(dir: &Path) -> std::io::Result<()> {
    let path = dir.join("classes.txt");
    if path.exists() {
        let existing = std::fs::read_to_string(&path)?;
        let lines: Vec<&str> = existing.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines == YOLO_CLASSES_11 {
            return Ok(());
        }
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            format!(
                "classes.txt 与正式 11 类不匹配（现有 {} 类，期望 {} 类）；已拒绝覆盖旧目录",
                lines.len(),
                YOLO_CLASSES_11.len()
            ),
        ));
    }
    std::fs::write(&path, YOLO_CLASSES_11.join("\n") + "\n")
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ManualSampleStatus {
    pub active: bool,
    pub interval_ms: i64,
    pub saved_today: u32,
    pub pending: u32,
    pub dropped_today: u32,
}

/// 手动采样状态（宿主持有；worker 每拍读它）。
#[derive(Debug)]
pub struct SamplingState {
    pub active: bool,
    pub interval_ms: i64,
    last_attempt: Option<Instant>,
    writer: Option<SyncSender<ManualSample>>,
    standalone_stop: Option<Arc<AtomicBool>>,
    pending_by_day: HashMap<String, u32>,
    pending_diagnostics_by_day: HashMap<String, u32>,
    dropped_today: u32,
    epoch: u64,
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
            last_attempt: None,
            writer: None,
            standalone_stop: None,
            pending_by_day: HashMap::new(),
            pending_diagnostics_by_day: HashMap::new(),
            dropped_today: 0,
            epoch: 0,
            saved_today: 0,
            day: String::new(),
            throttle: HashMap::new(),
        }
    }

    fn rollover_to(&mut self, today: String) {
        if self.day != today {
            self.day = today;
            self.saved_today = 0;
            self.dropped_today = 0;
            self.throttle.clear();
        }
    }

    fn day_rollover(&mut self, max_per_day: u32) -> bool {
        self.rollover_to(chrono::Local::now().format("%Y%m%d").to_string());
        self.at_limit(max_per_day)
    }

    fn at_limit(&self, max_per_day: u32) -> bool {
        self.saved_today
            .saturating_add(self.pending_by_day.get(&self.day).copied().unwrap_or(0))
            .saturating_add(self.pending_diagnostics_by_day.get(&self.day).copied().unwrap_or(0))
            >= max_per_day
    }

    /// 手动采样是否到点了（未激活 / 未到间隔 / 已到上限 → false）。
    pub fn manual_due(&mut self, now: Instant, max_per_day: u32) -> bool {
        if !self.active || self.day_rollover(max_per_day) {
            return false;
        }
        self.manual_interval_elapsed(now)
    }

    /// Independent capture can wake at the deadline rather than round up to a polling tick.
    pub(crate) fn standalone_retry_delay(&self, now: Instant) -> Duration {
        const POLL: Duration = Duration::from_millis(250);
        self.last_attempt
            .map(|last| {
                Duration::from_millis(normalized_interval_ms(self.interval_ms) as u64)
                    .saturating_sub(now.saturating_duration_since(last))
            })
            .filter(|left| !left.is_zero())
            .map_or(POLL, |left| left.min(POLL))
    }
    fn manual_interval_elapsed(&self, now: Instant) -> bool {
        self.last_attempt.is_none_or(|t| {
            now.saturating_duration_since(t) >= Duration::from_millis(normalized_interval_ms(self.interval_ms) as u64)
        })
    }

    /// 可疑帧是否可存（按 kind 节流 `throttle_secs` 秒 + 单日上限）。
    pub fn suspicious_due(
        &mut self,
        kind: &str,
        now: Instant,
        throttle_secs: u64,
        max_per_day: u32,
    ) -> bool {
        self.suspicious_due_on(kind, now, throttle_secs, max_per_day, chrono::Local::now().format("%Y%m%d").to_string())
    }

    fn suspicious_due_on(
        &mut self,
        kind: &str,
        now: Instant,
        throttle_secs: u64,
        max_per_day: u32,
        day: String,
    ) -> bool {
        self.rollover_to(day);
        if self.at_limit(max_per_day) {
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

    pub fn manual_ticket(&mut self, now: Instant, max_per_day: u32) -> Option<(u64, u32)> {
        self.manual_due(now, max_per_day).then_some((self.epoch, max_per_day))
    }

    fn settle_sample(&mut self, day: &str, saved: bool, diagnostic: bool) {
        let pending_by_day = if diagnostic {
            &mut self.pending_diagnostics_by_day
        } else {
            &mut self.pending_by_day
        };
        if let Some(pending) = pending_by_day.get_mut(day) {
            *pending -= 1;
            if *pending == 0 {
                pending_by_day.remove(day);
            }
        }
        if saved && self.day == day {
            self.saved_today += 1;
        }
    }

    pub fn set_standalone_stop(&mut self, stop: Option<Arc<AtomicBool>>) {
        if let Some(prev) = self.standalone_stop.take() {
            prev.store(true, Ordering::Release);
        }
        self.standalone_stop = stop;
    }

    pub fn stop_manual(&mut self) -> String {
        self.rollover_to(chrono::Local::now().format("%Y%m%d").to_string());
        self.active = false;
        if let Some(stop) = self.standalone_stop.take() {
            stop.store(true, Ordering::Release);
        }
        let pending: u32 = self.pending_by_day.values().sum();
        let saved = self.saved_today;
        let dropped = self.dropped_today;
        format!("手动采样已停止（今日已存 {saved} 帧，后台待写 {pending} 帧，队列丢弃 {dropped} 帧）")
    }

    pub fn status(&mut self) -> ManualSampleStatus {
        self.rollover_to(chrono::Local::now().format("%Y%m%d").to_string());
        ManualSampleStatus {
            active: self.active,
            interval_ms: self.interval_ms,
            saved_today: self.saved_today,
            pending: self.pending_by_day.values().sum(),
            dropped_today: self.dropped_today,
        }
    }
}

pub type SharedSampling = Arc<Mutex<SamplingState>>;

/// A diagnostic awaiting disk shares the daily quota with manual samples,
/// but not their cadence. Release the reservation on every rejection/failure
/// (including a disconnected queue), and credit only successful writes.
pub(crate) struct DiagnosticReservation {
    state: SharedSampling,
    day: Option<String>,
}

impl DiagnosticReservation {
    pub(crate) fn saved(mut self) {
        self.settle(true);
    }

    fn settle(&mut self, saved: bool) {
        if let Some(day) = self.day.take() {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).settle_sample(&day, saved, true);
        }
    }
}

impl Drop for DiagnosticReservation {
    fn drop(&mut self) {
        self.settle(false);
    }
}

pub(crate) fn reserve_diagnostic(
    state: &SharedSampling,
    at: &CaptureTime,
    now: Instant,
    throttle_secs: u64,
    max_per_day: u32,
) -> Option<DiagnosticReservation> {
    let day = at.format("%Y%m%d").to_string();
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    if !guard.suspicious_due_on("error", now, throttle_secs, max_per_day, day.clone()) {
        return None;
    }
    *guard.pending_diagnostics_by_day.entry(day.clone()).or_default() += 1;
    Some(DiagnosticReservation { state: Arc::clone(state), day: Some(day) })
}

#[must_use]
pub fn new_sampling() -> SharedSampling {
    Arc::new(Mutex::new(SamplingState::new()))
}

enum ManualSamplePayload {
    Trained(Box<TrainingFrame>),
    Raw(Frame),
}

struct ManualSample {
    frame: ManualSamplePayload,
    at: CaptureTime,
    day: String,
}

pub fn start_manual(state: &SharedSampling, data_dir: &Path, interval_ms: i64) -> Result<(), String> {
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    if guard.writer.is_none() {
        let (send, recv) = mpsc::sync_channel::<ManualSample>(MANUAL_QUEUE_CAPACITY);
        let state = Arc::downgrade(state);
        let data_dir = data_dir.to_path_buf();
        // Dropping the handle detaches the writer. Stop only disables new submissions;
        // channel ownership stays with the host and submitted samples can finish.
        std::thread::Builder::new().name("manual-samples".into()).spawn(move || {
            for ManualSample { frame, at, day } in recv {
                let saved = match frame {
                    ManualSamplePayload::Trained(frame) => save_training_frame(&data_dir, *frame, at).is_some(),
                    ManualSamplePayload::Raw(frame) => save_raw_manual_frame(&data_dir, frame, at).is_some(),
                };
                if let Some(state) = state.upgrade() {
                    state.lock().unwrap_or_else(|e| e.into_inner()).settle_sample(&day, saved, false);
                }
            }
        }).map_err(|e| format!("无法启动手动采样写盘线程：{e}"))?;
        guard.writer = Some(send);
    }
    if !guard.active {
        guard.epoch = guard.epoch.wrapping_add(1);
    }
    guard.interval_ms = normalized_interval_ms(interval_ms);
    guard.active = true;
    Ok(())
}

pub fn enqueue_manual(state: &SharedSampling, ticket: (u64, u32), frame: TrainingFrame) {
    enqueue_manual_payload(state, ticket, ManualSamplePayload::Trained(Box::new(frame)));
}

pub fn enqueue_raw_manual(state: &SharedSampling, ticket: (u64, u32), frame: Frame) {
    enqueue_manual_payload(state, ticket, ManualSamplePayload::Raw(frame));
}

fn enqueue_manual_payload(state: &SharedSampling, ticket: (u64, u32), frame: ManualSamplePayload) {
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    if !guard.active || guard.epoch != ticket.0 {
        return;
    }
    let now = Instant::now();
    let at = chrono::Local::now();
    let day = at.format("%Y%m%d").to_string();
    guard.rollover_to(day.clone());
    if guard.at_limit(ticket.1) || !guard.manual_interval_elapsed(now) {
        return;
    }
    guard.last_attempt = Some(now);
    let Some(writer) = guard.writer.as_ref() else {
        guard.dropped_today = guard.dropped_today.saturating_add(1);
        return;
    };
    match writer.try_send(ManualSample { frame, at, day: day.clone() }) {
        Ok(()) => *guard.pending_by_day.entry(day).or_default() += 1,
        Err(TrySendError::Full(_)) => guard.dropped_today = guard.dropped_today.saturating_add(1),
        Err(TrySendError::Disconnected(_)) => {
            guard.dropped_today = guard.dropped_today.saturating_add(1);
            guard.pending_by_day.clear();
            guard.writer = None;
        }
    }
}

/// Save one native-resolution manual snapshot synchronously and update `saved_today`.
pub fn save_snap_frame(
    state: &SharedSampling,
    data_dir: &Path,
    frame: Frame,
) -> Result<(PathBuf, u32, u32), String> {
    let mostly_black = frame.mostly_black();
    let image = LatestFrame::from_capture_full(&frame, mostly_black)
        .ok_or_else(|| "抓拍帧数据无效或为空".to_string())?;
    let (w, h) = (image.width, image.height);
    let at = chrono::Local::now();
    let day = at.format("%Y%m%d").to_string();
    let path = save_paired_image_at(
        data_dir,
        &image,
        "manual-snap",
        "单帧原图抓拍",
        &[],
        &[],
        PageKind::Unknown,
        at,
    )
    .ok_or_else(|| "写入原图 PNG 失败".to_string())?;
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    let now_day = chrono::Local::now().format("%Y%m%d").to_string();
    guard.rollover_to(now_day);
    if guard.day == day {
        guard.saved_today = guard.saved_today.saturating_add(1);
    }
    Ok((path, w, h))
}

/// The preview ring is deliberately absent: its newest image can be from another tick.
fn save_training_frame(data_dir: &Path, sample: TrainingFrame, at: CaptureTime) -> Option<PathBuf> {
    let (frame, obs, screen) = sample.into_parts();
    save_paired_image_at(
        data_dir,
        &LatestFrame::from_capture_full(&frame, obs.mostly_black)?,
        "manual",
        "手动采样",
        &obs.detects,
        &obs.words,
        screen,
        at,
    )
}

fn save_raw_manual_frame(data_dir: &Path, frame: Frame, at: CaptureTime) -> Option<PathBuf> {
    let mostly_black = frame.mostly_black();
    save_paired_image_at(
        data_dir,
        &LatestFrame::from_capture_full(&frame, mostly_black)?,
        "manual",
        "手动采样",
        &[],
        &[],
        PageKind::Unknown,
        at,
    )
}

/// Store auto-labels only when the same-frame audit accepts the sample.
pub fn save_collection_frame(data_dir: &Path, sample: TrainingFrame) -> Option<PathBuf> {
    let (frame, obs, screen) = sample.into_parts();
    let image = LatestFrame::from_capture_full(&frame, obs.mostly_black)?;
    save_collection_image(data_dir, &image, &obs, screen)
}

fn save_collection_image(
    data_dir: &Path,
    image: &LatestFrame,
    obs: &v2_bot::Observation,
    screen: PageKind,
) -> Option<PathBuf> {
    let audit = audit_labels(&obs.detects, &obs.words, screen);
    let clean = !audit.drop_frame && !audit.clean.is_empty() && !audit.needs_review;
    let dir = data_dir.join(if clean { "training" } else { "review" });
    let path = if clean {
        save_paired_image(&dir, image, "flow-training", screen.describe(),
                          &obs.detects, &obs.words, screen)?
    } else {
        save_image(&dir, image, "flow-review", screen.describe(), true)?
    };
    let ocr: Vec<_> = obs.words.iter().map(|word| serde_json::json!({
        "text": word.text, "x": word.x, "y": word.y, "w": word.w, "h": word.h, "score": word.score
    })).collect();
    let evidence = serde_json::json!({
        "same_capture": true, "screen": screen.describe(), "qualified_for_training": clean,
        "ocr": ocr, "review_boxes": audit.review.len(), "discarded_boxes": audit.rejected.len(),
    });
    if std::fs::write(path.with_extension("ocr.json"), evidence.to_string()).is_err() {
        remove_sample(&path);
        return None;
    }
    Some(path)
}

fn save_paired_image(
    data_dir: &Path,
    frame: &LatestFrame,
    kind: &str,
    detail: &str,
    detects: &[Detect],
    words: &[Word],
    screen: PageKind,
) -> Option<PathBuf> {
    save_paired_image_at(data_dir, frame, kind, detail, detects, words, screen, chrono::Local::now())
}

#[allow(clippy::too_many_arguments)]
fn save_paired_image_at(
    data_dir: &Path,
    frame: &LatestFrame,
    kind: &str,
    detail: &str,
    detects: &[Detect],
    words: &[Word],
    screen: PageKind,
    at: CaptureTime,
) -> Option<PathBuf> {
    let audit = audit_labels(detects, words, screen);
    if audit.drop_frame {
        return None;
    }
    let path = save_image_at(data_dir, frame, kind, detail, true, at)?;
    let dir = path.parent().unwrap_or(data_dir).to_path_buf();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // P1-11：标签落盘失败 → 样本不完整（PNG 无 txt 会被当成负样本），
    // 删 PNG + meta、按“未保存”返回，调用方不计 note_saved。
    let written = match write_labels(&dir, &stem, &audit) {
        Ok(w) => w,
        Err(e) => {
            crate::file_log::write("warn", &format!("采样标签写入失败（样本已丢弃）：{e}"));
            remove_sample(&path);
            return None;
        }
    };
    // 标注结果进 meta（读不到/解析失败静默跳过，不影响主流程）。
    let meta_path = path.with_extension("meta.json");
    if let Ok(text) = std::fs::read_to_string(&meta_path) {
        if let Ok(mut meta) = serde_json::from_str::<serde_json::Value>(&text) {
            let verdict = match written {
                LabelWrite::Clean => "clean",
                LabelWrite::ReviewOnly => "review",
                LabelWrite::None => "none",
                LabelWrite::Dropped => "dropped",
            };
            meta["labels"] = serde_json::json!({
                "verdict": verdict,
                "clean": audit.clean.len(),
                "review": audit.review.len(),
                "rejected": audit.rejected.len(),
                "needs_review": audit.needs_review,
                "ocr_hard": audit.ocr_hard_reasons,
            });
            // P1-11：meta 补写失败要留痕——补写可能已截断 meta.json，先尽力
            // 恢复原内容；PNG + 标签 txt 已完整落盘，样本本身可用，仍计数。
            if let Err(e) = std::fs::write(&meta_path, meta.to_string()) {
                let _ = std::fs::write(&meta_path, &text);
                crate::file_log::write(
                    "warn",
                    &format!(
                        "采样 meta 标注补写失败（已恢复原 meta，样本仍计）：{}：{e}",
                        meta_path.display()
                    ),
                );
            }
        }
    }
    if matches!(kind, "manual" | "manual-snap") {
        crate::yolo_lab::notify_sample(data_dir, &path);
    }
    Some(path)
}

/// 从帧环取最新帧落盘。返回落盘路径；无帧返回 `None`（调用方不报错）。
/// `kind` 为 `manual` 时进 `captures/<日期>/`，其余进 `suspicious/` 并追加 prompt。
pub fn save_latest_frame(
    data_dir: &Path,
    ring: &FrameRing,
    kind: &str,
    detail: &str,
) -> Option<PathBuf> {
    let frame = ring.lock().ok().and_then(|g| g.latest.clone())?;
    save_image(data_dir, &frame, kind, detail, false)
}

/// Failed inference cannot produce a training sample. Preserve its preview only
/// as a diagnostic screenshot with no YOLO sidecar.
pub fn save_unpaired_diagnostic(data_dir: &Path, ring: &FrameRing, detail: &str) -> Option<PathBuf> {
    let frame = ring.lock().ok().and_then(|g| g.latest.clone())?;
    save_unpaired_frame_at(data_dir, &frame, detail, chrono::Local::now())
}

pub(crate) fn save_unpaired_frame_at(
    data_dir: &Path,
    frame: &LatestFrame,
    detail: &str,
    at: CaptureTime,
) -> Option<PathBuf> {
    save_image_at(data_dir, frame, "unpaired-sampling", detail, false, at)
}

fn save_image(
    data_dir: &Path,
    frame: &LatestFrame,
    kind: &str,
    detail: &str,
    same_capture: bool,
) -> Option<PathBuf> {
    save_image_at(data_dir, frame, kind, detail, same_capture, chrono::Local::now())
}

fn remove_sample(path: &Path) {
    let _ = std::fs::remove_file(path);
    for ext in ["meta.json", "txt", "ocr.json"] {
        let _ = std::fs::remove_file(path.with_extension(ext));
    }
    if let Some((dir, name)) = path.parent().zip(path.with_extension("txt").file_name()) {
        let _ = std::fs::remove_file(dir.join("review").join(name));
    }
}

// Runs on the diagnostic writer. Stop when full, never prune user samples.
fn diagnostic_fits(dir: &Path, png_bytes: usize, detail_bytes: usize) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    let mut bytes = (png_bytes as u64).saturating_add(4096).saturating_add(6 * detail_bytes as u64);
    for entry in entries {
        let Ok(meta) = entry.and_then(|e| e.metadata()) else { return false };
        bytes = bytes.saturating_add(meta.len());
    }
    bytes <= 256 * 1024 * 1024
}

fn save_image_at(
    data_dir: &Path,
    frame: &LatestFrame,
    kind: &str,
    detail: &str,
    same_capture: bool,
    now: CaptureTime,
) -> Option<PathBuf> {
    let diagnostic = kind == "unpaired-sampling";
    let flow = matches!(kind, "flow-training" | "flow-review");
    let dir = if diagnostic {
        data_dir.join("diagnostics").join("unpaired-sampling")
    } else if flow {
        data_dir.to_path_buf()
    } else if matches!(kind, "manual" | "manual-snap") {
        data_dir
            .join("captures")
            .join(now.format("%Y%m%d").to_string())
    } else {
        data_dir.join("suspicious")
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    static SAMPLE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let png = frame.png()?;
    if diagnostic && !diagnostic_fits(&dir, png.len(), detail.len()) {
        return None;
    }
    let clock = now.format("%H%M%S%9f");
    let pid = std::process::id();
    let suffix = if kind == "manual" { String::new() } else { format!("-{kind}") };
    let path = loop {
        let seq = SAMPLE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{clock}_{pid}_{seq:016x}{suffix}.png"));
        let mut file = match std::fs::File::create_new(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        };
        let label = path.with_extension("txt");
        if path.with_extension("meta.json").exists() || path.with_extension("ocr.json").exists()
            || label.exists() || label.file_name().is_some_and(|name| dir.join("review").join(name).exists())
        {
            drop(file);
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let result = file.write_all(png);
        drop(file);
        if result.is_err() {
            remove_sample(&path);
            return None;
        }
        break path;
    };
    // meta（与 C# `.meta.json` 同口径的最小集：时间/尺寸/是否黑帧/说明）。
    let meta = serde_json::json!({
        "at": now.format("%Y-%m-%d %H:%M:%S").to_string(),
        "kind": kind,
        "width": frame.width,
        "height": frame.height,
        "black": frame.black,
        "same_capture": same_capture,
        "detail": detail,
    });
    // P1-11：meta 写失败时样本记录不完整——删 PNG、按“未保存”返回，
    // 调用方不计 note_saved（之前 `let _ =` 吞掉，计数照常）。
    if let Err(e) = std::fs::write(path.with_extension("meta.json"), meta.to_string()) {
        crate::file_log::write(
            "warn",
            &format!("采样 meta 写入失败（样本已丢弃）：{}：{e}", path.display()),
        );
        remove_sample(&path);
        return None;
    }
    if !matches!(kind, "manual" | "manual-snap") && !diagnostic && !flow {
        let prompt = dir.join(format!("{}-prompt.md", now.format("%Y%m%d")));
        let line = format!(
            "- {} `{}` {}：{}\n",
            now.format("%H:%M:%S"),
            path.file_name().unwrap_or_default().to_string_lossy(),
            kind,
            detail
        );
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

// ---------------------------------------------------------------------------
// 样本列表（B6 `list_samples`）：扫描磁盘样本目录，返回元数据
// ---------------------------------------------------------------------------

/// 一条磁盘样本的元数据（只读元数据，不读图片字节）。
#[derive(Debug, Clone, Serialize)]
pub struct SampleItem {
    /// 绝对路径（前端“定位文件”用）。
    pub path: String,
    /// 相对 data 目录的路径（如 `captures/20261205/120000.png`）。
    pub rel_path: String,
    /// 文件名。
    pub name: String,
    /// 来源目录：`manual`（captures/）或 `suspicious`。
    pub source: String,
    /// 采样 kind（meta.kind；无 meta 时从文件名推断）。
    pub kind: String,
    /// 采样时间 `YYYY-MM-DD HH:MM:SS`（meta.at；无 meta 时从文件名/修改时间推断）。
    pub at: String,
    pub width: u32,
    pub height: u32,
    pub black: bool,
    pub detail: String,
    /// YOLO 标注结论（meta.labels.verdict：clean/review/none/dropped；无标注为 `None`）。
    pub labels_verdict: Option<String>,
    pub labels_clean: u32,
    pub labels_review: u32,
    /// 同 stem 的 YOLO `.txt` 是否存在（clean 集）。
    pub has_txt: bool,
}

/// `list_samples` 的返回：最新在前的本页 + 命中总数（分页/截断时用）。
#[derive(Debug, Clone, Serialize)]
pub struct SampleList {
    pub items: Vec<SampleItem>,
    pub total: usize,
}

/// `list_samples` 的过滤参数（空串 = 不过滤）。
#[derive(Debug, Clone, Default)]
pub struct SampleFilter {
    /// 来源：`manual` / `suspicious` / 空 = 全部。
    pub source: String,
    /// kind：如 `stale` / `manual` / 空 = 全部。
    pub kind: String,
    /// 日期 `yyyyMMdd` / 空 = 全部（可疑帧按 meta.at 或修改时间归属）。
    pub date: String,
    /// 返回上限（1..=1000，默认 100）。
    pub limit: usize,
}

fn meta_string(meta: &serde_json::Value, key: &str) -> String {
    meta.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn meta_u32(meta: &serde_json::Value, key: &str) -> u32 {
    meta.get(key).and_then(|v| v.as_u64()).unwrap_or(0) as u32
}

fn meta_bool(meta: &serde_json::Value, key: &str) -> bool {
    meta.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn mtime_string(path: &Path) -> String {
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
    chrono::DateTime::<chrono::Local>::from(mtime)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// 由一条 PNG 路径拼一条 `SampleItem`；meta 损坏/缺失时按无 meta 处理，
/// 不丢整条记录。`date_dir` 为手动采样所在的日期目录名（`yyyyMMdd`），
/// 可疑帧传空串。
fn sample_item_from_path(data_dir: &Path, path: &Path, source: &str, date_dir: &str) -> SampleItem {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // 相对路径统一用正斜杠：Windows 上 `to_string_lossy` 会给出
    // `captures\20261205\120000.png`，前端拿它做展示/拼接会与
    // Linux 表现不一致（单测也一直因此在本机失败）。
    let rel_path = path
        .strip_prefix(data_dir)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| name.clone());
    let meta_path = path.with_extension("meta.json");
    let meta: Option<serde_json::Value> = std::fs::read_to_string(&meta_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());

    // kind：meta 优先；无 meta 时手动采样即 `manual`，可疑帧从
    // 文件名首个横杠后取（兼容旧的 HHMMSS-<kind>.png）。
    let kind = match &meta {
        Some(m) => {
            let k = meta_string(m, "kind");
            if !k.is_empty() {
                k
            } else if source == "manual" {
                "manual".to_string()
            } else {
                stem.split_once('-')
                    .map(|(_, k)| k.to_string())
                    .unwrap_or_default()
            }
        }
        None => {
            if source == "manual" {
                "manual".to_string()
            } else {
                stem.split_once('-')
                    .map(|(_, k)| k.to_string())
                    .unwrap_or_default()
            }
        }
    };
    // at：meta 优先；无 meta 时手动采样由日期目录 + 文件名拼出，
    // 可疑帧用文件修改时间。
    let at = match &meta {
        Some(m) => {
            let a = meta_string(m, "at");
            if !a.is_empty() {
                a
            } else {
                mtime_string(path)
            }
        }
        None => {
            if source == "manual"
                && date_dir.len() == 8
                && stem.len() >= 6
                && stem[..6].chars().all(|c| c.is_ascii_digit())
            {
                format!(
                    "{}-{}-{} {}:{}:{}",
                    &date_dir[..4],
                    &date_dir[4..6],
                    &date_dir[6..8],
                    &stem[..2],
                    &stem[2..4],
                    &stem[4..6],
                )
            } else {
                mtime_string(path)
            }
        }
    };
    let (labels_verdict, labels_clean, labels_review) = match &meta {
        Some(m) => match m.get("labels") {
            Some(l) => (
                l.get("verdict")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                meta_u32(l, "clean"),
                meta_u32(l, "review"),
            ),
            None => (None, 0, 0),
        },
        None => (None, 0, 0),
    };
    SampleItem {
        path: path.to_string_lossy().into_owned(),
        rel_path,
        name,
        source: source.to_string(),
        kind,
        at,
        width: meta.as_ref().map(|m| meta_u32(m, "width")).unwrap_or(0),
        height: meta.as_ref().map(|m| meta_u32(m, "height")).unwrap_or(0),
        black: meta
            .as_ref()
            .map(|m| meta_bool(m, "black"))
            .unwrap_or(false),
        detail: meta
            .as_ref()
            .map(|m| meta_string(m, "detail"))
            .unwrap_or_default(),
        labels_verdict,
        labels_clean,
        labels_review,
        has_txt: path.with_extension("txt").exists(),
    }
}

fn is_png(path: &Path) -> bool {
    path.extension()
        .map(|e| e.eq_ignore_ascii_case("png"))
        .unwrap_or(false)
}

/// 扫描 `data/captures/<日期>/` 与 `data/suspicious/`，返回元数据列表
///（最新在前；只读目录与 `.meta.json`，不读图片字节；单个文件损坏
/// 不影响整表——坏 meta 按无 meta 处理，坏目录直接跳过）。
pub fn list_samples(data_dir: &Path, filter: &SampleFilter) -> Vec<SampleItem> {
    let mut out: Vec<SampleItem> = Vec::new();
    let want_source = |s: &str| filter.source.is_empty() || filter.source == s;
    let want_kind = |k: &str| filter.kind.is_empty() || filter.kind == k;
    let want_date = |at: &str| {
        filter.date.is_empty()
            || at.get(..10).map(|d| d.replace('-', "")).as_deref() == Some(filter.date.as_str())
    };

    // 手动采样：captures/<yyyyMMdd>/*.png（日期目录不符直接跳过整目录）。
    if want_source("manual") {
        let caps = data_dir.join("captures");
        if let Ok(rd) = std::fs::read_dir(&caps) {
            for entry in rd.flatten() {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let date_dir = entry.file_name().to_string_lossy().into_owned();
                if !filter.date.is_empty() && date_dir != filter.date {
                    continue;
                }
                if let Ok(files) = std::fs::read_dir(&dir) {
                    for f in files.flatten() {
                        let p = f.path();
                        if !is_png(&p) {
                            continue;
                        }
                        let item = sample_item_from_path(data_dir, &p, "manual", &date_dir);
                        if want_kind(&item.kind) && want_date(&item.at) {
                            out.push(item);
                        }
                    }
                }
            }
        }
    }
    // 可疑帧：suspicious/*.png（日期过滤按 at 归属）。
    if want_source("suspicious") {
        let sus = data_dir.join("suspicious");
        if let Ok(rd) = std::fs::read_dir(&sus) {
            for entry in rd.flatten() {
                let p = entry.path();
                if !is_png(&p) {
                    continue;
                }
                let item = sample_item_from_path(data_dir, &p, "suspicious", "");
                if want_kind(&item.kind) && want_date(&item.at) {
                    out.push(item);
                }
            }
        }
    }
    // 最新在前（at 是 `YYYY-MM-DD HH:MM:SS`，字典序即时间序）；
    // 同一秒内按路径倒序（后写的文件名通常更大）。
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.path.cmp(&a.path)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_ring::{new_frame_ring, LatestFrame};

    #[test]
    fn diagnostic_space_respects_existing_files() {
        let dir = std::env::temp_dir().join(format!("yolo-budget-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("prior.meta.json");
        std::fs::write(&path, [0u8; 128]).unwrap();
        assert!(diagnostic_fits(&dir, 1024, 100));
        assert!(!diagnostic_fits(&dir, 256 * 1024 * 1024 - 4096, 0));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn diagnostic_reservation_shares_quota_without_claiming_a_pending_manual_write() {
        let state = new_sampling();
        let at = chrono::Local::now();
        let now = Instant::now();
        let reserved = reserve_diagnostic(&state, &at, now, 1, 1).unwrap();
        {
            let mut guard = state.lock().unwrap();
            guard.active = true;
            assert!(guard.at_limit(1));
            assert!(guard.pending_by_day.is_empty());
            assert_eq!(guard.saved_today, 0);
            assert!(!guard.manual_due(now, 1));
        }
        drop(reserved); // Full/disconnected queue or failed disk write.
        assert!(state.lock().unwrap().manual_due(now, 1));
        reserve_diagnostic(&state, &at, now + Duration::from_secs(2), 1, 1)
            .unwrap().saved();
        let guard = state.lock().unwrap();
        assert!(guard.pending_diagnostics_by_day.is_empty());
        assert_eq!(guard.saved_today, 1);
        assert!(guard.at_limit(1));
    }

    #[test]
    fn sampling_state_throttles_and_caps() {
        let mut s = SamplingState::new();
        let t0 = Instant::now();
        assert!(!s.manual_due(t0, 4000), "未激活不采");
        s.active = true;
        s.interval_ms = 5000;
        assert!(s.manual_due(t0, 4000));
        s.last_attempt = Some(t0);
        s.saved_today += 1;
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
    fn continuous_sampling_uses_800ms_floor_without_changing_default_or_quota() {
        assert_eq!(v2_core::config::FrameDumpConfig::default().interval_ms, 10_000);
        assert_eq!(normalized_interval_ms(10_000), 10_000);
        for interval in [-1, 0, 799, 800] {
            assert_eq!(normalized_interval_ms(interval), 800);
            let mut s = SamplingState::new();
            s.active = true;
            s.interval_ms = interval;
            let now = Instant::now();
            s.last_attempt = Some(now);
            assert!(!s.manual_due(now + Duration::from_millis(799), 2));
            assert_eq!(s.standalone_retry_delay(now), Duration::from_millis(250));
            assert_eq!(
                s.standalone_retry_delay(now + Duration::from_millis(799)),
                Duration::from_millis(1),
            );
            assert!(s.manual_due(now + Duration::from_millis(800), 2));
            s.saved_today = 2;
            assert!(!s.manual_due(now + Duration::from_millis(800), 2));
        }
        assert_eq!(normalized_interval_ms(801), 801);
    }
    #[test]
    fn manual_pending_reserves_daily_slots_and_stop_keeps_queue() {
        let state = new_sampling();
        let mut s = state.lock().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        s.writer = Some(tx);
        s.active = true;
        let now = Instant::now();
        let ticket = s.manual_ticket(now, 1).unwrap();
        let day = s.day.clone();
        s.pending_by_day.insert(day.clone(), 1);
        s.last_attempt = Some(now);
        assert!(!s.manual_due(now + Duration::from_secs(10), ticket.1));
        let status = s.stop_manual();
        assert!(status.contains("后台待写 1 帧"));
        assert_eq!(rx.try_recv().err(), Some(mpsc::TryRecvError::Empty));
        assert!(s.manual_ticket(now + Duration::from_secs(10), 2).is_none());
        s.settle_sample(&day, true, false);
        assert_eq!(s.saved_today, 1);
        assert!(s.pending_by_day.is_empty());
        s.rollover_to("20990101".into());
        s.pending_by_day.insert(day.clone(), 1);
        s.settle_sample(&day, true, false);
        assert_eq!(s.saved_today, 0);
    }

    #[test]
    fn paired_saves_at_identical_instant_keep_both_images_and_their_labels() {
        let dir = std::env::temp_dir().join(format!("v2-sample-unique-{}", std::process::id()));
        let at = chrono::Local::now();
        let first = LatestFrame::new(vec![255, 0, 0], 1, 1, false, std::time::SystemTime::now());
        let second = LatestFrame::new(vec![0, 255, 0], 1, 1, false, std::time::SystemTime::now());
        let a = save_paired_image_at(&dir, &first, "manual", "first",
            &[detect(4, 0.9, 0.2, 0.1, 0.2, 0.1)], &[], PageKind::MainMenu, at).unwrap();
        let b = save_paired_image_at(&dir, &second, "manual", "second",
            &[detect(4, 0.9, 0.6, 0.1, 0.2, 0.1)], &[], PageKind::MainMenu, at).unwrap();
        let snap = save_paired_image_at(&dir, &first, "manual-snap", "snap",
            &[], &[], PageKind::Unknown, at).unwrap();
        assert_eq!(snap.parent(), a.parent());
        assert!(!snap.with_extension("txt").exists());
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), first.png().unwrap());
        assert_eq!(std::fs::read(&b).unwrap(), second.png().unwrap());
        assert_ne!(std::fs::read(a.with_extension("txt")).unwrap(),
                   std::fs::read(b.with_extension("txt")).unwrap());
        assert!(std::fs::read_to_string(a.with_extension("meta.json")).unwrap().contains("first"));
        assert!(std::fs::read_to_string(b.with_extension("meta.json")).unwrap().contains("second"));
        remove_sample(&a);
        assert!(!a.exists() && !a.with_extension("txt").exists());
        assert!(b.exists() && b.with_extension("txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn raw_manual_sampling_saves_non_black_frame_and_updates_saved_today() {
        let dir = std::env::temp_dir().join(format!(
            "v2-raw-manual-sample-{}-{}",
            std::process::id(),
            chrono::Local::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let state = new_sampling();
        start_manual(&state, &dir, 2000).unwrap();
        let ticket = {
            let mut s = state.lock().unwrap();
            s.manual_ticket(Instant::now(), 10).unwrap()
        };
        let frame = Frame {
            w: 4,
            h: 4,
            stride: 16,
            bgra: vec![200u8; 64],
            dbg: String::new(),
        };
        enqueue_raw_manual(&state, ticket, frame);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if state.lock().unwrap().saved_today >= 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(state.lock().unwrap().saved_today, 1);
        let stop_msg = state.lock().unwrap().stop_manual();
        assert!(stop_msg.contains("今日已存 1 帧"));
        let _ = std::fs::remove_dir_all(&dir);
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
        ring.lock().unwrap().latest = Some(std::sync::Arc::new(LatestFrame::new(
            vec![0; 640 * 360 * 3], 640, 360, false, std::time::SystemTime::now(),
        )));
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

    #[test]
    fn list_samples_scans_both_dirs_and_filters() {
        let dir = std::env::temp_dir().join(format!("v2-sample-list-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let caps = dir.join("captures").join("20261205");
        let caps_old = dir.join("captures").join("20261204");
        let sus = dir.join("suspicious");
        for d in [&caps, &caps_old, &sus] {
            std::fs::create_dir_all(d).unwrap();
        }
        let png = b"\x89PNG\r\n\x1a\n";
        let write_meta = |p: &Path, meta: &str| {
            std::fs::write(p, png).unwrap();
            std::fs::write(p.with_extension("meta.json"), meta).unwrap();
        };
        // 手动：12-05 两条（一条带标注结论 + .txt，一条无 meta），12-04 一条。
        write_meta(
            &caps.join("120000.png"),
            r#"{"at":"2026-12-05 12:00:00","kind":"manual","width":1280,"height":720,"black":false,"detail":"手动采样","labels":{"verdict":"clean","clean":3,"review":1,"rejected":0,"needs_review":false,"ocr_hard":[]}}"#,
        );
        std::fs::write(caps.join("120000.txt"), "0 0.5 0.5 0.1 0.1\n").unwrap();
        std::fs::write(caps.join("120100.png"), png).unwrap();
        write_meta(
            &caps_old.join("235959.png"),
            r#"{"at":"2026-12-04 23:59:59","kind":"manual","width":1280,"height":720,"black":false,"detail":"手动采样"}"#,
        );
        // 可疑：stale 一条（带 meta），error 一条（无 meta，kind 从文件名取）。
        write_meta(
            &sus.join("120200-stale.png"),
            r#"{"at":"2026-12-05 12:02:00","kind":"stale","width":1280,"height":720,"black":false,"detail":"陈旧帧"}"#,
        );
        std::fs::write(sus.join("120300-error.png"), png).unwrap();
        // 非 png 文件不应进表。
        std::fs::write(sus.join("20261205-prompt.md"), "- x\n").unwrap();

        let all = list_samples(&dir, &SampleFilter::default());
        assert_eq!(all.len(), 5, "3 条手动 + 2 条可疑");
        // 最新在前（at 字典序即时间序）。
        assert!(
            all.windows(2).all(|w| w[0].at >= w[1].at),
            "应按 at 倒序：{:?}",
            all.iter().map(|i| &i.at).collect::<Vec<_>>()
        );
        let by_name = |n: &str| all.iter().find(|i| i.name == n).unwrap();
        let m = by_name("120000.png");
        assert_eq!(m.source, "manual");
        assert_eq!(m.kind, "manual");
        assert_eq!(m.at, "2026-12-05 12:00:00");
        assert_eq!(m.width, 1280);
        assert_eq!(m.labels_verdict.as_deref(), Some("clean"));
        assert_eq!(m.labels_clean, 3);
        assert_eq!(m.labels_review, 1);
        assert!(m.has_txt);
        assert_eq!(m.rel_path, "captures/20261205/120000.png");
        // 无 meta 的手动帧：at 由日期目录 + 文件名拼出。
        assert_eq!(by_name("120100.png").at, "2026-12-05 12:01:00");
        assert_eq!(by_name("120100.png").labels_verdict, None);
        assert!(!by_name("120100.png").has_txt);
        // 无 meta 的可疑帧：kind 从文件名取。
        assert_eq!(by_name("120300-error.png").kind, "error");
        assert_eq!(by_name("120300-error.png").source, "suspicious");

        // 过滤：来源 / kind / 日期。
        let manual = list_samples(
            &dir,
            &SampleFilter {
                source: "manual".to_string(),
                ..Default::default()
            },
        );
        assert_eq!(manual.len(), 3);
        let stale = list_samples(
            &dir,
            &SampleFilter {
                kind: "stale".to_string(),
                ..Default::default()
            },
        );
        assert_eq!(stale.len(), 1);
        let day5 = list_samples(
            &dir,
            &SampleFilter {
                date: "20261205".to_string(),
                ..Default::default()
            },
        );
        // 12-05：手动 2 条 + 可疑 stale 1 条；无 meta 的 error 帧按本地
        // 修改时间归属（时区不同结果不同），不断言它，只断言不含 12-04 的。
        for n in ["120000.png", "120100.png", "120200-stale.png"] {
            assert!(day5.iter().any(|i| i.name == n), "12-05 应含 {n}");
        }
        assert!(day5.iter().all(|i| i.name != "235959.png"));
        let day4 = list_samples(
            &dir,
            &SampleFilter {
                date: "20261204".to_string(),
                ..Default::default()
            },
        );
        assert!(day4.iter().any(|i| i.name == "235959.png"));
        assert!(day4.iter().all(|i| i.name != "120000.png"));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn detect(c: i32, s: f32, x: f32, y: f32, w: f32, h: f32) -> Detect {
        Detect { c, s, x, y, w, h }
    }

    fn word(text: &str, x: f32, y: f32, w: f32, h: f32, score: f32) -> Word {
        Word {
            text: text.to_string(),
            x,
            y,
            w,
            h,
            score,
        }
    }

    #[test]
    fn yolo_line_is_six_decimals() {
        assert_eq!(
            to_yolo_line(4, 0.5, 0.116, 0.571, 0.06),
            "4 0.500000 0.116000 0.571000 0.060000"
        );
    }

    #[test]
    fn audit_splits_clean_review_and_drops_low() {
        // 类别 4（item_row）0.9 → clean；类别 2（btn_confirm）0.5 → review；
        // 0.2 → 丢弃；类别 11 越界 → 丢弃；w 0.001 → 丢弃。
        let audit = audit_labels(
            &[
                detect(4, 0.9, 0.4, 0.1, 0.2, 0.1),
                detect(2, 0.5, 0.4, 0.3, 0.2, 0.1),
                detect(2, 0.2, 0.4, 0.5, 0.2, 0.1),
                detect(11, 0.9, 0.4, 0.5, 0.2, 0.1),
                detect(4, 0.9, 0.4, 0.5, 0.001, 0.1),
            ],
            &[],
            PageKind::MainMenu,
        );
        assert_eq!(audit.clean.len(), 1);
        assert_eq!(audit.clean[0].class_id, 4);
        assert_eq!(
            audit.clean[0].to_yolo_line(),
            "4 0.500000 0.150000 0.200000 0.100000"
        );
        assert_eq!(audit.review.len(), 1);
        assert!(!audit.drop_frame);
        assert!(audit.needs_review, "有 review 框应需复核");
    }

    #[test]
    fn audit_intercepts_bottom_right_btn_back_and_drops_cutscene() {
        // btn_back（类别 1）中心 (0.85, 0.85) → 右下角误检，剔除；
        // 无 clean 框、无菜单返回词、InMatch → 整帧丢弃。
        let audit = audit_labels(
            &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
            &[word("跳过", 0.8, 0.85, 0.1, 0.05, 1.0)],
            PageKind::InMatch,
        );
        assert_eq!(audit.clean.len(), 0);
        assert_eq!(audit.rejected.len(), 1);
        assert_eq!(audit.rejected[0].reason, "mislabel_skip_as_btn_back");
        assert!(audit.drop_frame);
        assert_eq!(audit.drop_reason, Some("mislabel_skip_as_btn_back"));
        assert!(!audit.needs_review, "丢弃的帧不需复核");
        // 同页有真「返回」词 → 不丢帧（只剔框）。
        let audit2 = audit_labels(
            &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
            &[word("返回", 0.1, 0.1, 0.1, 0.05, 1.0)],
            PageKind::InMatch,
        );
        assert!(!audit2.drop_frame);
        // 菜单页 → 不丢帧。
        let audit3 = audit_labels(
            &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
            &[],
            PageKind::MainMenu,
        );
        assert!(!audit3.drop_frame);
        // 左下角 btn_back 不是误检（cx < 0.70）→ 进 clean。
        let audit4 = audit_labels(
            &[detect(1, 0.9, 0.05, 0.8, 0.1, 0.1)],
            &[],
            PageKind::InMatch,
        );
        assert_eq!(audit4.clean.len(), 1);
        assert!(!audit4.drop_frame);
    }

    #[test]
    fn inspect_ocr_hard_case_reasons() {
        // 低置信度词 + 含数字的比分冒号 → low_conf + hard_digits_low_conf；
        // 24 字长行 + 低置信度 → long_line_low_conf。
        let reasons = inspect_ocr_hard_case(&[
            word("1:0", 0.1, 0.1, 0.1, 0.05, 0.5),
            word(
                "这是一行很长很长很长很长很长很长的正文内容啊啊啊",
                0.1,
                0.2,
                0.5,
                0.05,
                0.5,
            ),
        ]);
        assert!(
            reasons.iter().any(|r| r == "low_conf:2"),
            "原因：{reasons:?}"
        );
        assert!(reasons.contains(&"hard_digits_low_conf".to_string()));
        assert!(reasons.contains(&"long_line_low_conf".to_string()));
        assert!(inspect_ocr_hard_case(&[]).is_empty());
    }

    #[test]
    fn write_labels_writes_txt_and_classes_once() {
        let dir = std::env::temp_dir().join(format!("v2-labels-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audit = audit_labels(
            &[
                detect(4, 0.9, 0.4, 0.1, 0.2, 0.1),
                detect(2, 0.5, 0.4, 0.3, 0.2, 0.1),
            ],
            &[],
            PageKind::MainMenu,
        );
        assert_eq!(
            write_labels(&dir, "120000", &audit).unwrap(),
            LabelWrite::Clean
        );
        let txt = std::fs::read_to_string(dir.join("120000.txt")).unwrap();
        assert_eq!(txt, "4 0.500000 0.150000 0.200000 0.100000\n");
        let classes = std::fs::read_to_string(dir.join("classes.txt")).unwrap();
        let class_lines: Vec<&str> = classes.lines().collect();
        assert_eq!(class_lines, YOLO_CLASSES_11);
        // review 框进了 review/ 子目录。
        let review_txt = std::fs::read_to_string(dir.join("review").join("120000.txt")).unwrap();
        assert!(review_txt.starts_with("2 "));
        // 无 clean 框时不写 .txt。
        let audit2 = audit_labels(
            &[detect(2, 0.5, 0.4, 0.3, 0.2, 0.1)],
            &[],
            PageKind::MainMenu,
        );
        assert_eq!(
            write_labels(&dir, "120001", &audit2).unwrap(),
            LabelWrite::ReviewOnly
        );
        assert!(!dir.join("120001.txt").exists());
        assert!(dir.join("review").join("120001.txt").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_labels_preserves_11_class_ids_and_refuses_legacy_9_class_dir() {
        let audit = audit_labels(
            &[
                detect(9, 0.9, 0.4, 0.1, 0.2, 0.1),
                detect(10, 0.85, 0.7, 0.8, 0.2, 0.1),
            ],
            &[],
            PageKind::MainMenu,
        );
        assert_eq!(audit.clean.len(), 2);
        assert_eq!(audit.clean[0].class_id, 9);
        assert_eq!(audit.clean[1].class_id, 10);

        let dir = std::env::temp_dir().join(format!("v2-labels-legacy9-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = "player_card\nbtn_back\nbtn_cancel\ncoin_bar\nmatch_hud\nmodal_dialog\nmain_menu\nsettings_row\nloading_spinner\n";
        std::fs::write(dir.join("classes.txt"), legacy).unwrap();
        let err = write_labels(&dir, "should_fail", &audit).unwrap_err();
        assert!(err.contains("11"), "unexpected error: {err}");
        assert!(!dir.join("should_fail.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("classes.txt")).unwrap(), legacy);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_labels_reports_failure_on_unwritable_target() {
        // P1-11：写目标不可写（dir 本身是个文件）时返回 Err，不谎称已存；
        // 调用方收到 Err 后不计 note_saved。
        let file =
            std::env::temp_dir().join(format!("v2-labels-fail-{}.tmp", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let audit = audit_labels(
            &[detect(4, 0.9, 0.4, 0.1, 0.2, 0.1)],
            &[],
            PageKind::MainMenu,
        );
        let err = write_labels(&file, "120000", &audit).expect_err("不可写目标应返回 Err");
        assert!(err.contains("120000"), "错误应指明哪个样本：{err}");
        std::fs::remove_file(&file).ok();
    }

    #[test]
    fn flow_collection_retains_clean_training_and_unlabelled_review_separately() {
        let dir = std::env::temp_dir().join(format!("v2-flow-labels-{}", std::process::id()));
        let image = LatestFrame::new(vec![42, 18, 120], 1, 1, false, std::time::SystemTime::now());
        let mut obs = v2_bot::Observation::default();
        obs.words.push(word("我的联赛", 0.2, 0.4, 0.1, 0.05, 0.95));
        obs.detects.push(detect(4, 0.95, 0.2, 0.4, 0.2, 0.1));
        let clean = save_collection_image(&dir, &image, &obs, PageKind::MainMenu).unwrap();
        assert!(clean.starts_with(dir.join("training")));
        assert!(clean.with_extension("txt").is_file());
        let evidence = std::fs::read_to_string(clean.with_extension("ocr.json")).unwrap();
        assert!(evidence.contains("我的联赛"));
        assert!(evidence.contains(r#""qualified_for_training":true"#));
        obs.detects[0].s = 0.4;
        let review = save_collection_image(&dir, &image, &obs, PageKind::MainMenu).unwrap();
        assert!(review.starts_with(dir.join("review")));
        assert!(!review.with_extension("txt").exists());
        let evidence = std::fs::read_to_string(review.with_extension("ocr.json")).unwrap();
        assert!(evidence.contains(r#""qualified_for_training":false"#));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_with_labels_drops_cutscene_and_writes_clean() {
        let dir = std::env::temp_dir().join(format!("v2-labels-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = LatestFrame::new(vec![216, 53, 8], 1, 1, false, std::time::SystemTime::now());
        let ring = new_frame_ring();
        ring.lock().unwrap().latest = Some(std::sync::Arc::new(LatestFrame::new(
            vec![0, 0, 255], 1, 1, false, std::time::SystemTime::now(),
        )));
        // 过场跳过反标帧 → 整帧丢弃，什么都不写。
        let dropped = save_paired_image(
            &dir,
            &image,
            "manual",
            "手动采样",
            &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
            &[word("跳过", 0.8, 0.85, 0.1, 0.05, 1.0)],
            PageKind::InMatch,
        );
        assert!(dropped.is_none());
        assert!(
            std::fs::read_dir(dir.join("captures"))
                .map(|mut d| d.next().is_none())
                .unwrap_or(true),
            "丢弃帧不应落盘"
        );
        // 正常帧 → PNG + .txt + meta.labels。
        let path = save_paired_image(
            &dir,
            &image,
            "manual",
            "手动采样",
            &[detect(4, 0.9, 0.4, 0.1, 0.2, 0.1)],
            &[],
            PageKind::MainMenu,
        )
        .expect("正常帧应落盘");
        assert!(path.with_extension("txt").exists());
        assert_eq!(std::fs::read(&path).unwrap(), image.png().unwrap());
        let diagnostic = save_unpaired_diagnostic(&dir, &ring, "OCR 失败").unwrap();
        assert!(diagnostic.starts_with(dir.join("diagnostics").join("unpaired-sampling")));
        assert!(!diagnostic.with_extension("txt").exists());
        assert_ne!(std::fs::read(&path).unwrap(), std::fs::read(&diagnostic).unwrap());
        let diag_meta = std::fs::read_to_string(diagnostic.with_extension("meta.json")).unwrap();
        assert!(diag_meta.contains(r#""same_capture":false"#));
        let meta = std::fs::read_to_string(path.with_extension("meta.json")).expect("meta 应存在");
        assert!(meta.contains(r#""same_capture":true"#));
        assert!(
            meta.contains("\"verdict\":\"clean\""),
            "meta 应记 verdict：{meta}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn manual_sample_queue_full_and_disconnected_never_block_or_leak_pending() {
        let (tx, rx) = mpsc::sync_channel(1);
        let today = chrono::Local::now().format("%Y%m%d").to_string();
        let mut state = SamplingState::new();
        state.active = true;
        state.epoch = 1;
        state.day = today.clone();
        state.writer = Some(tx);
        let shared = Arc::new(Mutex::new(state));

        let mk_frame = || Frame {
            bgra: vec![128; 16],
            w: 2,
            h: 2,
            stride: 8,
            dbg: String::new(),
        };

        enqueue_raw_manual(&shared, (1, 100), mk_frame());
        {
            let mut g = shared.lock().unwrap();
            let s = g.status();
            assert_eq!((s.pending, s.dropped_today), (1, 0));
            g.last_attempt = None;
        }

        // Queue full: must drop without blocking and keep pending == 1.
        enqueue_raw_manual(&shared, (1, 100), mk_frame());
        {
            let mut g = shared.lock().unwrap();
            let s = g.status();
            assert_eq!((s.pending, s.dropped_today), (1, 1));
            g.last_attempt = None;
        }

        // Disconnected writer: drops, clears pending_by_day, and detaches writer.
        drop(rx);
        enqueue_raw_manual(&shared, (1, 100), mk_frame());
        let mut g = shared.lock().unwrap();
        let s = g.status();
        assert_eq!((s.pending, s.dropped_today), (0, 2));
        assert!(g.writer.is_none());
    }
}
