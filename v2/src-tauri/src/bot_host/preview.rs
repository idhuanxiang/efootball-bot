use super::*;

impl BotHost {
    /// Snapshot the latest frame without holding the ring lock during encoding or I/O.
    pub(crate) fn latest_preview_frame(&self) -> Option<Arc<frame_ring::LatestFrame>> {
        self.frame_ring.lock().ok().and_then(|ring| ring.latest.clone())
    }

    pub(crate) fn feedback_frames(&self) -> frame_ring::FeedbackSnapshot {
        self.frame_ring.lock().ok().map(|ring| {
            let (preview, history, decisions) = ring.feedback_frames();
            frame_ring::FeedbackSnapshot { preview, history, decisions,
                generation: ring.session_generation, previous_failure: ring.previous_failure() }
        }).unwrap_or_default()
    }

    pub(crate) fn feedback_generation(&self) -> u64 {
        lock(&self.state).session_generation
    }

    #[cfg(test)]
    pub(crate) fn with_report_test_frame(
        data_dir: PathBuf,
        frame: Option<Arc<frame_ring::LatestFrame>>,
    ) -> Self {
        let host = Self::with_data_dir(data_dir);
        lock(&host.frame_ring).latest = frame.map(|frame| Arc::new(frame.feedback_test_window()));
        host
    }

    /// G30：预览帧（帧环里的最新 1 帧 PNG，base64）。无帧时返回 Err，
    /// 不返回旧帧/空白图。
    pub fn preview_frame(&self) -> Result<PreviewFrameDto, String> {
        let screen = lock(&self.state).last_screen.clone();
        let frame = self.latest_preview_frame();
        match frame {
            Some(f) => Ok(PreviewFrameDto {
                png_base64: base64_encode(f.png().ok_or("预览帧编码失败")?),
                width: f.width,
                height: f.height,
                black: f.black,
                at: chrono::DateTime::<chrono::Utc>::from(f.at).to_rfc3339(),
                screen,
            }),
            None => Err("暂无预览帧（挂机未启动或尚未收到第一帧）".to_string()),
        }
    }

    /// 条件取帧：前端把上一次的 `at` 带回来，帧没换就返回 `None`。
    ///
    /// 预览默认 200ms 轮询，但捕获侧的快照节流是 500ms（`frame_ring::
    /// ENCODE_MIN_INTERVAL`）：一半以上的调用拿的是同一帧。原实现每次都
    /// 克隆整张 PNG、base64 编码再走 IPC（100–300KB/次），纯界面就为
    /// 重复传输付 CPU 和带宽。把去重放到只有一份帧数据的后端，帧没变
    /// 时回一个 `null`，省掉编码与传输。
    pub fn preview_frame_if_new(&self, last_at: Option<&str>) -> Option<PreviewFrameDto> {
        let (frame, at) = {
            let ring = self.frame_ring.lock().ok()?;
            let frame = ring.latest.as_ref()?;
            let at = chrono::DateTime::<chrono::Utc>::from(frame.at).to_rfc3339();
            if last_at == Some(at.as_str()) {
                return None;
            }
            (frame.clone(), at)
        };
        Some(PreviewFrameDto {
            png_base64: base64_encode(frame.png()?),
            width: frame.width,
            height: frame.height,
            black: frame.black,
            at,
            screen: lock(&self.state).last_screen.clone(),
        })
    }

    /// 独立预览：开启（表五“预览（用户已报）”）。
    ///
    /// 会话在跑时不另开线程，复用会话帧环，只回提示；已在跑时直接回提示，
    /// 不重复起线程；线程意外退出过（panic）时先回收再重起。成功返回一句
    /// 提示（前端当 transient 消息显示）；Linux 上捕获本身不支持，返回 Err。
    pub fn preview_start(&self) -> Result<String, String> {
        #[cfg(not(target_os = "windows"))]
        {
            Err("独立预览仅支持 Windows（屏幕捕获 DXGI/WGC 是 Windows API）".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            // Read config outside the locks; then reserve the preview slot atomically
            // with the bot's starting/running state (state → preview).
            let mode = self.load_config().capture_mode;
            let state = lock(&self.state);
            if state.updating {
                return Err("正在安装更新，暂不能开启预览".to_string());
            }
            if state.running {
                lock(&self.frame_ring).preview_requested = true;
                return Ok("会话运行中，预览复用会话帧环".to_string());
            }
            if state.starting || state.stopping || state.worker_live() {
                return Err("挂机正在启动或退出，请稍后开启独立预览".to_string());
            }
            let mut slot = lock(&self.preview);
            preview_lifecycle::reap_finished(&mut slot);
            if let Some(entry) = slot.as_ref() {
                return if entry.stop.load(Ordering::Acquire) {
                    Err(preview_lifecycle::STOP_TIMEOUT_MESSAGE.to_string())
                } else {
                    lock(&self.frame_ring).preview_requested = true;
                    Ok("预览已在运行".to_string())
                };
            }
            // An independent preview cannot display a frame left by the
            // previous backend, including an explicit DXGI run.
            lock(&self.frame_ring).latest = None;
            let stop = Arc::new(AtomicBool::new(false));
            let last_error = Arc::new(Mutex::new(None));
            let ring = Arc::clone(&self.frame_ring);
            let data_dir = self.data_dir.clone();
            let handle = thread::Builder::new()
                .name("standalone-preview".to_string())
                .spawn({
                    let stop = Arc::clone(&stop);
                    let last_error = Arc::clone(&last_error);
                    move || {
                        standalone_preview_loop(stop, last_error, ring, data_dir, mode);
                    }
                })
                .map_err(|e| format!("独立预览线程启动失败：{e}"))?;
            *slot = Some(StandalonePreview { stop, handle, last_error });
            lock(&self.frame_ring).preview_requested = true;
            drop(slot);
            drop(state);
            self.log("info", "独立预览已开启（未启动挂机，按游戏窗口取帧）");
            Ok("独立预览已开启".to_string())
        }
    }

    /// 请求停止，至多等 1.5 秒。未退的原生线程仍占槽，等它真的退出后才能重开。
    pub fn preview_stop(&self) -> Result<(), String> {
        lock(&self.frame_ring).preview_requested = false;
        self.stop_standalone_preview()
    }

    pub(super) fn stop_standalone_preview(&self) -> Result<(), String> {
        preview_lifecycle::stop_preview(&self.preview, preview_lifecycle::STOP_TIMEOUT)
            .map_err(|reason| {
                self.log("warn", reason);
                reason.to_string()
            })
    }

    /// 独立预览：状态（面板按无帧原因分态显示的依据）。
    #[must_use]
    pub fn preview_status(&self) -> PreviewStatusDto {
        let (standalone_running, stopping, error_handle) = {
            let slot = lock(&self.preview);
            slot.as_ref().filter(|entry| !entry.handle.is_finished())
                .map(|entry| {
                    let stopping = entry.stop.load(Ordering::Acquire);
                    (!stopping, stopping, Some(Arc::clone(&entry.last_error)))
                }).unwrap_or((false, false, None))
        };
        let (has_frame, black, stale) = match self.frame_ring.lock().ok().and_then(|g| g.latest.clone()) {
            Some(f) => (
                true,
                f.black,
                f.at.elapsed()
                    .map(|d| d >= frame_ring::STALE_AFTER)
                    .unwrap_or(false),
            ),
            None => (false, false, false),
        };
        PreviewStatusDto {
            running: standalone_running || lock(&self.state).running,
            error: if stopping {
                Some("独立预览正在停止：等待后台抓图退出".to_string())
            } else {
                error_handle.and_then(|e| lock(&e).clone())
            },
            has_frame,
            black,
            stale,
        }
    }

    /// G25：开始手动采样（按 `FrameDump.IntervalMs` 落盘到 `captures/<日期>/`）。
    /// Linux 上无帧可采，返回明确错误。
    pub fn manual_sample_start(&self) -> Result<String, String> {
        #[cfg(not(target_os = "windows"))]
        {
            Err("手动采样仅支持 Windows（Linux 上没有游戏画面可采）".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            let cfg = self.load_config();
            let interval_ms = sampling::normalized_interval_ms(i64::from(cfg.frame_dump.interval_ms));
            let bot_running = {
                let s = lock(&self.state);
                s.starting || s.worker_live()
            };
            sampling::start_manual(&self.sampling, &self.data_dir, interval_ms)?;
            if !bot_running {
                let stop = Arc::new(AtomicBool::new(false));
                lock(&self.sampling).set_standalone_stop(Some(Arc::clone(&stop)));
                let sampling = Arc::clone(&self.sampling);
                let data_dir = self.data_dir.clone();
                let mode = cfg.capture_mode;
                let max_frames_per_day = cfg.learning.max_frames_per_day.max(1) as u32;
                let thread_stop = Arc::clone(&stop);
                if let Err(e) = thread::Builder::new()
                    .name("manual-sample-capture".to_string())
                    .spawn(move || {
                        standalone_manual_sample_loop(
                            thread_stop,
                            sampling,
                            data_dir,
                            mode,
                            max_frames_per_day,
                        );
                    })
                {
                    lock(&self.sampling).set_standalone_stop(None);
                    return Err(format!("独立手动采样线程启动失败：{e}"));
                }
            } else {
                lock(&self.sampling).set_standalone_stop(None);
            }
            Ok(format!(
                "手动采样已开始（最短间隔 {interval_ms}ms → data/captures/<日期>/）"
            ))
        }
    }

    /// G25：停止手动采样，返回本次已存帧数。
    pub fn manual_sample_stop(&self) -> Result<String, String> {
        let mut s = self.sampling.lock().unwrap_or_else(|e| e.into_inner());
        Ok(s.stop_manual())
    }

    /// G25：查询当前手动采样状态（是否激活、今日已存与待写帧数）。
    pub fn manual_sample_status(&self) -> sampling::ManualSampleStatus {
        let mut s = self.sampling.lock().unwrap_or_else(|e| e.into_inner());
        s.status()
    }

    /// 抓拍当前游戏窗口的 1 帧原始分辨率 PNG（最高 2560 宽）到 `data/captures/<日期>/`。
    pub fn manual_sample_snap(&self) -> Result<String, String> {
        #[cfg(not(target_os = "windows"))]
        {
            Err("单帧抓拍仅支持 Windows（Linux 上没有游戏画面可采）".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            let hwnd = crate::tools::find_game_window()
                .ok_or_else(|| "未找到游戏窗口，请先启动 eFootball".to_string())?;
            let hwnd_isize = hwnd.0 as isize;
            let cfg = self.load_config();
            let backend = capture_backend_name(cfg.capture_mode, hwnd_isize);
            let mut capturer =
                v2_vision::open_capturer_with_data_dir(backend, hwnd_isize, self.data_dir.clone())
                    .or_else(|_| {
                        v2_vision::open_capturer_with_data_dir(
                            "auto",
                            hwnd_isize,
                            self.data_dir.clone(),
                        )
                    })
                    .map_err(|e| format!("打开捕获失败：{e}"))?;
            let mut fallback_frame: Option<v2_vision::Frame> = None;
            let mut picked: Option<v2_vision::Frame> = None;
            for _ in 0..8 {
                match capturer.next_frame(200) {
                    Ok(Some(frame)) => {
                        if !frame.mostly_black() {
                            picked = Some(frame);
                            break;
                        }
                        if fallback_frame.is_none() {
                            fallback_frame = Some(frame);
                        }
                    }
                    Ok(None) => continue,
                    Err(e) => return Err(format!("读取画面失败：{e}")),
                }
            }
            let frame = picked
                .or(fallback_frame)
                .ok_or_else(|| "未读取到游戏画面（窗口可能被最小化或未渲染）".to_string())?;
            let (path, w, h) = sampling::save_snap_frame(&self.sampling, &self.data_dir, frame)?;
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("capture.png");
            Ok(format!("已抓拍原图 {w}×{h} → {name}"))
        }
    }
}

#[cfg(target_os = "windows")]
fn standalone_manual_sample_loop(
    stop: Arc<AtomicBool>,
    sampling: sampling::SharedSampling,
    data_dir: PathBuf,
    mode: v2_core::config::CaptureMode,
    max_frames_per_day: u32,
) {
    while !stop.load(Ordering::Acquire) {
        let Some(hwnd) = crate::tools::find_game_window() else {
            sleep_or_stop(&stop, Duration::from_secs(2));
            continue;
        };
        let hwnd_isize = hwnd.0 as isize;
        let backend = capture_backend_name(mode, hwnd_isize);
        let mut capturer =
            match v2_vision::open_capturer_with_data_dir(backend, hwnd_isize, data_dir.clone()) {
                Ok(c) => c,
                Err(_) => match v2_vision::open_capturer_with_data_dir(
                    "auto",
                    hwnd_isize,
                    data_dir.clone(),
                ) {
                    Ok(c) => c,
                    Err(_) => {
                        sleep_or_stop(&stop, Duration::from_secs(2));
                        continue;
                    }
                },
            };
        let mut consecutive_errors = 0u32;
        while !stop.load(Ordering::Acquire) {
            let (ticket, retry) = {
                let mut s = lock(&sampling);
                if !s.active {
                    return;
                }
                let now = Instant::now();
                let ticket = s.manual_ticket(now, max_frames_per_day);
                let retry = ticket.is_none().then(|| s.standalone_retry_delay(now));
                (ticket, retry)
            };
            let Some(ticket) = ticket else {
                if let Some(delay) = retry {
                    let until = Instant::now() + delay;
                    while !stop.load(Ordering::Acquire) {
                        let left = until.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            break;
                        }
                        thread::sleep(left.min(Duration::from_millis(100)));
                    }
                }
                continue;
            };
            match capturer.next_frame(500) {
                Ok(Some(frame)) => {
                    consecutive_errors = 0;
                    if !frame.mostly_black() {
                        sampling::enqueue_raw_manual(&sampling, ticket, frame);
                    }
                }
                Ok(None) => {
                    consecutive_errors = 0;
                    sleep_or_stop(&stop, Duration::from_millis(50));
                }
                Err(_) => {
                    consecutive_errors += 1;
                    if consecutive_errors >= 5 {
                        break;
                    }
                    sleep_or_stop(&stop, Duration::from_millis(250));
                }
            }
        }
    }
}
