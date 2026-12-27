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
    /// 待复核的框（低置信度或按钮语义冲突，只写入 `review/`）。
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

fn valid_detection(d: &Detect) -> bool {
    (LABEL_REVIEW_THRESHOLD..=1.0).contains(&d.s)
        && (0..YOLO_CLASSES_11.len() as i32).contains(&d.c)
        && [d.x, d.y, d.w, d.h].into_iter().all(f32::is_finite)
        && d.w > 0.002
        && d.h > 0.002
}

// 两类右下角蓝色按钮极相似。仅核对同一个框的文字和重叠类别，
// 冲突时保留原始候选给复审，不用 OCR 改写类别或决定按键。
fn footer_conflict(d: &Detect, detects: &[Detect], words: &[Word]) -> bool {
    let (cx, cy) = (d.x + d.w / 2., d.y + d.h / 2.);
    if !matches!(d.c, 2 | 10) || cx < 0.65 || cy < 0.72 {
        return false;
    }
    let inside = |x, y| (d.x..=d.x + d.w).contains(&x) && (d.y..=d.y + d.h).contains(&y);
    words.iter().any(|word| {
        inside(word.x + word.w / 2., word.y + word.h / 2.)
            && v2_bot::footer_caption(word).is_some_and(|label| (label == "跳过") != (d.c == 10))
    }) || detects.iter().any(|other| {
        matches!((d.c, other.c), (2, 10) | (10, 2))
            && valid_detection(other)
            && inside(other.x + other.w / 2., other.y + other.h / 2.)
            && (other.x..=other.x + other.w).contains(&cx)
            && (other.y..=other.y + other.h).contains(&cy)
    })
}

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
    let has_menu_back_word = has_menu_back_word(words);

    for d in detects {
        if !valid_detection(d) {
            continue;
        }
        let class_id = d.c as usize;
        // v2 Detect 是左上 + 宽高；C# 用中心点：换算后夹 0..1。
        let w = f64::from(d.w).clamp(0.0, 1.0);
        let h = f64::from(d.h).clamp(0.0, 1.0);
        let cx = (f64::from(d.x) + f64::from(d.w) / 2.0).clamp(0.0, 1.0);
        let cy = (f64::from(d.y) + f64::from(d.h) / 2.0).clamp(0.0, 1.0);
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
        if d.s >= LABEL_ACCEPT_THRESHOLD && !footer_conflict(d, detects, words) {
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
    audit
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
    // 只有待复核框时也要核对父目录，不能在旧九类样本下创建十一类子目录。
    write_classes_txt(dir)
        .map_err(|e| format!("classes.txt 校验或写入失败（{stem}.txt）：{e}"))?;
    if !audit.review.is_empty() {
        write_review_txt(dir, stem, &audit.review)
            .map_err(|e| format!("review 标签写入失败（{stem}.txt）：{e}"))?;
    }
    if !audit.clean.is_empty() {
        let lines: Vec<String> = audit.clean.iter().map(CleanYoloBox::to_yolo_line).collect();
        // 标签写失败要留痕 + 返回 Err：调用方删 PNG，不留“无目标负样本”。
        if let Err(e) = std::fs::write(dir.join(format!("{stem}.txt")), lines.join("\n") + "\n") {
            if !audit.review.is_empty() {
                let _ = std::fs::remove_file(dir.join("review").join(format!("{stem}.txt")));
            }
            crate::file_log::write(
                "warn",
                &format!("采样标签写入失败（该帧会被当成负样本）：{stem}.txt：{e}"),
            );
            return Err(format!("采样标签写入失败（{stem}.txt）：{e}"));
        }
        Ok(LabelWrite::Clean)
    } else {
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
            // P1-11：原子重写 meta.json（先写临时文件再替换），避免截断损坏。
            let tmp_meta = meta_path.with_extension("json.tmp");
            if let Err(e) = std::fs::write(&tmp_meta, meta.to_string()) {
                let _ = std::fs::remove_file(&tmp_meta);
                crate::file_log::write(
                    "warn",
                    &format!(
                        "采样 meta 标注临时文件写入失败（已保留原 meta，样本仍计）：{}：{e}",
                        meta_path.display()
                    ),
                );
            } else {
                let _ = std::fs::remove_file(&meta_path);
                if let Err(e) = std::fs::rename(&tmp_meta, &meta_path) {
                    let _ = std::fs::write(&meta_path, &text);
                    let _ = std::fs::remove_file(&tmp_meta);
                    crate::file_log::write(
                        "warn",
                        &format!(
                            "采样 meta 标注替换失败（已恢复原 meta，样本仍计）：{}：{e}",
                            meta_path.display()
                        ),
                    );
                }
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
mod tests;
