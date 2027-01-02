//! In-process PP-OCRv6 for game frames. The host supplies the shared ORT runtime.
mod caption;
pub use caption::next_caption;
mod image;
mod reuse;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ReadMode { Full, Menu, Field, Card }

mod recognition;
mod digits;
use recognition::{Recognition, recognize_parallel};
use std::time::{Duration, Instant};

/// Bounded counters for OCR menu cache efficiency and invalidation reasons.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct OcrCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub invalidations_layout: u64,
    pub invalidations_pixel: u64,
    pub invalidations_mode: u64,
    pub invalidations_idle: u64,
    /// Exact menu or crop hits for successful postprocessing line reads;
    /// separate from the raw OCR hit-rate denominator.
    pub reread_hits: u64,
}

impl OcrCacheStats {
    /// Total invalidations across all tracked reasons.
    #[must_use]
    pub fn total_invalidations(&self) -> u64 {
        self.invalidations_layout
            .saturating_add(self.invalidations_pixel)
            .saturating_add(self.invalidations_mode)
            .saturating_add(self.invalidations_idle)
    }

    /// Cache hit rate in `[0.0, 1.0]`, or `None` when no lookups occurred.
    #[must_use]
    pub fn hit_rate(&self) -> Option<f64> {
        let total = self.hits.saturating_add(self.misses);
        if total > 0 { Some(self.hits as f64 / total as f64) } else { None }
    }
}

/// Wall times for the last successful full OCR request, excluding image capture.
#[derive(Clone, Copy, Default, Debug)]
pub struct OcrTimings {
    pub preprocess: Duration,
    pub detect: Duration,
    pub boxes: Duration,
    pub recognize: Duration,
    pub reread: Duration,
    pub lines: usize,
    pub cached: usize,
}

impl OcrTimings {
    /// Preprocessing duration (image resize and normalization).
    #[must_use]
    pub fn prep(&self) -> Duration {
        self.preprocess
    }

    /// Model inference duration (detector + recognizer + optional reread).
    #[must_use]
    pub fn infer(&self) -> Duration {
        self.detect + self.recognize + self.reread
    }

    /// Postprocessing duration (connected-components box extraction).
    #[must_use]
    pub fn post(&self) -> Duration {
        self.boxes
    }

    /// Total wall time across prep, infer, and post stages.
    #[must_use]
    pub fn total(&self) -> Duration {
        self.prep() + self.infer() + self.post()
    }
}

#[test]
fn ocr_timings_breakdown_matches_total() {
    let t = OcrTimings {
        preprocess: Duration::from_millis(4),
        detect: Duration::from_millis(12),
        boxes: Duration::from_millis(3),
        recognize: Duration::from_millis(15),
        reread: Duration::from_millis(2),
        lines: 8,
        cached: 3,
    };
    assert_eq!(t.prep(), Duration::from_millis(4));
    assert_eq!(t.infer(), Duration::from_millis(29));
    assert_eq!(t.post(), Duration::from_millis(3));
    assert_eq!(t.total(), Duration::from_millis(36));
}

#[test]
fn dml_warmup_heights_include_windowed_titlebar_aspect_for_small() {
    assert_eq!(RustOcr::dml_warmup_heights_for(800, false), vec![480]);
    assert_eq!(RustOcr::dml_warmup_heights_for(832, false), vec![480, 512]);
    assert_eq!(RustOcr::dml_warmup_heights_for(832, true), vec![480]);
}

#[test]
fn ocr_cache_stats_tracks_hit_rate_and_invalidations() {
    let mut s = OcrCacheStats::default();
    assert_eq!(s.hit_rate(), None);
    assert_eq!(s.total_invalidations(), 0);
    s.hits = 3;
    s.misses = 1;
    s.invalidations_pixel = 1;
    s.invalidations_mode = 2;
    assert_eq!(s.hit_rate(), Some(0.75));
    assert_eq!(s.total_invalidations(), 3);
}

mod text;

use std::{error::Error, fs, path::Path, sync::Arc};

use ort::{
    environment::Environment,
    session::{builder::{PrepackedWeights, SessionBuilder}, Session},
    value::TensorRef,
};

use crate::{Bgra, Word, REREAD_MAX_W};
use image::{Region, Resampler, DET_NORM, REC_NORM};
use text::{Components, Decoder, TextBox};

const LINE_HEIGHT: usize = 48;
struct LineProfile {
    direct_batches: bool,
    parallel_resize: bool,
    max_width: usize,
    bucket_width: usize,
    batch_size: usize,
}

impl LineProfile {
    fn for_tier(tiny: bool) -> Self {
        if tiny {
            Self { direct_batches: true, parallel_resize: true, max_width: 320, bucket_width: 48, batch_size: 16 }
        } else {
            Self { direct_batches: true, parallel_resize: false, max_width: 640, bucket_width: 32, batch_size: 4 }
        }
    }
}

#[derive(Clone, Copy)]
struct Line {
    bounds: TextBox,
    crop: Region,
    width: usize,
    padded_width: usize,
}

// Resampler::write overwrites every active element including all padding.
// Never shrink between detector and recognition calls, or expose the tail to ORT.
fn tensor_view(storage: &mut Vec<f32>, len: usize) -> &mut [f32] {
    if storage.len() < len { storage.resize(len, 0.0); }
    &mut storage[..len]
}

// Normalized detector pixels are finite. Compare small blocks without a
// per-element branch, but stop on the first changed block during transitions.
fn same_input(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.chunks(128).zip(b.chunks(128)).all(|(x, y)| {
        x.iter().zip(y).fold(true, |same, (u, v)| same & (u == v))
    })
}

#[test]
fn detector_comparison_checks_all_blocks_and_tail() {
    let a = vec![0.5; 259];
    assert!(same_input(&a, &a));
    assert!(!same_input(&a, &a[..258]));
    for i in [0, 127, 128, 255, 258] {
        let mut b = a.clone();
        b[i] = 0.51;
        assert!(!same_input(&a, &b));
    }
}

// A single packed frame may survive one intervening menu. Its result
// is independent of the most recent detector tensor and line boxes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RereadKey {
    bounds: [u32; 4],
    small: bool,
}

struct MenuResult {
    words: Vec<Word>,
    lines: usize,
    interrupted: bool,
    // Only successful rereads of this exact packed image are retained.
    // A different image, interrupted snapshot, or forced read cannot use them.
    rereads: Vec<(RereadKey, Word)>,
}

#[test]
fn menu_reread_keys_distinguish_geometry_and_model_and_ignore_interruption() {
    let bounds = [1.0_f32, 2.0, 4.0, 5.0].map(f32::to_bits);
    let key = RereadKey { bounds, small: false };
    let word = Word { text: "text".into(), x: 0., y: 0., w: 0.1, h: 0.1, score: 0.9 };
    let mut saved = MenuResult { words: vec![], lines: 0, interrupted: false, rereads: Vec::new() };
    saved.remember_reread(key, &word);
    assert_eq!(saved.reread(key).unwrap().text, "text");
    assert!(saved.reread(RereadKey { small: true, ..key }).is_none());
    assert!(saved.reread(RereadKey { bounds: [0; 4], ..key }).is_none());
    saved.interrupted = true;
    assert!(saved.reread(key).is_none());
    saved.remember_reread(RereadKey { small: true, ..key }, &word);
    assert_eq!(saved.rereads.len(), 1);
    saved.interrupted = false;
    assert_eq!(saved.reread(key).unwrap().score, 0.9);
    for i in 0..32 {
        saved.remember_reread(RereadKey { bounds: [i; 4], small: true }, &word);
    }
    assert_eq!(saved.rereads.len(), 8);
}

impl MenuResult {
    fn reread(&self, key: RereadKey) -> Option<Word> {
        if self.interrupted { return None; }
        self.rereads.iter().find(|(k, _)| *k == key).map(|(_, w)| w.clone())
    }

    fn remember_reread(&mut self, key: RereadKey, word: &Word) {
        // A static page should not repeatedly rerun a successful line read,
        // but do not retain unbounded text or cache unavailable reviewers.
        if !self.interrupted && self.rereads.len() < 8 && word.text.len() <= 4096 {
            self.rereads.push((key, word.clone()));
        }
    }
}

pub(crate) struct RustOcr {
    pub(super) timings: OcrTimings,
    pub(super) cache_stats: OcrCacheStats,
    pool: Option<rayon::ThreadPool>,
    cache: reuse::MenuCache,
    prior: reuse::MenuCache,
    line_reuse: reuse::LineReuse,
    scratch: reuse::Scratch,
    reviewer: Option<Option<Box<Recognition>>>,
    pub(super) review_counts: (u64, u64),
    review_threads: usize,
    use_dml: bool,
    det_threads: usize,
    intra_op_spinning: bool,
    det_path: std::path::PathBuf,
    roi_detector: Option<Option<Session>>,
    detector: Session,
    recognizer: Recognition,
    batch_outputs: Vec<Vec<Word>>,
    line_output: Vec<Word>,
    parallel_recognition: Vec<(Recognition, Vec<f32>)>,
    limit: usize,
    profile: LineProfile,
    det_resize: Resampler,
    menu_detector_input: Vec<f32>,
    menu_idle: u8,
    menu_words: Option<MenuResult>,
    rereads: reuse::Rereads,
    menu_pixels: Vec<u8>,
    menu_layout: Option<(u32, u32)>,
    tensor: Vec<f32>,
    components: Components,
    boxes: Vec<TextBox>,
    lines: Vec<Line>,
}

fn load_dictionary(dict: &Path) -> Result<Arc<[String]>, Box<dyn Error>> {
    let dict: Vec<String> = fs::read_to_string(dict)?
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    if dict.is_empty() {
        return Err("OCR dictionary is empty".into());
    }
    Ok(dict.into())
}

fn lower_current_thread_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

impl RustOcr {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_warmup(
        env: &Environment,
        det: &Path,
        rec: &Path,
        dict: &Path,
        limit: u32,
        threads: usize,
        tiny: bool,
        intra_op_spinning: bool,
        ep: vision_core::infer::Ep,
        device: Option<i32>,
        calibration_warmup: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let session = |threads: usize, ep: vision_core::infer::Ep| -> Result<SessionBuilder, Box<dyn Error>> {
            if ep != vision_core::infer::Ep::Cpu {
                // DirectML schedules the graph sequentially; keep full CPU budget on fallback.
                let intra = if ep == vision_core::infer::Ep::Dml { 1 } else { threads };
                return vision_core::infer::provider_builder(ep, intra, device, false);
            }
            let builder = Session::builder(env)?
                .with_intra_threads(threads.max(1))?
                .with_intra_op_spinning(intra_op_spinning)?
                .with_config_entry("session.set_denormal_as_zero", "1")?;
            if intra_op_spinning {
                Ok(builder
                    .with_config_entry("session.intra_op.spin_duration_us", "150")?
                    .with_config_entry("session.intra_op.spin_backoff_max", "8")?)
            } else {
                Ok(builder)
            }
        };
        let dict = load_dictionary(dict)?;
        // Share the existing thread budget across independent width groups.
        // Keep a single Tiny session on machines with a small CPU budget.
        // Dynamic-width line batches are latency-bound on DirectML. Keep GPU detection,
        // but run recognition in the same bounded CPU pool as the CPU path.
        let rec_ep = if ep == vision_core::infer::Ep::Dml { vision_core::infer::Ep::Cpu } else { ep };
        // Tiny with >=4 threads splits CPU line recognition across workers (2..4).
        // Machines with fewer than 4 threads stay on a single Tiny session.
        let split_tiny = tiny && threads >= 4 && rec_ep == vision_core::infer::Ep::Cpu;
        let count = if rec_ep != vision_core::infer::Ep::Cpu || (tiny && !split_tiny) {
            1
        } else {
            (threads / 2).clamp(1, 4)
        };
        let rec_threads = (threads / count).max(1);
        let weights = (count > 1).then(PrepackedWeights::new);
        let open_rec = |threads| -> Result<Recognition, Box<dyn Error>> {
            let mut builder = session(threads, rec_ep)?;
            if let Some(weights) = &weights {
                builder = builder.with_prepacked_weights(weights)?;
            }
            Ok(Recognition {
                session: builder.commit_from_file(rec)?,
                dict: Arc::clone(&dict),
                resize: Resampler::new(REC_NORM, false),
                decoder: Decoder::default(),
            })
        };
        let detector = session(threads, ep)?.commit_from_file(det)?;
        let recognizer = open_rec(rec_threads)?;
        let mut parallel_recognition = Vec::with_capacity(count - 1);
        for _ in 1..count {
            match open_rec(rec_threads) {
                Ok(worker) => parallel_recognition.push((worker, Vec::new())),
                Err(err) => {
                    let tier = if split_tiny { "Tiny" } else { "Small" };
                    eprintln!("[v2-vision] 无法增加 {tier} OCR 并行会话：{err}");
                    break;
                }
            }
        }
        // The caller handles lane 0. Never create a process-wide Rayon pool.
        let pool = if parallel_recognition.is_empty() {
            None
        } else {
            rayon::ThreadPoolBuilder::new()
                .num_threads(parallel_recognition.len())
                .thread_name(|i| format!("ocr-rec-{i}"))
                .start_handler(|_| lower_current_thread_priority())
                .build().ok()
        };
        if pool.is_none() {
            parallel_recognition.clear();
        }
        let mut ocr = Self {
            timings: OcrTimings::default(),
            cache_stats: OcrCacheStats::default(),
            pool,
            cache: reuse::MenuCache::default(),
            prior: reuse::MenuCache::default(),
            line_reuse: reuse::LineReuse::new(tiny || (
                (1..=4).contains(&rec_threads)
                    && det.file_name().is_some_and(|f| f == "PP-OCRv6_det_small.onnx")
                    && rec.file_name().is_some_and(|f| f == "PP-OCRv6_rec_small.onnx")
            )),
            scratch: reuse::Scratch::default(),
            reviewer: None,
            review_counts: (0, 0),
            review_threads: threads.clamp(1, 2),
            use_dml: ep == vision_core::infer::Ep::Dml,
            det_threads: threads.max(1),
            intra_op_spinning,
            det_path: det.to_path_buf(),
            roi_detector: None,
            detector,
            recognizer,
            batch_outputs: Vec::new(),
            line_output: Vec::new(),
            parallel_recognition,
            limit: limit.max(320) as usize,
            profile: LineProfile::for_tier(tiny),
            det_resize: Resampler::new(DET_NORM, true),
            menu_detector_input: Vec::new(),
            menu_idle: 0,
            menu_words: None,
            rereads: reuse::Rereads::default(),
            menu_pixels: Vec::new(),
            menu_layout: None,
            tensor: Vec::new(),
            components: Components::for_tier(tiny),
            boxes: Vec::new(),
            lines: Vec::new(),
        };
        if ep == vision_core::infer::Ep::Dml {
            ocr.warmup_dml_detector(calibration_warmup);
            // Dynamic recognition stays on CPU even when detection runs on DML.
            // Exercise the real workers without populating the text cache.
            let bucket = ocr.profile.bucket_width;
            ocr.recognizer.warmup(1, bucket * 2, &mut ocr.tensor);
            for (worker, scratch) in &mut ocr.parallel_recognition {
                worker.warmup(2, bucket * 4, scratch);
            }
        }
        Ok(ocr)
    }

    pub(crate) const fn is_dml(&self) -> bool {
        self.use_dml
    }

    fn rebuild_cpu_detector(
        detector: &mut Session,
        use_dml: &mut bool,
        roi_detector: &mut Option<Option<Session>>,
        det_path: &Path,
        det_threads: usize,
        intra_op_spinning: bool,
        reason: &str,
    ) -> Result<(), Box<dyn Error>> {
        let env = vision_core::infer::env()?;
        let builder = Session::builder(env)?
            .with_intra_threads(det_threads)?
            .with_intra_op_spinning(intra_op_spinning)?
            .with_config_entry("session.set_denormal_as_zero", "1")?;
        let mut builder = if intra_op_spinning {
            builder
                .with_config_entry("session.intra_op.spin_duration_us", "150")?
                .with_config_entry("session.intra_op.spin_backoff_max", "8")?
        } else {
            builder
        };
        *detector = builder.commit_from_file(det_path)?;
        *use_dml = false;
        *roi_detector = None;
        eprintln!("[v2-vision] OCR DirectML 设备丢失，检测器已热切换至 CPU：{reason}");
        Ok(())
    }

    fn run_detector_into_boxes(
        detector: &mut Session,
        input: TensorRef<'_, f32>,
        scale_xy: (f32, f32),
        field_mode: bool,
        components: &mut Components,
        boxes: &mut Vec<TextBox>,
    ) -> Result<(), Box<dyn Error>> {
        let result = detector.run(ort::inputs![input])?;
        if result.len() == 0 {
            return Err("Missing OCR detector output".into());
        }
        let (shape, probability) = result[0].try_extract_tensor::<f32>()?;
        let [1, 1, dim_h, dim_w] = shape.as_ref() else {
            return Err("Invalid OCR detector shape".into());
        };
        let (ph, pw) = (usize::try_from(*dim_h)?, usize::try_from(*dim_w)?);
        let plane = ph
            .checked_mul(pw)
            .filter(|&len| len > 0)
            .ok_or("Empty OCR detector map")?;
        let values = probability.get(..plane).ok_or("Incomplete OCR detector map")?;
        components.detect(
            values,
            pw,
            ph,
            (scale_xy.0 / pw as f32, scale_xy.1 / ph as f32),
            field_mode,
            boxes,
        );
        Ok(())
    }

    /// Compute deduplicated DirectML warmup heights for standard 16:9 and
    /// windowed-720p-with-titlebar (1280x759) aspect ratios.
    /// When `calibration_only` is true, warm up only the 16:9 shape used by
    /// the bundled startup calibration scenes so multi-GPU probing stays fast.
    fn dml_warmup_heights_for(iw: usize, calibration_only: bool) -> Vec<usize> {
        let h_16_9 = ((iw * 9) / 16).next_multiple_of(32).clamp(192, 960);
        if calibration_only {
            return vec![h_16_9];
        }
        let h_win = ((iw * 759) / 1280).next_multiple_of(32).clamp(192, 960);
        if h_win != h_16_9 {
            vec![h_16_9, h_win]
        } else {
            vec![h_16_9]
        }
    }

    /// Run silent forward passes on DirectML for common full-screen 16:9 and
    /// windowed-720p (1280x759) shapes so shader compilation happens at session
    /// creation instead of stalling live frames.
    fn warmup_dml_detector(&mut self, calibration_only: bool) {
        let iw = self.limit.next_multiple_of(32).clamp(320, 1536);
        for ih in Self::dml_warmup_heights_for(iw, calibration_only) {
            let len = 3 * iw * ih;
            let tensor = tensor_view(&mut self.tensor, len);
            tensor.fill(0.0);
            if let Ok(input) = TensorRef::from_array_view(([1, 3, ih, iw], &*tensor)) {
                if let Err(err) = self.detector.run(ort::inputs![input]) {
                    eprintln!("[v2-vision] DirectML OCR 检测器预热失败 ({iw}x{ih}，不影响启动)：{err}");
                    break;
                }
            }
        }
    }

    pub(crate) fn recognize(&mut self, frame: &Bgra<'_>, mode: ReadMode) -> Result<Vec<Word>, Box<dyn Error>> {
        let image = Region::full(frame);
        validate_frame(frame, image)?;
        let incremental = mode == ReadMode::Menu;
        if incremental {
            self.menu_idle = 0;
        } else if mode == ReadMode::Full && self.menu_idle < 16 {
            self.menu_idle += 1;
            if self.menu_idle == 16 {
                // A sustained switch away from menus releases image storage.
                // Do not count field/card rereads or drop the active ORT tensor.
                self.menu_layout = None;
                self.menu_words = None;
                self.menu_pixels = Vec::new();
                self.menu_detector_input = Vec::new();
                self.cache = reuse::MenuCache::default();
                self.prior = reuse::MenuCache::default();
                self.scratch = reuse::Scratch::default();
                self.cache_stats.invalidations_idle = self.cache_stats.invalidations_idle.saturating_add(1);
            }
        }
        let start = Instant::now();
        let mut times = OcrTimings::default();
        // A single card is only a hint. A miss falls back to the ordinary
        // band read. Never resize the full page or the menu cache differently.
        let limit = if mode == ReadMode::Card { self.limit.min(704) } else { self.limit };
        let scale = (limit as f32 / image.w.max(image.h) as f32).min(1.0);
        let w = ((image.w as f32 * scale).round() as usize).clamp(32, limit);
        let h = ((image.h as f32 * scale).round() as usize).clamp(32, limit);
        let (iw, ih) = (w.next_multiple_of(32), h.next_multiple_of(32));

        // Only the detector is a pure function of these resized pixels.
        // Recheck the original pixels for every line, including on a hit.
        let layout = (frame.w, frame.h);
        let previous = self.menu_layout.take();
        // A byte-for-byte match also proves equality of the detector input.
        // Keep the ordinary tensor comparison for changed or padded captures.
        // Only cache packed menus up to 1080p, never a borrowed capture buffer.
        let pixels = incremental.then_some(frame).filter(|f| {
            f.stride as usize == image.w * 4 && image.w * image.h <= 1920 * 1080
        }).map(|f| &f.data[..image.w * image.h * 4]);
        if pixels.is_none() || previous != Some(layout) {
            self.rereads = reuse::Rereads::default();
        }
        let identical = previous == Some(layout)
            && pixels.is_some_and(|p| p == self.menu_pixels);
        // A full pixel match includes all text crops and their padding. Never
        // reuse a partial or failed result, or a result from a different mode.
        if identical {
            if let Some(saved) = &mut self.menu_words {
                saved.interrupted = false;
                times.preprocess = start.elapsed();
                times.lines = saved.lines;
                times.cached = times.lines;
                self.menu_layout = previous;
                self.timings = times;
                self.cache_stats.hits = self.cache_stats.hits.saturating_add(1);
                return Ok(saved.words.clone());
            }
        } else if incremental {
            if previous.is_some() && previous != Some(layout) {
                self.cache_stats.invalidations_layout = self.cache_stats.invalidations_layout.saturating_add(1);
            } else if previous == Some(layout) {
                self.cache_stats.invalidations_pixel = self.cache_stats.invalidations_pixel.saturating_add(1);
            }
            self.cache_stats.misses = self.cache_stats.misses.saturating_add(1);
        } else if previous.is_some() {
            self.cache_stats.invalidations_mode = self.cache_stats.invalidations_mode.saturating_add(1);
        }
        // Keep the old snapshot only for a single changed, packed menu.
        // Forced reads, padded frames and layout changes break the chain.
        let saved = self.menu_words.take().filter(|s| !s.interrupted
            && pixels.is_some() && previous == Some(layout));
        let len = 3 * iw * ih;
        // On an exact hit the detector never consumes a tensor. Leave the
        // recognition buffer at its current size until a real miss.
        let tensor = tensor_view(&mut self.tensor, if identical { 0 } else { len });
        // Parallel resize reduced preprocessing time on both tiers, but
        // increased end-to-end latency with the heavier Small detector.
        let resize_pool = self.pool.as_ref().filter(|_| self.profile.parallel_resize);
        if !identical {
            self.det_resize.write_with_pool(frame, image, (w, h), iw, tensor, resize_pool);
        }
        let retain = incremental && len <= 3 * 1024 * 1024;
        let unchanged = retain && previous == Some(layout)
            && (identical || self.menu_detector_input.get(..len).is_some_and(|old| same_input(old, tensor)));
        // A change lost in downsampling (or an alpha-only update) gives us no
        // new detector pass. Invalidate rereads rather than combining old boxes
        // and old line decisions on a changed native frame.
        if unchanged && !identical {
            self.rereads = reuse::Rereads::default();
        }
        times.preprocess = start.elapsed();
        if !unchanged {
            let input = TensorRef::from_array_view(([1, 3, ih, iw], &*tensor))?;
            // Dynamic cropped ROIs (Field/Card) trigger ~850ms DirectML JIT shader
            // compilation on every new (ih, iw) shape. Lazily route them through a
            // lightweight CPU detector session when the primary detector uses DirectML.
            let use_cpu_roi = self.use_dml && matches!(mode, ReadMode::Field | ReadMode::Card);
            let scale_xy = (
                image.w as f32 / w as f32 * iw as f32,
                image.h as f32 / h as f32 * ih as f32,
            );
            let mut dml_lost_msg = None;
            let result = if use_cpu_roi {
                let det_path = &self.det_path;
                let roi_threads = self.review_threads;
                let detector = self
                    .roi_detector
                    .get_or_insert_with(|| {
                        let load = || -> Result<Session, Box<dyn Error>> {
                            Ok(Session::builder(vision_core::infer::env()?)?
                                .with_intra_threads(roi_threads)?
                                .with_intra_op_spinning(false)?
                                .with_config_entry("session.set_denormal_as_zero", "1")?
                                .commit_from_file(det_path)?)
                        };
                        load()
                            .map_err(|err| eprintln!("[v2-vision] CPU ROI 检测器加载失败，回退主检测器：{err}"))
                            .ok()
                    });
                let fallback_to_primary = detector.is_none();
                let detector = detector.as_mut().unwrap_or(&mut self.detector);
                match Self::run_detector_into_boxes(
                    detector, input, scale_xy, mode == ReadMode::Field, &mut self.components, &mut self.boxes,
                ) {
                    Ok(()) => Ok(()),
                    Err(err)
                        if fallback_to_primary
                            && self.use_dml
                            && vision_core::infer::is_dml_device_lost_error(&err.to_string()) =>
                    {
                        dml_lost_msg = Some(err.to_string());
                        Err(err)
                    }
                    Err(err) => return Err(err),
                }
            } else {
                match Self::run_detector_into_boxes(
                    &mut self.detector, input, scale_xy, mode == ReadMode::Field, &mut self.components, &mut self.boxes,
                ) {
                    Ok(()) => Ok(()),
                    Err(err)
                        if self.use_dml
                            && vision_core::infer::is_dml_device_lost_error(&err.to_string()) =>
                    {
                        dml_lost_msg = Some(err.to_string());
                        Err(err)
                    }
                    Err(err) => return Err(err),
                }
            };
            if result.is_err() {
                let msg = dml_lost_msg.unwrap_or_default();
                Self::rebuild_cpu_detector(
                    &mut self.detector,
                    &mut self.use_dml,
                    &mut self.roi_detector,
                    &self.det_path,
                    self.det_threads,
                    self.intra_op_spinning,
                    &msg,
                )?;
                let retry_input = TensorRef::from_array_view(([1, 3, ih, iw], &*tensor))?;
                Self::run_detector_into_boxes(
                    &mut self.detector, retry_input, scale_xy, mode == ReadMode::Field, &mut self.components, &mut self.boxes,
                )?;
            }
            times.detect = start.elapsed().saturating_sub(times.preprocess);

            self.lines.clear();
            self.lines.extend(self.boxes.iter().filter_map(|&bounds| {
                if mode == ReadMode::Field {
                    Line::new(bounds, image, REREAD_MAX_W as usize, 16)
                } else {
                    Line::new(bounds, image, self.profile.max_width, self.profile.bucket_width)
                }
            }));
            self.lines.sort_by_key(|l| l.padded_width);
            if retain {
                std::mem::swap(&mut self.menu_detector_input, &mut self.tensor);
            }
        }
        let keep_previous = retain && !unchanged && saved.is_some();
        if retain && !identical && !keep_previous {
            self.menu_pixels.clear();
            // Seed a packed snapshot on menu entry, then refresh it only
            // after detector hits. Dynamic switches should not copy a full
            // BGRA image every frame. An empty buffer cannot match a frame.
            if let Some(bytes) = pixels {
                if self.menu_pixels.capacity() > bytes.len().saturating_mul(3) {
                    self.menu_pixels = Vec::new();
                }
                if previous != Some(layout) || unchanged {
                    self.menu_pixels.reserve_exact(bytes.len());
                    self.menu_pixels.extend_from_slice(bytes);
                }
            } else {
                self.menu_pixels = Vec::new();
            }
        }

        times.lines = self.lines.len();
        times.boxes = start.elapsed().saturating_sub(times.preprocess + times.detect);
        let recognition_start = Instant::now();
        // Only compact verified menu overlaps. Forced reads, static menus
        // and unrelated page transitions retain the original batch shapes.
        let checked = incremental && !identical && self.line_reuse.enabled();
        let plan = checked && self.cache.partial(frame, &self.lines, &mut self.scratch);
        if plan {
            self.prior.fill_misses(frame, &mut self.scratch);
        }
        let mut infer = |active: &[Line], allow_batch_hits: bool| -> Result<(Vec<Word>, usize), Box<dyn Error>> {
            let mut cached_count = 0;
            let batches = active.chunk_by(|a,b| a.padded_width == b.padded_width)
                .flat_map(|bucket| bucket.chunks(self.profile.batch_size));
            // Serial reads can decode straight into the final vector. This also
            // covers short ROI reads on machines with a recognition pool.
            if self.pool.is_none() || batches.clone().nth(1).is_none() {
                let mut words = Vec::with_capacity(active.len());
                for batch in batches {
                    if let Some(hit) = allow_batch_hits.then(|| self.cache.batch(frame, batch)).flatten() {
                        cached_count += batch.len();
                        words.extend(hit);
                    } else {
                        self.recognizer.run(frame, image, batch, &mut self.tensor, &mut words)?;
                    }
                }
                if words.len() != active.len() { return Err("Missing OCR line".into()); }
                return Ok((words, cached_count));
            }
            // Count batches without allocating a second job list. Reuse only
            // vector capacity, never text or partial results from a failed run.
            let count = batches.clone().count();
            let output = &mut self.batch_outputs;
            if output.len() < count {
                output.resize_with(count, Vec::new);
            }
            let mut pending = Vec::with_capacity(count);
            for (batch, slot) in batches.zip(output.iter_mut()) {
                slot.clear();
                if let Some(hit) = allow_batch_hits.then(|| self.cache.batch(frame, batch)).flatten() {
                    cached_count += batch.len();
                    slot.extend(hit);
                } else {
                    slot.reserve(batch.len());
                    pending.push((batch, slot));
                }
            }
            if let Some(pool) = self.pool.as_ref().filter(|_| pending.len() > 1) {
                recognize_parallel(pool, frame, image, &mut self.recognizer, &mut self.tensor,
                    &mut self.parallel_recognition, pending, self.profile.direct_batches)?;
            } else {
                for (batch, slot) in pending {
                    self.recognizer.run(frame, image, batch, &mut self.tensor, slot)?;
                }
            }
            let mut words = Vec::with_capacity(active.len());
            for batch in &mut output[..count] {
                words.append(batch);
            }
            output.truncate(128);
            if words.len() != active.len() { return Err("Missing OCR line".into()); }
            Ok((words, cached_count))
        };
        let (mut words, cached) = if plan {
            let misses = &self.scratch.misses;
            let result = infer(misses, false).and_then(|(fresh, _)| {
                self.cache.merge(&self.prior, &self.scratch, fresh).ok_or_else(|| "Incomplete OCR merge".into())
            });
            match result {
                Ok(merged) if !self.line_reuse.audit_due() => (merged, self.lines.len() - misses.len()),
                Ok(merged) => {
                    // Different ORT batch shapes can change scores on some CPUs.
                    // Return the control read and lock out compaction on disagreement.
                    let full = infer(&self.lines, false)?;
                    self.line_reuse.verify(&merged, &full.0);
                    full
                }
                Err(err) => {
                    self.line_reuse.disable();
                    eprintln!("[v2-vision] OCR 增量识别失败，恢复原批次：{err}");
                    infer(&self.lines, false)?
                }
            }
        } else if let Some(words) = checked.then(|| {
            self.cache.complete(&self.lines, &self.scratch, self.profile.batch_size)
        }).flatten() {
            (words, self.lines.len())
        } else {
            infer(&self.lines, incremental)?
        };
        times.cached = cached;
        if incremental && (times.cached != self.lines.len() || self.lines.is_empty()) {
            if plan && self.line_reuse.enabled() {
                std::mem::swap(&mut self.cache, &mut self.prior);
            } else {
                self.prior = reuse::MenuCache::default();
            }
            self.cache.store(frame, &self.lines, &words, self.profile.batch_size);
        }
        words.retain(|w| !w.text.trim().is_empty());
        reading_order(&mut words);
        // Publish only after inference succeeds. If the intervening read fails,
        // its detector boxes must never pair with the old packed pixels.
        self.menu_layout = retain.then_some(layout);
        if keep_previous {
            self.menu_words = saved.map(|mut result| {
                result.interrupted = true;
                result
            });
        } else if retain && !self.menu_pixels.is_empty() && !words.is_empty() && words.len() <= 128
            && !plan {
            self.menu_words = Some(MenuResult { words: words.clone(), lines: self.lines.len(), interrupted: false, rereads: Vec::new() });
        }
        times.recognize = recognition_start.elapsed();
        self.timings = times;
        Ok(words)
    }
    /// Load just one Small line recognizer lazily. Missing/bad models are
    /// remembered for this session so a failed load cannot block every tick.
    pub(super) fn review_line(&mut self, dir: &Path, frame: &Bgra<'_>) -> Option<Word> {
        let image = Region::full(frame);
        self.review_region(dir, frame, [0., 0., image.w as f32, image.h as f32])
    }

    pub(super) fn review_region(
        &mut self, dir: &Path, frame: &Bgra<'_>, bounds: [f32; 4],
    ) -> Option<Word> {
        let image = Region::full(frame);
        validate_frame(frame, image).ok()?;
        let [x0, y0, x1, y1] = bounds;
        let line = Line::new(TextBox { x0, y0, x1, y1 }, image, REREAD_MAX_W as usize, 16)?;
        self.review_counts.0 = self.review_counts.0.saturating_add(1);
        let review_threads = self.review_threads;
        let review = self.reviewer.get_or_insert_with(|| {
            let load = || -> Result<Box<Recognition>, Box<dyn Error>> {
                let dict = load_dictionary(&dir.join("v6/ppocrv6_small_dict.txt"))?;
                let session = Session::builder(vision_core::infer::env()?)?
                    .with_intra_threads(review_threads)?
                    .with_intra_op_spinning(false)?
                    .with_config_entry("session.set_denormal_as_zero", "1")?
                    .commit_from_file(dir.join("v6/PP-OCRv6_rec_small.onnx"))?;
                Ok(Box::new(Recognition {
                    session, dict, resize: Resampler::new(REC_NORM, false), decoder: Decoder::default(),
                }))
            };
            load().map_err(|err| eprintln!("[OCR] Small 单行复核不可用：{err}")).ok()
        }).as_mut()?;
        let words = &mut self.line_output;
        words.clear();
        review.run(frame, image, &[line], &mut self.tensor, words).ok()?;
        let word = words.pop().filter(|w| !w.text.trim().is_empty())?;
        self.review_counts.1 = self.review_counts.1.saturating_add(1);
        Some(word)
    }

    // Only called after a successful base read of this exact frame. The
    // original packed snapshot remains the fast path for unchanged menus.
    fn cached_reread(
        &mut self, frame: &Bgra<'_>, bounds: [f32; 4], small: bool, incremental: bool,
        read: impl FnOnce(&mut Self) -> Result<Option<Word>, Box<dyn Error>>,
    ) -> Result<Option<Word>, Box<dyn Error>> {
        if !incremental || self.menu_layout != Some((frame.w, frame.h))
            || frame.stride != frame.w * 4 || u64::from(frame.w) * u64::from(frame.h) > 1920 * 1080
        {
            return read(self);
        }
        let key = RereadKey { bounds: bounds.map(f32::to_bits), small };
        if let Some(word) = self.menu_words.as_ref().and_then(|s| s.reread(key)) {
            self.cache_stats.reread_hits = self.cache_stats.reread_hits.saturating_add(1);
            return Ok(Some(word));
        }
        let [x0, y0, x1, y1] = bounds;
        let Some(line) = Line::new(TextBox { x0, y0, x1, y1 }, Region::full(frame), REREAD_MAX_W as usize, 16) else {
            return read(self);
        };
        let word = if let Some(hit) = self.rereads.get(frame, key, &line) {
            self.cache_stats.reread_hits = self.cache_stats.reread_hits.saturating_add(1);
            hit
        } else {
            let Some(word) = read(self)? else { return Ok(None); };
            self.rereads.remember(frame, key, &line, &word);
            word
        };
        if let Some(saved) = &mut self.menu_words {
            saved.remember_reread(key, &word);
        }
        Ok(Some(word))
    }

    pub(super) fn postprocess_line(
        &mut self, frame: &Bgra<'_>, bounds: [f32; 4], incremental: bool,
    ) -> Result<Option<Word>, Box<dyn Error>> {
        self.cached_reread(frame, bounds, false, incremental, |s| s.recognize_line(frame, bounds))
    }

    pub(super) fn postprocess_review(
        &mut self, dir: &Path, frame: &Bgra<'_>, bounds: [f32; 4], incremental: bool,
    ) -> Option<Word> {
        self.cached_reread(frame, bounds, true, incremental, |s| {
            Ok(s.review_region(dir, frame, bounds))
        }).ok().flatten()
    }

    pub(crate) fn recognize_number(&mut self, frame: &Bgra<'_>) -> Result<Option<Word>, Box<dyn Error>> {
        let image = Region::full(frame);
        validate_frame(frame, image)?;
        let bounds = TextBox { x0: 0., y0: 0., x1: image.w as f32, y1: image.h as f32 };
        let Some(line) = Line::new(bounds, image, 320, 16) else { return Ok(None) };
        let words = &mut self.line_output;
        words.clear();
        self.recognizer.run_inner(frame, image, &[line], &mut self.tensor, words, true)?;
        Ok(words.pop())
    }

    pub(crate) fn recognize_line(
        &mut self,
        frame: &Bgra<'_>,
        bounds: [f32; 4],
    ) -> Result<Option<Word>, Box<dyn Error>> {
        let image = Region::full(frame);
        validate_frame(frame, image)?;
        let [x0, y0, x1, y1] = bounds;
        let Some(line) = Line::new(TextBox { x0, y0, x1, y1 }, image, REREAD_MAX_W as usize, 16) else {
            return Ok(None);
        };
        let words = &mut self.line_output;
        words.clear();
        self.recognizer.run(frame, image, &[line], &mut self.tensor, words)?;
        Ok(words.pop().filter(|w| !w.text.trim().is_empty()))
    }
}

impl Line {
    fn new(bounds: TextBox, image: Region, max_width: usize, bucket_width: usize) -> Option<Self> {
        let crop = bounds.crop(image.w, image.h);
        let width = ((crop.w as f32 * (LINE_HEIGHT as f32 / crop.h as f32)).round() as usize)
            .min(max_width);
        (width >= 4).then(|| Self {
            bounds,
            crop,
            width,
            padded_width: width.next_multiple_of(bucket_width),
        })
    }
}

#[test]
fn tensor_reuse_exposes_only_the_required_shape() {
    let mut data = vec![1.0; 4096];
    let ptr = data.as_ptr();
    tensor_view(&mut data, 24).fill(2.0);
    assert_eq!(tensor_view(&mut data, 120).len(), 120);
    assert_eq!(data[24], 1.0);
    assert_eq!(data.as_ptr(), ptr);
}

fn validate_frame(frame: &Bgra<'_>, image: Region) -> Result<(), Box<dyn Error>> {
    debug_assert_eq!((image.x, image.y, image.w, image.h),
        (0, 0, frame.w as usize, frame.h as usize));
    if !crate::frame_layout::valid_bgra(frame) {
        return Err("Invalid BGRA frame for OCR".into());
    }
    Ok(())
}

fn reading_order(words: &mut [Word]) {
    let center = |w: &Word| w.y + w.h * 0.5;
    words.sort_by(|a, b| center(a).total_cmp(&center(b)));
    let mut start = 0;
    while start < words.len() {
        let anchor = center(&words[start]);
        let mut height = words[start].h;
        let mut end = start + 1;
        while end < words.len() {
            let next = &words[end];
            if center(next) - anchor > 0.6 * height.max(next.h) {
                break;
            }
            height = height.max(next.h);
            end += 1;
        }
        words[start..end].sort_by(|a, b| a.x.total_cmp(&b.x));
        start = end;
    }
}
