use super::*;

impl BotEngine {
    pub fn set_inference_pressure(&mut self, constrained: bool) {
        self.set_pressure_level(u8::from(constrained));
    }

    pub fn set_pressure_level(&mut self, level: u8) {
        self.inference_pressure = level.min(3);
    }

    // ---- 运行外壳：捕获 + 推理 + 决策 + 执行 ----

    /// 按配置的捕获后端打开捕获器。Linux 上返回
    /// [`EngineError::CaptureUnavailable`]（DXGI/WGC 是 Windows API）。
    ///
    /// 后端映射（W3-B(a)：f2829e2 的降级逻辑已收窄，不再“WGC + hwnd=0 以外
    /// 一律 DXGI”）：
    /// - `Wgc` + 真实窗口句柄 → `"wgc"`（窗口级捕获，宿主现已传真实 hwnd）；
    /// - `Wgc` + `hwnd = 0`（游戏未启动、无窗口可定位）→ `"auto"`，
    ///   auto 链在无句柄时即 DXGI 整屏兜底；
    /// - `Dxgi` → `"dxgi"`；未知数值 → `"auto"`（探测链兜底，不硬编码某后端）。
    ///
    /// # Errors
    /// - 捕获后端不受支持（Linux 上恒错）时返回 `CaptureUnavailable`。
    pub fn open_capturer(&self, hwnd: isize) -> Result<Box<dyn Capturer>, EngineError> {
        let backend = self.capture_backend_name(hwnd);
        open_capturer(backend, hwnd).map_err(|e| {
            EngineError::CaptureUnavailable(format!(
                "捕获后端 {backend} 打开失败（{e}）；DXGI/WGC 仅支持 Windows"
            ))
        })
    }

    /// 同 [`BotEngine::open_capturer`]，但 auto 链的偏好文件
    ///（`capture-backend.json`）读写落在这个 `data_dir` 下（宿主侧传
    /// `BotHost::data_dir()`；G09-③）。不用它时偏好文件走 exe 旁默认
    /// `data\\`，与宿主解析出的数据目录（可能已兜底到 `%APPDATA%`）不一致，
    /// GDI 偏好判定会在两处目录各写一份、互相看不见。
    ///
    /// # Errors
    /// - 同 [`BotEngine::open_capturer`]。
    pub fn open_capturer_with_data_dir(
        &self,
        hwnd: isize,
        data_dir: &std::path::Path,
    ) -> Result<Box<dyn Capturer>, EngineError> {
        let backend = self.capture_backend_name(hwnd);
        open_capturer_with_data_dir(backend, hwnd, data_dir.to_path_buf()).map_err(|e| {
            EngineError::CaptureUnavailable(format!(
                "捕获后端 {backend} 打开失败（{e}）；DXGI/WGC 仅支持 Windows"
            ))
        })
    }

    /// 配置 + 窗口句柄 → `v2-vision` 的后端名（见 [`BotEngine::open_capturer`]）。
    pub(super) fn capture_backend_name(&self, hwnd: isize) -> &'static str {
        use v2_core::config::CaptureMode;
        if self.cfg.background_parking.enabled && hwnd != 0 {
            return "wgc";
        }
        match self.cfg.capture_mode {
            CaptureMode::Wgc if hwnd != 0 => "wgc",
            CaptureMode::Wgc => "auto",
            CaptureMode::Dxgi => "dxgi",
            CaptureMode::Unknown(_) => "auto",
        }
    }

    /// 从模型目录装配视觉管线（YOLO + PP-OCR），用默认视觉选项
    ///（det_limit 0→960、行重读关闭，与 C# 默认一致）。
    ///
    /// # Errors
    /// - 模型目录缺文件或 ONNX 会话建不出时返回 `VisionMissing`。
    pub fn load_vision(models_dir: &Path, ep_name: &str) -> Result<Vision, EngineError> {
        Self::load_vision_with_options(models_dir, ep_name, VisionOptions::default())
    }

    /// 从模型目录装配视觉管线（YOLO + PP-OCR），视觉选项由调用方
    /// 从 `AppConfig.ocr_perf` 传入（C12 接线：det_limit / line_reread）。
    ///
    /// # Errors
    /// - 模型目录缺文件或 ONNX 会话建不出时返回 `VisionMissing`。
    pub fn load_vision_with_options(
        models_dir: &Path,
        ep_name: &str,
        options: VisionOptions,
    ) -> Result<Vision, EngineError> {
        let ep: Ep = resolve_ep(ep_name);
        Vision::from_models_dir(models_dir, ep, options).map_err(|e| {
            EngineError::VisionMissing(format!("模型目录 {} 装配失败：{e}", models_dir.display()))
        })
    }


    /// 对一帧做感知：OCR（按 `ocr_interval_ms` 节流，间隔内复用上次词块）
    /// 、YOLO（像素变化时独立检测，同帧复用）+ 像素探针，拼成 [`Observation`]。
    ///
    /// YOLO 模型缺失时只跑 OCR（检测为空），与 C#「YOLO 缺失不阻塞启动」一致。
    /// G02：OCR 词块先走词典纠错（`Word.score` 在 [0,1] 区间内才按 0.85
    /// 阈值纠错——v2-vision 的 score 是原始 logit 均值，不在区间内时
    /// 不纠，只归一化匹配用文本；纠错只改匹配用文本，不改原始词显示/日志——
    /// 这里纠错直接写回 `words` 文本，因为 `Observation` 的词文本本身就是
    /// 匹配用文本，日志层另有原始帧可查）；
    /// G01：需要判定的帧从 BGRA 算完整像素探针、磁贴焦点和弹窗按钮。
    /// 比赛平稳且没有动作到期时只做点阵探测；跳过感知的帧禁止输入。
    ///
    /// # Errors
    /// - OCR 引擎缺失且无可复用的上次结果时返回 `Inference`；
    /// - OCR 连续失败超过复用上限（`OCR_STALE_MAX_REUSE` 次）时返回 `Inference`；
    /// - YOLO 已加载但本轮推理失败时返回 `Inference`。
    pub fn observe(
        &mut self,
        frame: &Frame,
        vision: &mut Vision,
    ) -> Result<Observation, EngineError> {
        self.observe_with_request(frame, vision, false).map(|result| result.observation)
    }

    pub(super) fn observe_with_request(
        &mut self,
        frame: &Frame,
        vision: &mut Vision,
        force_ocr: bool,
    ) -> Result<ObservedFrame, EngineError> {
        self.observe_with_quality(frame, vision, force_ocr, None)
    }

    pub(super) fn observe_with_quality(
        &mut self,
        frame: &Frame,
        vision: &mut Vision,
        force_ocr: bool,
        captured_black: Option<bool>,
    ) -> Result<ObservedFrame, EngineError> {
        // Take the previous candidate before any early return or inference
        // failure. Only consecutive usable captures can corroborate a field.
        self.menu_repairs.clear();
        let prior_field = std::mem::take(&mut self.field_review);
        let review = self.active.filter(|&i| self.scenarios[i].needs_frame_review());
        let other_force_ocr = force_ocr || prior_field.pending() || review.is_some()
            || self.page_transition.focus_review.as_ref().is_some_and(|r| r.needs_refresh());
        let menu_settle_only = !other_force_ocr && self.page_transition.menu_settle.is_some();
        let force_ocr = other_force_ocr || self.page_transition.menu_settle.is_some();
        let base_interval = self.cfg.timing.ocr_interval_ms.max(0) as u128;
        self.steady_observation_skipped = false;
        self.costs = Default::default();
        let mostly_black = captured_black.unwrap_or_else(|| frame.mostly_black());
        if mostly_black && (!force_ocr || menu_settle_only) && !self.collection_guard && !self.session.step_once {
            return Ok(self.black_transition(frame, vision));
        }
        let was_steady = self.steady_in_match_streak >= STEADY_IN_MATCH_MIN_STREAK;
        // Only apply the faster popup path around active/recent match pages,
        // never to the game startup/login flow.
        let match_popup_context = was_steady
            || self.match_brain.in_settlement_chain()
            || (self.match_brain.in_match_recently()
                && matches!(
                    self.last_page,
                    PageKind::InMatch | PageKind::MatchPause | PageKind::HasConfirm | PageKind::FullTime
                ))
            || (self.last_page == PageKind::Unknown
                && self.match_active()
                && self.match_brain.in_match_recently());
        let quick = match_popup_context.then(|| probe_match_wake(frame));
        // Re-arm on a positively ordinary pitch or after leaving match context.
        // Do not re-arm across a black frame or a flickering ambiguous overlay.
        if !match_popup_context || quick.is_some_and(|q| q.ordinary_pitch) {
            self.last_match_wake_cue = None;
        }
        let policy = visual_policy::FramePolicy::new(
            quick, self.last_page, was_steady,
            force_ocr || self.session.step_once || self.collection_guard || self.pending_ui_refresh
                || self.ocr_stale_failures > 0,
        );
        let steady_match = policy.steady;
        let wakeup_now = was_steady && !steady_match;
        if wakeup_now || policy.transition {
            self.steady_in_match_streak = 0;
            self.pitch_pressure = 0;
        }
        let pressure = self.pitch_pressure.max(match self.inference_pressure { 0 => 0, 1 => 2, _ => 3 });
        let interval = policy.interval(base_interval, pressure);
        let periodic = self.last_ocr_at.is_none_or(|t| t.elapsed().as_millis() >= interval);
        // IdleTap can actually press A. Refresh before a due tap instead of
        // allowing an old screenshot to authorize input, even on a green pitch.
        let input_due = steady_match && !self.session.paused && self.idle_tap_due();
        if steady_match && !periodic && !input_due {
            self.steady_observation_skipped = true;
            if self.cfg.yolo.enabled && vision.yolo.is_some() {
                if let Some(perf) = &self.session_performance { perf.yolo_skip(false); }
            }
            return Ok(ObservedFrame {
                observation: Observation {
                    evidence_stale: true,
                    width: frame.w,
                    height: frame.h,
                    ..Observation::default()
                },
                fresh_ocr: false,
                fresh_yolo: false,
            });
        }

        let exact = self.static_ocr_pixels.as_mut().and_then(|s| s.exact_key(frame));
        let frame_key = exact.unwrap_or_else(|| Self::evidence_frame_key(frame));
        let menu_woke = exact.is_none() && self.static_ocr_pixels.as_ref().is_some_and(|s| s.settled());
        let detect_enabled = self.cfg.yolo.enabled && vision.yolo.is_some();
        let ocr_changed = self.last_ocr_frame != Some(frame_key);
        let popup_or_transition = policy.transition;
        let now = Instant::now();
        let cue = quick.and_then(|q| q.cue);
        let edge_wake = self.match_wake_edge_due(cue, ocr_changed, now);
        let popup_early = ocr_changed
            && (popup_or_transition || self.last_page == PageKind::HasConfirm || self.dialog_review.needs_read() || self.popup.foreground_notice_pending())
            && !mostly_black
            && self
                .last_ocr_attempt_at
                .is_none_or(|t| t.elapsed().as_millis() >= POPUP_REREAD_MIN_MS);
        let cooldown_elapsed = Self::early_ui_refresh_due(
            true,
            ocr_changed,
            // Only accelerate a requested read on a changed, verified menu.
            // Forced reads, retries, collection and popup handling stay independent.
            if !self.collection_guard && !mostly_black && self.ocr_stale_failures == 0 {
                self.static_ocr_pixels.as_ref().map_or(interval, |s| interval.min(s.navigation_ms(self.pending_ui_refresh)))
            } else { interval },
            self.last_ocr_attempt_at,
        );
        // While the background animates, two identical polls may never
        // occur. Wake on a control, text, or focus change at the existing
        // menu cooldown. Reuse only the focus computed on THIS capture.
        let mut current_focus = None;
        let passive_menu = cooldown_elapsed && !self.pending_ui_refresh && !mostly_black
            && !self.collection_guard && !popup_or_transition && !force_ocr
            && !self.session.step_once && self.ocr_stale_failures == 0;
        let ui_changed = passive_menu && (!periodic || menu_woke)
            && self.static_ocr_pixels.as_ref().is_some_and(|snapshot| {
                let detects = if self.last_detect_frame == self.last_ocr_frame {
                    self.last_detects.as_slice()
                } else { &[] };
                if snapshot.ui_changed(frame, &self.last_words, detects) { return true; }
                if self.last_page != PageKind::MatchHub { return false; }
                let (slot, _, retry) = inspect_hub_focus(frame);
                current_focus = Some((slot, retry));
                snapshot.hub_focus != current_focus
            });
        let early = cooldown_elapsed && (self.pending_ui_refresh
            || (menu_woke && !mostly_black && !self.collection_guard) || ui_changed);
        // A failed early/popup read must not wait for the normal OCR period.
        // Use the existing popup reread floor; do not busy-loop on short polls.
        let retry_due = self.ocr_stale_failures > 0
            && self.last_ocr_attempt_at.is_none_or(|t| t.elapsed().as_millis() >= POPUP_REREAD_MIN_MS);
        // When only `menu_settle` requested a refresh and the frame is byte-identical
        // to the last already-OCR'd frame, skip the redundant full-screen OCR.
        let effective_force_ocr = other_force_ocr
            || (self.page_transition.menu_settle.is_some() && ocr_changed);
        let urgent = retry_due || effective_force_ocr
            || self.session.step_once
            || wakeup_now
            || (edge_wake && !mostly_black)
            || popup_early
            || (input_due && ocr_changed);
        let ocr_due = urgent || early;
        // Never skip a requested refresh, a match transition or a retry.
        // Leave the real OCR clock untouched on reuse: when even one pixel
        // moves on this overdue frame, the normal periodic read is due at once.
        let reuse_static = periodic
            && !ocr_due
            && !self.pending_ui_refresh
            && !self.collection_guard
            && !self.match_brain.in_settlement_chain()
            && !popup_or_transition
            && cue.is_none()
            && !mostly_black
            && !input_due
            && self.ocr_stale_failures == 0
            && vision.has_ocr()
            && !ocr_changed
            && exact.is_some();
        let retry_menu = reuse_static && self.progress.refresh_due(Instant::now());
        // A peripheral repaint still gets a current detector pass and exact
        // line checks. User requests and forced reads bypass all OCR reuse.
        let low_cost_wake = early && menu_woke && !urgent && !self.pending_ui_refresh
            && ((passive_menu && !ui_changed) || self.inference_pressure >= 2
                || self.static_ocr_pixels.as_ref().is_some_and(|s| s.under_pressure()));
        let ocr_due_for_input = (ocr_due && !low_cost_wake) || retry_menu || input_due || self.pending_ui_refresh;
        let reuse_static = reuse_static && !retry_menu;
        let ocr_due = ocr_due || (periodic && !reuse_static);
        let review_pending = self.consecutive_yolo_timeouts > 0 || self.dialog_review.needs_read()
            || self.popup.foreground_notice_pending() || self.loop_watch.needs_review()
            || self.queue_return.is_some();
        let defer_menu = detect_enabled && !ocr_due && vision.has_ocr() && self.last_ocr_frame.is_some()
            && self.last_detect_frame != Some(frame_key)
            && policy.defer_menu_detection(self.last_page, ocr_changed,
                self.pending_ui_refresh || self.collection_guard || self.match_active || review_pending);
        // A discarded, changed menu poll cannot supply evidence for an
        // action. Keep motion history, but don't scan every scenario's
        // probes, focus and dialog buttons against outdated OCR labels.
        if defer_menu && !match_popup_context && !mostly_black && self.ocr_stale_failures == 0
            && self.page_transition.menu_settle.is_none() && self.page_transition.focus_review.is_none()
        {
            if let Some(perf) = &self.session_performance { perf.defer_yolo(); }
            if let Some(grid) = crate::probes::frame_luma_grid(frame) {
                self.last_luma_grid = Some(grid);
            }
            return Ok(ObservedFrame {
                observation: Observation {
                    evidence_stale: true, width: frame.w, height: frame.h,
                    ..Observation::default()
                },
                fresh_ocr: false,
                fresh_yolo: false,
            });
        }
        let mut previous_menu = None;
        if ocr_due {
            previous_menu = self.static_ocr_pixels.take();
            if let Some(cue) = cue.filter(|_| !mostly_black) {
                self.last_match_wake_cue = Some(cue);
                if edge_wake {
                    self.last_match_wake_edge = Some(now);
                }
            }
            self.last_ocr_attempt_at = Some(now);
            // Clear pending navigation only after this read succeeds.
        }
        let mut fresh_ocr = false;
        let mut osd_rect: Option<[f32; 4]> = None;
        let skip_pitch = policy.skip_detection(ocr_due, input_due);
        let mut parallel_yolo = None;
        let mut words = if ocr_due {
            let incremental = !ocr_due_for_input && !self.collection_guard && !mostly_black
                && !popup_or_transition && cue.is_none() && self.ocr_stale_failures == 0
                && supports_incremental_ocr(self.last_page);
            let parallel_ok = detect_enabled
                && self.last_detect_frame != Some(frame_key)
                && !skip_pitch
                && !defer_menu
                && self.page_transition.menu_settle.is_none()
                && self.ocr_stale_failures == 0
                && vision.can_parallel_ocr_and_yolo();
            let (result, elapsed) = if parallel_ok {
                let (score_thresh, iou_thresh) = self.yolo_thresholds();
                let (ocr_res, ocr_elapsed, yolo_res, yolo_elapsed) =
                    vision.recognize_and_detect(&frame.as_bgra(), incremental, score_thresh, iou_thresh);
                parallel_yolo = Some((yolo_elapsed, yolo_res));
                (ocr_res, ocr_elapsed)
            } else {
                let started = Instant::now();
                let ocr_res = vision.recognize_frame(&frame.as_bgra(), incremental);
                (ocr_res, started.elapsed())
            };
            self.pending_samples[1] = Some(InferenceSample { elapsed, failed: result.is_err() });
            self.costs.ocr = Some(elapsed);
            if result.is_ok() {
                if let Some(t) = vision.ocr_timings() {
                    if let Some(perf) = &self.session_performance {
                        perf.ocr_stages([t.preprocess, t.detect, t.boxes, t.recognize, t.reread]);
                    }
                    if self.perf_trace_sink.is_some() && self.costs.ocr.is_some_and(|d| d >= Duration::from_secs(1)) {
                        self.emit_perf_trace(&format!("[OCR 慢帧] 预处理 {}ms 检测 {}ms 检测框 {}ms 识别 {}ms 复核 {}ms 复用 {}/{}",
                            t.preprocess.as_millis(), t.detect.as_millis(), t.boxes.as_millis(),
                            t.recognize.as_millis(), t.reread.as_millis(), t.cached, t.lines));
                    }
                }
                if let (Some(cs), Some(perf)) = (vision.ocr_cache_stats(), &self.session_performance) {
                    perf.ocr_cache(cs.hits, cs.misses, cs.total_invalidations());
                }
            }
            self.costs.full_ocr = self.costs.ocr;
            match result {
                Ok(words) => {
                    if self.perf_trace_sink.is_some() {
                        self.runtime_raw_ocr = words.iter().map(|word| word.text.clone()).collect();
                    }
                    fresh_ocr = true;
                    self.last_ocr_at = Some(Instant::now());
                    self.last_ocr_frame = Some(frame_key);
                    if ocr_changed {
                        self.pending_ui_refresh = false;
                    }
                    // P1-9：OCR 一旦成功，清掉连续失败计数。
                    self.ocr_stale_failures = 0;
                    // C# `OcrRecognizer.RecognizeAsync` 的 `FilterWindowTitlebar`：
                    // 先剔窗口标题栏装饰词，再剔 RTSS/Afterburner 性能浮层词。
                    // 两步都只过滤 OCR 词块，不裁切图像，YOLO/像素探针坐标不变。
                    let words = Self::filter_titlebar_words(Self::correct_words(words));
                    let (mut words, detected_osd) = Self::filter_perf_osd_with_rect(words);
                    osd_rect = detected_osd;
                    super::menu_labels::repair_menu_labels(&mut words, &mut self.menu_repairs);
                    if let Some(cost) = super::menu_labels::review_league_debit_labels(
                        frame, &mut words, vision, &mut self.menu_repairs,
                    ) {
                        self.add_roi_ocr_cost(cost);
                    }
                    if !steady_match && (!popup_or_transition || self.stale_watch.overdue(3000)) {
                        if let Some(cost) = super::menu_labels::review_weak_label(
                            frame, &mut words, vision, &mut self.menu_repairs,
                        ) {
                            self.add_roi_ocr_cost(cost);
                        }
                    }
                    self.last_words.clone_from(&words);
                    words
                }
                Err(e) => {
                    if let Some((yolo_elapsed, yolo_res)) = parallel_yolo.take() {
                        self.costs.yolo = Some(yolo_elapsed);
                        let failed = yolo_res.is_err();
                        self.pending_samples[0] = Some(InferenceSample {
                            elapsed: yolo_elapsed,
                            failed,
                        });
                        if let Err(ye) = yolo_res {
                            if ye.is::<v2_vision::YoloTimeoutError>() {
                                self.consecutive_yolo_timeouts =
                                    self.consecutive_yolo_timeouts.saturating_add(1);
                            }
                        }
                        self.last_detect_frame = None;
                        self.last_detects.clear();
                    }
                    if force_ocr || self.last_words.is_empty() {
                        // A failed required refresh invalidates the previous evidence, even
                        // when the next capture has exactly the same pixels.
                        self.last_ocr_at = None;
                        self.last_ocr_frame = None;
                        self.last_detect_frame = None;
                        self.last_detects.clear();
                        return Err(EngineError::Inference(format!("OCR 推理失败：{e}")));
                    }
                    // P1-9：陈旧词块只续命有限次——连续失败超过上限即返回
                    // 错误，让 run_step 的连续错误计数/退避/failure-dump
                    // 接管，不再拿几分钟前的画面词块继续决策按键。
                    if self.ocr_stale_failures >= OCR_STALE_MAX_REUSE {
                        return Err(EngineError::Inference(format!(
                            "OCR 推理失败（连续 {n} 次失败，复用上限 {OCR_STALE_MAX_REUSE} 次已耗尽）：{e}",
                            n = self.ocr_stale_failures
                        )));
                    }
                    self.ocr_stale_failures += 1;
                    // 单轮失败仍保留诊断词块；像素变了则暂停决策。
                    self.last_words.clone()
                }
            }
        } else {
            self.last_words.clone()
        };
        use super::detection::DetectionRead;
        // A failed OCR attempt cannot authorize input, even on an unchanged image.
        // Keep the old words for diagnostics, but never mix them with new boxes.
        // On a fresh OCR pass the old text may have changed even on identical
        // pixels. Cached probes are eligible only for the matching words.
        let precomputed_probes = if !mostly_black {
            Some(
                self.static_ocr_pixels
                    .as_ref()
                    .filter(|_| !fresh_ocr && exact.is_some() && !ocr_changed)
                    .map_or_else(|| compute_screen_probes(frame, &words), |s| s.probes),
            )
        } else {
            None
        };
        let active_mode = self.active.map(|i| self.scenarios[i].id());
        let defer_menu_settle_yolo = detect_enabled && !review_pending
            && self.last_detect_frame != Some(frame_key) && self.page_transition.menu_settle.as_ref().is_some_and(|review| {
            !self.collection_guard
                && !self.session.step_once
                && !popup_or_transition
                && !mostly_black
                && precomputed_probes.as_ref().is_some_and(|probes| {
                    let mut lite = Observation { probes: *probes, words: std::mem::take(&mut words), ..Default::default() };
                    let page = if fresh_ocr {
                        self.match_brain.classify_with_probes(&lite, probes)
                    } else { self.last_page };
                    let defer = review.can_defer_yolo(active_mode, page, &lite, fresh_ocr, ocr_changed, Instant::now());
                    words = std::mem::take(&mut lite.words);
                    defer
                })
        });
        let read = if self.ocr_stale_failures > 0 {
            self.last_detect_frame = None;
            self.last_detects.clear();
            DetectionRead::Skipped
        } else if defer_menu_settle_yolo || defer_menu {
            if let Some(perf) = &self.session_performance { perf.defer_yolo(); }
            DetectionRead::Skipped
        } else if let Some((yolo_elapsed, yolo_res)) = parallel_yolo.take() {
            self.costs.yolo = Some(yolo_elapsed);
            self.costs.overlapped = true;
            let read = self.handle_detection_result(frame_key, yolo_res)?;
            if matches!(read, DetectionRead::Fresh(_)) {
                if let (Some(perf), Some(model)) = (&self.session_performance, &vision.yolo) {
                    perf.yolo_stages([model.last_prep_ms, model.last_infer_ms, model.last_post_ms]);
                }
            }
            read
        } else {
            self.observe_detections(frame, vision, frame_key, detect_enabled, skip_pitch)?
        };
        if fresh_ocr {
            // Both inference calls share the same frame budget. No CPU polling
            // on the hot path, and no changes to the user's timing settings.
            let cost = self.costs.total();
            self.pitch_pressure = if steady_match && !input_due {
                pitch_pressure(self.pitch_pressure, cost)
            } else { 0 };
        }
        let fresh_yolo = matches!(read, DetectionRead::Fresh(_));
        let skipped = matches!(read, DetectionRead::Skipped);
        let yolo_timed_out = matches!(read, DetectionRead::TimedOut);
        let detects = match read {
            DetectionRead::Fresh(boxes) | DetectionRead::Cached(boxes) => boxes,
            DetectionRead::Disabled | DetectionRead::Skipped | DetectionRead::TimedOut => Vec::new(),
        };
        let evidence_stale = skipped || self.evidence_is_stale(frame_key, detect_enabled && !yolo_timed_out);
        // The detector never mutates pixels or OCR. Even a discarded frame
        // needs at most one probe scan; eligibility still uses evidence_stale.
        let mut probes = precomputed_probes.unwrap_or_else(|| compute_screen_probes(frame, &words));
        if probes.has_pixels {
            if let Some(grid) = crate::probes::frame_luma_grid(frame) {
                let mad = self
                    .last_luma_grid
                    .map_or(0.0, |prev| crate::probes::frame_motion_mad(&prev, &grid));
                probes.cutscene_motion_mad = mad;
                probes.pre_match_cutscene_motion =
                    mad >= 8.0 && !probes.mostly_light_page && !probes.dialog_panel_on_black;
                self.last_luma_grid = Some(grid);
            }
        }
        // This probe depends only on pixels. A changed stride or a single
        // changed byte invalidates it, even under sustained OCR pressure.
        let cached_focus = exact.and_then(|_| {
            previous_menu.as_ref().or(self.static_ocr_pixels.as_ref())?.hub_focus
        });
        let (focused_hub_slot, hub_focus_needs_retry) = current_focus.or(cached_focus).unwrap_or_else(|| {
            let (slot, _, retry) = inspect_hub_focus(frame);
            (slot, retry)
        });
        words.retain(crate::perception::is_finite_word);
        let obs = Observation {
            words,
            detects,
            evidence_stale,
            yolo_timed_out,
            mostly_black,
            width: frame.w,
            height: frame.h,
            probes,
            focused_hub_slot,
            hub_focus_needs_retry,
            popup_buttons: Vec::new(),
            ..Default::default()
        };
        let (obs, cacheable_menu) = self.review_observation(frame, vision, obs, frame_review::ReviewRequest {
            fresh_ocr, reuse_static, cue, prior_field, review,
        });
        // Limit this cache to unambiguous menu frames, and bound retained
        // memory to at most one normal 4K BGRA capture. Recheck hub focus on each poll.
        if cacheable_menu && obs.popup_buttons.is_empty() && frame.bgra.len() <= 32 * 1024 * 1024 {
            let mut snapshot = match previous_menu {
                Some(old) if exact.is_some() && !fresh_ocr => old.refreshed(probes),
                previous => static_menu::Snapshot::capture_with_osd(
                    frame, frame_key, probes, previous, osd_rect, &obs.words, &obs.detects,
                ),
            };
            if self.costs.ocr.is_some() {
                snapshot.set_cost(self.costs.total());
            }
            snapshot.hub_focus = Some((focused_hub_slot, hub_focus_needs_retry));
            self.static_ocr_pixels = Some(snapshot);
        }
        Ok(ObservedFrame { observation: obs, fresh_ocr, fresh_yolo })
    }

    pub(super) fn match_wake_edge_due(&self, cue: Option<MatchWakeCue>, changed: bool, now: Instant) -> bool {
        changed
            && cue.is_some()
            && cue != self.last_match_wake_cue
            && self.last_match_wake_edge.is_none_or(|last| {
                now.saturating_duration_since(last) >= MATCH_WAKE_EDGE_FLOOR
            })
    }

    pub(super) fn add_roi_ocr_cost(&mut self, elapsed: Duration) {
        self.costs.add_roi(elapsed);
    }

    pub(super) fn early_ui_refresh_due(pending: bool, changed: bool, interval: u128, attempted: Option<Instant>) -> bool {
        pending && changed && attempted.is_none_or(|at| at.elapsed().as_millis() >= interval.min(220))
    }

    pub(super) fn enrich_fragment_ocr(base: &Observation, frame: &Frame, words: Vec<Word>) -> Observation {
        let mut enriched = base.clone();
        enriched.replace_words(Self::filter_perf_osd(Self::filter_titlebar_words(
            Self::correct_words(words),
        )));
        enriched.probes = compute_screen_probes(frame, &enriched.words);
        PopupBrain::observe_buttons(&mut enriched, frame);
        enriched
    }

    /// G02：OCR 词块的词典纠错（`OcrLexiconCorrector`）。
    /// `Word.score` 只有落在 [0,1] 区间内才按 0.85 阈值纠错（v2-vision
    /// 的 score 是原始 logit 均值，区间外不纠）；归一（繁→简）只用于
    /// 匹配，不在这里改词文本——纠错只改确实误读的词。
    pub(super) fn correct_words(words: Vec<Word>) -> Vec<Word> {
        words
            .into_iter()
            .map(|mut w| {
                let s = f64::from(w.score);
                if (0.0..f64::from(crate::ocr_norm::HIGH_CONFIDENCE_CUTOFF)).contains(&s) {
                    if let Some(fixed) = crate::ocr_norm::raw_replacement(&w.text, s) {
                        w.text = fixed;
                    }
                }
                w
            })
            .collect()
    }

    /// Windows 窗口标题栏词过滤（C# `IsWindowTitlebarWord` 对齐）。
    /// 必须早于 OSD 过滤：C# 的 OSD 候选也会先排除标题栏词。
    pub(super) fn filter_titlebar_words(mut words: Vec<Word>) -> Vec<Word> {
        words.retain(|w| !crate::ocr_norm::is_window_titlebar_word(&w.text, w.x, w.y, w.w, w.h));
        words
    }

    /// 顶部性能监控浮层词过滤（C# `DetectTopBandPerfOsd` 精简移植）。
    /// 词文本此时已经过 `correct_words` 和标题栏过滤，与 C# 的过滤顺序一致。
    pub(super) fn filter_perf_osd(words: Vec<Word>) -> Vec<Word> {
        Self::filter_perf_osd_with_rect(words).0
    }

    /// Filter top-band performance OSD words and return their tight normalized
    /// bounding box `[min_x, min_y, max_x, max_y]` when any OSD word was removed.
    pub(super) fn filter_perf_osd_with_rect(words: Vec<Word>) -> (Vec<Word>, Option<[f32; 4]>) {
        let refs: Vec<(&str, f32, f32, f32, f32)> = words
            .iter()
            .map(|w| (w.text.as_str(), w.x, w.y, w.w, w.h))
            .collect();
        let keep = crate::ocr_norm::perf_osd_keep_mask(&refs);
        let mut kept = Vec::with_capacity(words.len());
        let mut rect: Option<[f32; 4]> = None;
        for (word, is_kept) in words.into_iter().zip(keep) {
            if is_kept {
                kept.push(word);
            } else {
                let (x0, y0, x1, y1) = (word.x, word.y, word.x + word.w, word.y + word.h);
                rect = Some(match rect {
                    None => [x0, y0, x1, y1],
                    Some([ax0, ay0, ax1, ay1]) => [ax0.min(x0), ay0.min(y0), ax1.max(x1), ay1.max(y1)],
                });
            }
        }
        (kept, rect)
    }
}

// Back off only periodic live-pitch reads. Popup, input and forced reads
// still use the immediate path and reset pressure.
pub(super) fn supports_incremental_ocr(page: PageKind) -> bool {
    matches!(
        page,
        PageKind::MainMenu
            | PageKind::MatchHub
            | PageKind::LeaguePage
            | PageKind::PointsPage
            | PageKind::FullTime
            | PageKind::ItemList
            | PageKind::DifficultyPage
            | PageKind::MatchStartPage
            | PageKind::LeagueSquadPage
            | PageKind::MatchHistory
            | PageKind::CampaignGridPage
    )
}

fn pitch_pressure(previous: u8, cost: Duration) -> u8 {
    match cost.as_millis() {
        150.. => previous.saturating_add(1).min(3),
        0..=90 => previous.saturating_sub(1),
        _ => previous,
    }
}

#[test]
fn pitch_backoff_requires_sustained_latency() {
    let step = |p, ms| pitch_pressure(p, Duration::from_millis(ms));
    assert_eq!(step(0, 200), 1);
    assert_eq!(step(1, 150), 2);
    assert_eq!(step(2, 120), 2);
    assert_eq!(step(2, 80), 1);
}

#[test]
fn filter_perf_osd_with_rect_tracks_removed_top_band_box() {
    let w = |text: &str, x, y, width, h| Word {
        text: text.into(),
        x,
        y,
        w: width,
        h,
        score: 0.99,
    };
    let clean = vec![w("前往比赛", 0.10, 0.25, 0.15, 0.05)];
    let (kept_clean, rect_clean) = BotEngine::filter_perf_osd_with_rect(clean);
    assert_eq!(kept_clean.len(), 1);
    assert_eq!(rect_clean, None);

    let with_osd = vec![
        w("FPS", 0.32, 0.006, 0.03, 0.02),
        w("120", 0.36, 0.006, 0.03, 0.02),
        w("CPU", 0.41, 0.006, 0.03, 0.02),
        w("92°C", 0.45, 0.006, 0.04, 0.02),
        w("GPU", 0.51, 0.006, 0.03, 0.02),
        w("84°C", 0.55, 0.006, 0.04, 0.02),
        w("前往比赛", 0.10, 0.25, 0.15, 0.05),
    ];
    let (kept, rect) = BotEngine::filter_perf_osd_with_rect(with_osd);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].text, "前往比赛");
    let r = rect.expect("expected OSD bounding rect");
    assert!((r[0] - 0.32).abs() < 1e-4);
    assert!((r[1] - 0.006).abs() < 1e-4);
    assert!((r[2] - 0.59).abs() < 1e-4);
    assert!((r[3] - 0.026).abs() < 1e-4);
}
