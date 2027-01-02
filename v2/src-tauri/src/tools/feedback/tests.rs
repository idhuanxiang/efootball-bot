use super::*;

#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn triage_does_not_infer_input_failure_from_pending_frames() {
        assert_eq!(triage(0, 0, 0, false).0, "inconclusive");
        assert_eq!(triage(1, 1, 0, false).0, "pending");
        assert_eq!(triage(1, 1, 9, true).0, "awaiting_evidence");
        assert_eq!(triage(1, 0, 0, true).0, "unexpected_transition");
        assert_eq!(triage(3, 1, 0, true).0, "focus_stalled");
    }

    #[test]
    fn visit_excludes_prior_sessions_and_interleaved_tasks() {
        let rows = [("league", 1u64), ("weekly", 2), ("league", 3), ("league", 4)];
        fn key<'a>(row: &'a (&'static str, u64)) -> (&'a str, u64) { *row }
        assert_eq!(current_visit(&rows, None, key), &rows[2..]);
        assert_eq!(current_visit(&rows, Some(4), key), &rows[3..]);
        assert!(current_visit(&rows, Some(5), key).is_empty());
        assert!(current_visit(&rows[..0], None, key).is_empty());
    }

    #[test]
    fn workshop_crop_requires_window_consent_and_budget() {
        let base = std::env::temp_dir().join(format!("control-{}-{}", std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()));
        fs::create_dir_all(&base).unwrap();
        let host = BotHost::with_report_test_frame(base.clone(), None);
        let mut snap = Snapshot::capture(&host);
        let source = v2_vision::Frame { bgra: vec![20; 412 * 80], w: 100, h: 80,
            stride: 412, dbg: String::new() };
        let pct = [30, 25, 70, 75];
        let mut frame = LatestFrame::new(vec![1; 12], 2, 2, false, std::time::SystemTime::now());
        assert!(frame.clone().with_control(&source, pct).control_png().is_none());
        frame.feedback_window_only = true;
        frame.feedback_role = Some("before_input");
        let frame = Arc::new(frame.with_control(&source, pct));
        let bytes = frame.png().unwrap().len() as u64;
        snap.history = vec![frame.clone()];
        let mask = Redactor::new(&json!({}));
        let mut files = vec![];
        snap.attach_images(&base, &mask, &mut files, false).unwrap();
        assert!(!base.join("control-0.png").exists());
        snap.attach_images_with_budget(&base, &mask, &mut files, true, bytes).unwrap();
        assert!(!base.join("control-0.png").exists());
        snap.images.clear();
        snap.attach_images(&base, &mask, &mut files, true).unwrap();
        assert_eq!(snap.images[0]["native_control"], "control-0.png");
        let png = fs::read(base.join("control-0.png")).unwrap();
        assert_eq!(&png[16..24], &[0,0,0,40,0,0,0,40]);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn feedback_images_are_bounded_distinct_and_bound_to_their_own_decision() {
        let base = std::env::temp_dir().join(format!(
            "feedback-images-{}-{}", std::process::id(), Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&base).unwrap();
        let host = BotHost::with_report_test_frame(base.clone(), None);
        let mut snap = Snapshot::capture(&host);
        let start = std::time::SystemTime::now();
        let frame = |n, role| {
            let mut frame = LatestFrame::new(vec![1; 3], 1, 1, false, start + std::time::Duration::from_millis(n));
            frame.feedback_role = role;
            Arc::new(frame)
        };
        snap.history = vec![frame(1, Some("last_progress")), frame(2, Some("before_input")),
            frame(3, Some("after_input")), frame(4, Some("last_decision"))];
        snap.preview = Some(frame(5, None));
        for (i, image) in snap.history.iter().enumerate() {
            image.decision.set(json!({"frame":42+i,"captured_at_ms":1000+i,"page":"test",
                "action":"Wait","decision_reason":{"detail":"测试"},
                "input_submission":"submitted_to_pad",
                "observation":{"prior_decision_frame":41+i,"result":"no_change_seen"},
                "secret":"hidden-value"}).to_string()).unwrap();
        }
        let mut files = vec![];
        let mask = Redactor::new(&json!({"token":"hidden-value"}));
        assert_eq!(snap.attach_images(&base, &mask, &mut files, true).unwrap(), 4);
        assert_eq!(snap.images[0]["decision"]["frame"], 45);
        assert_eq!(snap.images[2]["role"], "before_input");
        assert_eq!(snap.images[2]["at_ms"], 1001);
        assert_eq!(snap.images[3]["decision_from_same_capture"], true);
        assert_eq!(fs::read(base.join("before-2.png")).unwrap(), frame(2, None).png().unwrap());
        assert!(!fs::read_to_string(base.join("evidence.json")).unwrap().contains("hidden-value"));
        let guide = snap.replay_guide();
        assert!(guide.contains("#42") && guide.contains("不代表游戏收到") && guide.contains("未观察到变化"));
        // Tight budget: retain the newest two captures; every advertised
        // image member exists and no discarded member enters the timeline.
        let limited_dir = base.join("limited");
        fs::create_dir(&limited_dir).unwrap();
        let mut limited = Snapshot::capture(&host);
        limited.history = snap.history.clone();
        let two_pngs = 2 * limited.history[0].png().unwrap().len() as u64;
        let mut limited_files = vec![];
        assert_eq!(limited.attach_images_with_budget(&limited_dir, &mask, &mut limited_files, true, two_pngs).unwrap(), 2);
        let evidence: serde_json::Value = serde_json::from_slice(&fs::read(limited_dir.join("evidence.json")).unwrap()).unwrap();
        assert_eq!(evidence["screenshots_omitted_by_size"], 2);
        let images = evidence["screenshots"].as_array().unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!(images[0]["frame"], 45);
        assert_eq!(images[1]["frame"], 44);
        for image in images { assert!(limited_dir.join(image["member"].as_str().unwrap()).is_file()); }
        assert!(!limited_dir.join("before-2.png").exists());
        assert_eq!(limited_files.len(), 3);
        limited.write(&limited_dir, &mask, &mut limited_files, "测试", true, None).unwrap();
        let timeline: serde_json::Value = serde_json::from_slice(&fs::read(limited_dir.join("timeline.json")).unwrap()).unwrap();
        let event_images: Vec<_> = timeline["events"].as_array().unwrap().iter()
            .filter(|event| event["type"] == "preview_image").collect();
        assert_eq!(event_images.len(), 2);
        for event in event_images { assert!(limited_dir.join(event["member"].as_str().unwrap()).is_file()); }
        let mut no_images = Snapshot::capture(&host);
        no_images.preview = Some(frame(6, None));
        no_images.decisions = vec![snap.history[0].decision.get().unwrap().clone()];
        let mut text_only = vec![];
        assert_eq!(no_images.attach_images(&base, &mask, &mut text_only, false).unwrap(), 0);
        assert_eq!(text_only, vec![base.join("evidence.json"), base.join("decision-trace.json")]);
        let trace = fs::read_to_string(base.join("decision-trace.json")).unwrap();
        assert!(!trace.contains("hidden-value"));
        assert!(no_images.replay_guide().contains("帧 #42"));
        let mut fallback = Snapshot::capture(&host);
        fallback.preview = Some(frame(6, None));
        assert_eq!(fallback.attach_images(&base, &mask, &mut files, true).unwrap(), 1);
        assert_eq!(fallback.images[0]["decision_from_same_capture"], false);
        assert_eq!(fallback.images[0]["source"], "cached_preview");
        drop(host);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn prior_failure_export_respects_consent_and_does_not_pair_with_current_frame_number() {
        let base = std::env::temp_dir().join(format!("prior-failure-{}-{}", std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()));
        fs::create_dir_all(&base).unwrap();
        let host = BotHost::with_report_test_frame(base.clone(), None);
        let make = |value, task: &str| {
            let mut frame = LatestFrame::new(vec![value; 3], 1, 1, false, std::time::SystemTime::now());
            frame.feedback_role = Some("last_decision");
            frame.feedback_window_only = true;
            frame.decision.set(json!({"frame":42, "captured_at_ms":1000, "scenario":task,
                "secret":"hidden-value"}).to_string()).unwrap();
            Arc::new(frame)
        };
        let old = make(1, "intlstud");
        let now = make(2, "intlstudtrain");
        let mut snap = Snapshot::capture(&host);
        snap.session_generation = 8;
        snap.history = vec![now.clone()];
        snap.previous_failure = Some(PreviousFailure {
            generation:7, scenario:Some("intlstud".into()),
            stop_reason:Some("could not verify amount hidden-value".into()),
            last_error:None, saved_at:std::time::SystemTime::now(),
            frame:Some(old.clone()), frame_is_terminal:true,
            terminal_decision:old.decision.get().cloned(),
            recent_decisions:vec![old.decision.get().unwrap().clone()],
        });
        let mask = Redactor::new(&json!({"token":"hidden-value"}));
        let mut files = vec![];
        assert_eq!(snap.attach_images(&base, &mask, &mut files, false).unwrap(), 0);
        let read_evidence = || -> serde_json::Value {
            let text = fs::read_to_string(base.join("evidence.json")).unwrap();
            assert!(!text.contains("hidden-value"));
            serde_json::from_str(&text).unwrap()
        };
        let text_only = read_evidence();
        assert!(text_only["previous_failure"]["screenshot"].is_null());
        assert_eq!(text_only["previous_failure"]["terminal_decision"]["scenario"], "intlstud");
        assert!(!base.join("previous-failure.png").exists());
        assert!(!text_only["screenshot_log_pairing_verified"].as_bool().unwrap());

        files.clear();
        assert_eq!(snap.attach_images(&base, &mask, &mut files, true).unwrap(), 2);
        let pair = read_evidence();
        assert_eq!(pair["screenshot_pairing_status"], "complete");
        assert_eq!(pair["screenshot_paired_count"], 2);
        assert_eq!(pair["previous_failure"]["screenshot"]["frame"], 42);
        assert_eq!(pair["previous_failure"]["screenshot"]["session_generation"], 7);
        assert_eq!(pair["screenshots"][0]["frame"], 42);
        assert_eq!(pair["screenshots"][0]["session_generation"], 8);
        assert_eq!(pair["image_coverage"]["current"]["count"],1);
        assert_eq!(pair["image_coverage"]["current"]["terminal_count"],0);
        assert_eq!(pair["image_coverage"]["previous_failure"]["terminal_count"],1);
        assert_eq!(fs::read(base.join("previous-failure.png")).unwrap(), old.png().unwrap());
        assert_eq!(fs::read(base.join("screenshot.png")).unwrap(), now.png().unwrap());
        assert!(snap.replay_guide().contains("前次异常会话（独立于本次）"));
        snap.write(&base, &mask, &mut files, "普通反馈", true, None).unwrap();
        let timeline: serde_json::Value = serde_json::from_slice(&fs::read(base.join("timeline.json")).unwrap()).unwrap();
        assert_eq!(timeline["previous_failure"]["session_generation"], 7);
        let current_images: Vec<_> = timeline["events"].as_array().unwrap().iter()
            .filter(|e| e["type"] == "preview_image").collect();
        assert_eq!(current_images.len(),1);
        assert_eq!(current_images[0]["session_generation"], 8);
        // A prior paired screenshot plus an unpaired current preview is partial,
        // not a global verified label.
        snap.images.clear();
        snap.history.clear();
        snap.preview = Some(Arc::new(LatestFrame::new(vec![3; 3], 1, 1, false, std::time::SystemTime::now())));
        assert_eq!(snap.attach_images(&base, &mask, &mut files, true).unwrap(),2);
        let partial = read_evidence();
        assert_eq!(partial["screenshot_pairing_status"], "partial");
        assert_eq!(partial["screenshot_log_pairing_verified"], false);

        // The original incident had a previous screenshot and no current
        // screenshot. An all-images pairing label must not imply a current
        // terminal frame exists; and each advertised ZIP member must exist.
        let prior_only_dir = base.join("prior-only");
        fs::create_dir(&prior_only_dir).unwrap();
        let mut prior_only = Snapshot::capture(&host);
        prior_only.preview = None;
        prior_only.history.clear();
        prior_only.session_generation = 8;
        prior_only.previous_failure = snap.previous_failure.clone();
        prior_only.previous_failure.as_mut().unwrap().frame_is_terminal = false;
        let mut prior_files = Vec::new();
        assert_eq!(prior_only.attach_images(&prior_only_dir,&mask,&mut prior_files,true).unwrap(),1);
        let prior_evidence: serde_json::Value = serde_json::from_slice(&fs::read(prior_only_dir.join("evidence.json")).unwrap()).unwrap();
        assert!(prior_evidence["screenshot"].is_null());
        assert_eq!(prior_evidence["image_coverage"]["current"]["missing_reason"],"no_available_frame");
        assert_eq!(prior_evidence["image_coverage"]["previous_failure"]["terminal_count"],0);
        assert_eq!(prior_evidence["screenshot_log_pairing_verified"],false);
        assert_eq!(prior_evidence["screenshot_pairing_status"],"complete");
        assert!(prior_only_dir.join("previous-failure.png").is_file());
        assert!(!prior_only_dir.join("screenshot.png").exists());
        prior_only.write(&prior_only_dir,&mask,&mut prior_files,"普通反馈",true,None).unwrap();
        let prior_timeline: serde_json::Value = serde_json::from_slice(&fs::read(prior_only_dir.join("timeline.json")).unwrap()).unwrap();
        assert_eq!(prior_timeline["has_screenshot"],false);
        assert_eq!(prior_timeline["has_any_screenshot"],true);
        assert!(prior_only.replay_guide().contains("仅有前次异常会话截图"));

        drop(host);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn running_black_frame_keeps_ordered_evidence_and_hides_secrets() {
        let base = std::env::temp_dir().join(format!(
            "feedback-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&base).unwrap();
        let frame = LatestFrame::new(vec![0; 3], 1, 1, true, std::time::SystemTime::now());
        let host = BotHost::with_report_test_frame(base.clone(), Some(Arc::new(frame)));
        let mut snap = Snapshot::capture(&host);
        snap.status.running = true;
        snap.status.task_status.get_or_insert_with(Default::default).pressure_sources = Some([true, false, true]);
        snap.status.session_phase = "running";
        snap.status.last_error = Some("private-error fake-monitor-key".into());
        snap.resource_samples = vec![(0,5,100),(300,6,120),(600,5,110),(900,8,125),(1200,9,123),(1500,8,128)];
        snap.memory_samples = vec![(0, 124), (300, 126)];
        snap.logs = [
            "2026-12-12T22:00:03+08:00",
            "2026-12-12T14:00:01Z",
            "unknown",
        ]
        .into_iter()
        .map(|ts| LogEntry {
            ts: ts.into(),
            level: "warn".into(),
            module: Some("capture".into()),
            kind: None,
            action: None,
            session_id: None,
            match_id: None,
            message: "private-error fake-monitor-key".into(),
        })
        .collect();
        snap.status.started_at_ms = Some(DateTime::parse_from_rfc3339("2026-12-12T14:00:02Z").unwrap().timestamp_millis());
        snap.logs[0].message = "捕获已恢复：fake-monitor-key".into();
        snap.logs[1].message = "[识别恢复] 连续推理失败".into();
        let mut files = Vec::new();
        let redactor = Redactor::new(&json!({"token":"fake-monitor-key"}));
        let public = snap
            .write(
                &base,
                &redactor,
                &mut files,
                "普通诊断",
                false,
                Some("fake-monitor-key"),
            )
            .unwrap();
        assert!(public.contains("缓存预览为黑帧"));
        assert!(!public.contains("private-error"));
        for file in files {
            assert!(!fs::read_to_string(file)
                .unwrap()
                .contains("fake-monitor-key"));
        }
        let timeline: serde_json::Value =
            serde_json::from_slice(&fs::read(base.join("timeline.json")).unwrap()).unwrap();
        assert_eq!(timeline["thread_median_delta"], 3);
        assert_eq!(timeline["handle_median_delta"], 15);
        assert_eq!(timeline["worker_elapsed_sec_working_set_mb"], json!([[0,124],[300,126]]));
        assert_eq!(timeline["schedule_pressure"], json!({"cpu":true, "dml_yolo":false, "dml_ocr":true}));
        assert_eq!(timeline["recovery_events"], json!([[1000, "capture_ready"]]));
        let events = &timeline["events"];
        assert_eq!(events[0]["log"]["ts"], "2026-12-12T14:00:01Z");
        assert_eq!(events[1]["log"]["module"], "capture");
        assert!(events[2]["at_ms"].is_null());
        assert_eq!(timeline["preview"]["black"], true);
        let group = timeline["group_id"].as_str().unwrap();
        assert_eq!(group.len(), 12);
        assert!(public.contains(group));
        assert!(timeline["last_change_frame"].is_null());
        assert_eq!(timeline["navigation_summary"]["events"], 0);
        assert_eq!(timeline["has_screenshot"], false);
        assert!(timeline["parking_mode"].is_string());
        assert!(timeline["desktop_smooth_mode"].is_boolean());
        let guide = fs::read_to_string(base.join("00-start-here.txt")).unwrap();
        assert!(guide.contains("当前页面："));
        assert!(guide.contains("最后动作："));
        assert!(guide.contains("卡点概况："));
        assert!(guide.contains("运行配置：停靠"));
        assert!(guide.contains("首个异常分歧帧："));
        assert!(!base.join("screenshot.png").exists());
        drop(host);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn self_process_counts_are_nonzero() {
        let (threads, handles) = process_counts().unwrap();
        assert!(threads > 0 && handles > 0);
    }

    #[test]
    fn memory_trend_ignores_spikes_and_restarts() {
        let mut points = [(0,20), (300,100), (600,21), (900,23), (1200,24), (1500,300)];
        assert_eq!(working_set_delta(&points), Some(3));
        assert_eq!(working_set_delta(&points[..5]), None);
        points[3].0 = 0;
        assert_eq!(working_set_delta(&points), None);
    }

    #[test]
    fn image_budget_preserves_room_for_text_and_rejects_overflow() {
        let mut used = 0;
        assert!(spend_image_budget(&mut used, MAX_FEEDBACK_IMAGE_BYTES - 2, MAX_FEEDBACK_IMAGE_BYTES));
        assert!(!spend_image_budget(&mut used, 3, MAX_FEEDBACK_IMAGE_BYTES));
        assert!(!spend_image_budget(&mut used, u64::MAX, MAX_FEEDBACK_IMAGE_BYTES));
        assert!(spend_image_budget(&mut used, 2, MAX_FEEDBACK_IMAGE_BYTES));
        assert!(!spend_image_budget(&mut used, 1, MAX_FEEDBACK_IMAGE_BYTES));
    }

    #[test]
    fn release_evidence_is_not_hardware_confirmation() {
        let report = input_summary(&json!({"pad_health":{"writer_released":true,"dll_read_seq":[12,12]}}));
        assert!(report.contains("12 / 12") && report.contains("尚未核验"));
        let missing = input_summary(&json!({"pad_health":{"writer_released":false,"dll_read_seq":[12,0]}}));
        assert!(missing.contains("12 / 未知") && missing.contains("未能确认"));
        assert_eq!(input_summary(&json!({})), "无按键采样");
    }

    #[test]
    fn diagnostic_decision_uses_only_known_labels() {
        let report = input_summary(&json!({"decision":{"code":"black_frame","consecutive":5,"detail":"private"}}));
        assert!(report.contains("连续 5 帧") && report.contains("黑帧") && !report.contains("private"));
        assert_eq!(input_summary(&json!({"decision":{"code":"other","consecutive":20}})), "无按键采样");
    }

    #[test]
    fn pending_input_is_not_a_failed_read_or_transition() {
        let summary = input_summary(&json!({"recent_inputs": [
            {"submitted":true,"accepted":true,"frame":8,"game_read":null,"page_before":"A","page_after":""},
            {"submitted":true,"accepted":true,"frame":9,"game_read":true,"page_before":"A","page_after":"B","observed_frame":10}
        ]}));
        assert!(summary.contains("读取状态未知 1 次，已读且首帧同页 0 次"));
        assert!(summary.contains("提交成功 2 次，确认代理读取 1 次，后续页面变化 1 次"));
    }

    #[test]
    fn diagnostic_input_summary_rejects_unconfirmed_unknown_and_stale_page_changes() {
        let report = input_counts(&json!({"recent_inputs":[
            {"submitted":true,"accepted":false,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"B"},
            {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"加载中"},
            {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":10,"page_before":"A","page_after":"B"},
            {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":20,"page_before":"A","page_after":"B"},
            {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"B"},
            {"submitted":false,"accepted":false,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"B"}
        ]}));
        assert!(report.contains("提交成功 4 次，确认代理读取 4 次，后续页面变化 1 次"));
        assert!(report.contains("提交回执未确认 1 次"));
        assert!(report.contains("不代表业务操作成功"));
    }

    #[test]
    fn historical_window_fault_and_four_blocked_restarts_are_separated() {
        let logs = [
            ("00","info","=== 会话开始：场景 intl ==="),
            ("01","info","游戏窗口已停靠到屏幕外"),
            ("02","error","用户激活游戏窗口：停靠恢复未核实，已保留恢复记录，停止挂机"),
            ("03","warn","停止挂机：用户激活游戏窗口：停靠恢复未核实"),
            ("04","info","已核验原游戏窗口恢复"),
            ("05","warn","=== 会话结束：原因=游戏窗口不可用 ==="),
            ("06","info","=== 会话开始：场景 intl ==="),
            ("07","error","存在尚未核实的停靠恢复记录，请先恢复游戏窗口再开始挂机"),
            ("07","warn","停止挂机：存在尚未核实的停靠恢复记录，请先恢复游戏窗口再开始挂机"),
            ("08","warn","=== 会话结束：原因=游戏窗口不可用 ==="),
            ("09","error","[窗口恢复] 启动拦截：记录清理未核实"),
            ("10","error","[窗口恢复] 启动拦截：记录清理未核实"),
            ("11","error","[窗口恢复] 启动拦截：记录清理未核实"),
        ].into_iter().rev().map(|(sec,level,message)| LogEntry{ts:format!("2026-12-30T07:52:{sec}+08:00"),
            level:level.into(),module:None, kind:None, action:None, session_id:None, match_id:None, message:message.into()})
          .collect::<Vec<_>>();
        let history = window_recovery_history(&logs);
        assert_eq!(history["blocked_start_count"],4);
        assert_eq!(history["blocked_after_first_failure_count"],4);
        assert_eq!(history["first_observed_failure"]["kind"],"parking_restore_failed");
        let events = history["events"].as_array().unwrap();
        assert_eq!(events[2]["kind"],"original_window_restore_result");
        assert_ne!(events[1]["session_start_at_ms"],events[3]["session_start_at_ms"]);
        assert!(events[4]["session_start_at_ms"].is_null(),"early admission gate may precede a session marker");
    }

    #[test]
    fn window_history_does_not_count_non_starting_messages_as_attempts() {
        let msg = "[窗口恢复] 启动拦截：记录清理未核实";
        let logs = [
            ("info", None),
            ("warn", None),
            ("error", Some("stop")),
            ("error", Some("start_refused")),
            ("error", None),
        ].into_iter().enumerate().map(|(i, (level, action))| LogEntry {
            ts: format!("2026-12-30T07:52:0{i}+08:00"),
            level: level.into(), module: None, kind: None,
            action: action.map(str::to_string), session_id: None,
            match_id: None, message: msg.into(),
        }).collect::<Vec<_>>();
        let history = window_recovery_history(&logs);
        assert_eq!(history["blocked_start_count"], 2);
        assert_eq!(history["blocked_after_first_failure_count"], 0);
        assert!(history["first_observed_failure"].is_null());
    }

}
