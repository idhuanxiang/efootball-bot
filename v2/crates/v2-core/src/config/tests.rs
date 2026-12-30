    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::SystemTime;

    #[test]
    fn fresh_profile_uses_installed_task_preferences_without_changing_existing_files() {
        let dir = temp_dir("fresh-task-defaults");
        let path = dir.join("config.json");
        let cfg = AppConfig::load_from(&path, false).unwrap();
        assert!(!path.exists());
        assert!(cfg.my_league.buy_exp_boost);
        assert_eq!(cfg.my_league.exp_boost_level, "4x");
        assert_eq!(cfg.my_league.difficulty, "传奇");
        assert_eq!(cfg.my_league.key_match_difficulty, "超级球星");
        assert_eq!(cfg.weekly.event_level, "传奇");
        assert_eq!(cfg.ai_ladder.stop_after_matches, 0);
        assert_eq!(cfg.stud_training.buy_enabled, Some(true));
        assert_eq!(cfg.stud_training.train_enabled, Some(true));
        assert_eq!(cfg.stud_training.buy_goalkeeper_count, 0);
        assert_eq!(cfg.stud_training.buy_outfield_count, 1);
        assert!(cfg.stud_training.skill_card_all);
        assert!(!cfg.steam_rotation_enabled && !cfg.task_queue_enabled);
        assert_eq!(cfg.steam_rotation_tasks, ["intlweekly", "intl"]);
        assert!(cfg.steam_rotation_accounts.is_empty());
        assert_eq!(cfg.hotkey.resume_virtual_key, 84);
        assert_eq!(cfg.hotkey.resume_modifiers, 6);
        let old = r#"{"MyLeague":{"BuyExpBoost":false},"StudTraining":{"SkillCardCount":5}}"#;
        fs::write(&path, old).unwrap();
        let saved = AppConfig::load_from(&path, false).unwrap();
        assert!(!saved.my_league.buy_exp_boost && !saved.stud_training.skill_card_all);
        assert_eq!(saved.stud_training.skill_card_count, 5);
        assert_eq!(fs::read_to_string(&path).unwrap(), old);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retired_sidecar_keys_are_discarded_without_losing_in_process_settings() {
        let cfg = AppConfig::from_json(r#"{
            "CaptureMode": 1,
            "VisionSidecar": {
                "Enabled": true, "ExePath": "old-worker.exe", "Backend": "dxgi",
                "Fps": 90, "UseForCapture": true, "UseForYolo": true, "Verbose": true,
                "ModelsDir": "D:/custom-models", "Ep": "cpu", "FutureOption": {"Value": 7}
            }
        }"#).unwrap();
        assert_eq!(cfg.vision_runtime.models_dir, "D:/custom-models");
        assert_eq!(cfg.vision_runtime.ep, "cpu");
        assert_eq!(cfg.vision_runtime.ocr_ep, "auto");
        let saved = cfg.to_json_pretty().unwrap();
        let obj: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(obj["VisionSidecar"], serde_json::json!({
            "ModelsDir": "D:/custom-models", "Ep": "cpu", "OcrEp": "auto",
            "FutureOption": {"Value": 7}
        }));
        let reloaded = AppConfig::from_json(&saved).unwrap();
        assert_eq!(reloaded.vision_runtime, cfg.vision_runtime);
        assert_eq!(reloaded.capture_mode, cfg.capture_mode);
        assert_eq!(AppConfig::from_json(r#"{"VisionSidecar": null}"#).unwrap().vision_runtime,
                   VisionRuntimeConfig::default());
    }

    #[test]
    fn vision_runtime_round_trip_keeps_yolo_and_ocr_providers_independent() {
        let cfg = AppConfig::from_json(r#"{
            "VisionSidecar": {"Ep": "cpu", "OcrEp": "directml"}
        }"#).unwrap();
        assert_eq!(cfg.vision_runtime.ep, "cpu");
        assert_eq!(cfg.vision_runtime.ocr_ep, "directml");
        let saved = cfg.to_json_pretty().unwrap();
        let reloaded = AppConfig::from_json(&saved).unwrap();
        assert_eq!(reloaded.vision_runtime, cfg.vision_runtime);
    }


    #[test]
    fn daily_stats_migration_preserves_independent_writes() {
        let dir = temp_dir("daily-stats-v2");
        let legacy = dir.join("daily-stats.json");
        let current = daily_stats_path(&dir);
        migrate_daily_stats(&dir).unwrap();
        assert!(!current.exists());
        fs::write(&legacy, b"legacy").unwrap();
        migrate_daily_stats(&dir).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"legacy");
        fs::write(&current, b"v2 updated").unwrap();
        fs::write(&legacy, b"C# updated").unwrap();
        migrate_daily_stats(&dir).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"v2 updated");
        assert_eq!(fs::read(&legacy).unwrap(), b"C# updated");
        fs::remove_dir_all(dir).unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "v2-core-config-{}-{}-{}",
            std::process::id(),
            tag,
            nanos
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// 按 C# 默认值构造的真实 config.json 样本（枚举为数字、中文原样写出）。
    const SAMPLE_DEFAULT_JSON: &str = r#"{
  "SchemaVersion": 3,
  "Theme": "Obsidian",
  "OcrEngine": 2,
  "AutoLaunchGame": false,
  "CaptureMode": 1,
  "Timing": {
    "TapHoldMs": 130,
    "TapGapMs": 220,
    "DpadHoldMs": 140,
    "OcrIntervalMs": 900,
    "HumanJitterMs": 90,
    "IdleTapMinMs": 1000,
    "IdleTapMaxMs": 4000,
    "HumanPacingEnabled": true
  },
  "Inference": { "PreferredProvider": "Auto" },
  "VisionSidecar": { "ModelsDir": "", "Ep": "auto" },
  "Yolo": {
    "Enabled": true,
    "ScoreThreshold": 0.25,
    "NmsIou": 0.45,
    "ClassifyScore": 0.45
  },
  "OcrPerf": { "DetLimitSideLength": 0, "LineReread": false },
  "FrameDump": { "Enabled": false, "IntervalMs": 10000 },
  "Learning": {
    "CollectSuspicious": false,
    "ThrottleSeconds": 60,
    "MaxFramesPerDay": 4000
  },
  "AutoCloseWhenDone": false,
  "MinimizeToTrayOnDone": false,
  "PreviewIntervalMs": 50,
  "PreviewIntervalMigrated": true,
  "OcrEngineMigrated": true,
  "FileLogEnabled": true,
  "MaxLogFiles": 10,
  "LogRetentionDays": 7,
  "FileLogLevel": "Debug",
  "ShowRuntimeLog": true,
  "RuntimeLogFilter": "All",
  "HistoryLogFilter": "All",
  "Appearance": {
    "World": "Glass",
    "Backdrop": "Acrylic",
    "GlassTint": 50,
    "PageTransition": true,
    "MotionMode": 0,
    "RightPanelWidth": 0.0
  },
  "Hotkey": {
    "VirtualKey": 84,
    "IsMouse": false,
    "Modifiers": 2,
    "Enabled": true,
    "ResumeVirtualKey": 0,
    "ResumeIsMouse": false,
    "ResumeModifiers": 6
  },
  "Update": {
    "Repository": "",
    "PrimaryBaseUrl": "",
    "CheckOnStartup": true,
    "IncludePrerelease": false,
    "AutoDownloadInstall": false
  },
  "HidHide": { "HidePhysicalGamepad": true, "DisabledPadDevs": [] },
  "Pad": { "Backend": 1 },
  "MyLeague": {
    "BuyExpBoost": false,
    "ExpBoostLevel": "2x",
    "BuyCoachBoost": false,
    "BuyConditionBoost": false,
    "ConditionLevel": "普通+",
    "Difficulty": "新手",
    "AutoSwapMaxLevel": false,
    "AutoSwapEveryMatches": 5,
    "StopAfterMatches": 0,
    "StopAfterKeyMatches": 0,
    "OnlyKeyMatches": false,
    "SkipNormalMatchDelaySeconds": 60
  },
  "PostMatchActivity": { "AutoAdvanceWeeklyTasks": false },
  "Weekly": { "EventLevel": "传奇", "StopAfterMatches": 0, "AfterCompleteModule": "" },
  "AiLadder": { "StopAtDivision": 0, "StopAfterMatches": 0, "StopAtRating": 0 },
  "StudTraining": {
    "BuyGoalkeeperCount": 0,
    "BuyOutfieldCount": 1,
    "TrainGoalkeepers": false,
    "SkillCardCount": 0,
    "SkillCardAll": false
  },
  "GamePaths": { "IntlSettingsTool": "" },
  "BackgroundParking": { "Enabled": true, "WatchdogIntervalMs": 2500 },
  "Schedule": {
    "Enabled": false,
    "StartTime": "09:00",
    "EndTime": "23:30",
    "DailyCapHours": 6.0,
    "DriftMinutes": 20,
    "RestDayChancePercent": 0
  },
  "DryRun": false,
  "Notify": {
    "WebhookUrl": "",
    "OnStop": true,
    "OnError": true,
    "OnMatchDone": true,
    "OnMaxLevel": true,
    "OnWarnLog": true,
    "OnRunningSummary": false,
    "SummaryIntervalMinutes": 60,
    "DailySendLimit": 50,
    "MergeMinutes": 5,
    "InstanceName": "",
    "SystemNotifications": true
  },
  "Monitor": { "Enabled": false, "Port": 18321, "Token": "" },
  "Audio": { "MuteGame": true }
}"#;

    #[test]
    fn ladder_skip_is_opt_in_and_survives_save() {
        let mut cfg: AppConfig = serde_json::from_str(r#"{"AiLadder":{"StopAtDivision":4}}"#).unwrap();
        assert!(!cfg.ai_ladder.auto_skip_division);
        cfg.ai_ladder.auto_skip_division = true;
        let saved = serde_json::to_value(cfg).unwrap();
        assert_eq!(saved["AiLadder"]["AutoSkipDivision"], true);
        assert_eq!(saved["AiLadder"]["StopAtDivision"], 4);
    }

    #[test]
    fn key_difficulty_is_independent_and_optional() {
        let mut cfg = AppConfig::from_json(r#"{"MyLeague":{"Difficulty":"传奇"}}"#).unwrap();
        assert!(cfg.my_league.key_match_difficulty.is_empty());
        cfg.my_league.key_match_difficulty = "超级球星".into();
        let json = cfg.to_json_pretty().unwrap();
        assert!(json.contains("KeyMatchDifficulty"));
        let restored = AppConfig::from_json(&json).unwrap();
        assert_eq!(restored.my_league.difficulty, "传奇");
        assert_eq!(restored.my_league.key_match_difficulty, "超级球星");
    }

    #[test]
    fn default_round_trip() {
        let cfg = AppConfig::default();
        let json = cfg.to_json_pretty().unwrap();
        let back = AppConfig::from_json(&json).unwrap();
        assert_eq!(cfg, back);
        // 写盘格式：2 空格缩进、中文不转义、枚举是数字。
        assert!(json.contains("\"Theme\": \"Obsidian\""));
        assert!(json.contains("\"OcrEngine\": 5"));
        assert!(json.contains("\"ConditionLevel\": \"普通+\""));
        assert!(json.contains("\"EventLevel\": \"传奇\""));
        assert!(json.contains("\"Difficulty\": \"新手\""));
    }

    #[test]
    fn empty_json_is_default() {
        let cfg = AppConfig::from_json("{}").unwrap();
        // "{}" 里没有 SchemaVersion，C# 会先判为 v1 再升到当前版本；
        // 且缺少 PreviewIntervalMigrated / OcrTierMigrated 标记会触发一次性迁移，
        // 故两个标记为 true，其余全部等于默认。
        let expected = AppConfig {
            preview_interval_migrated: true,
            ocr_tier_migrated: true,
            ..AppConfig::default()
        };
        assert_eq!(cfg, expected);
    }

    #[test]
    fn realistic_sample_parses_to_default() {
        let cfg = AppConfig::from_json(SAMPLE_DEFAULT_JSON).unwrap();
        // 样本里 PreviewIntervalMigrated 已为 true（真实写盘文件总含该字段），
        // OcrTierMigrated 缺失则触发一次性迁移（档位已是 Small，只置标记），
        // 样本保留了历史引擎编号，V2 装配时统一使用 Rust OCR。
        let expected = AppConfig {
            ocr_engine: OcrEngineKind::SimdPaddle,
            preview_interval_migrated: true,
            ocr_tier_migrated: true,
            ..AppConfig::default()
        };
        assert_eq!(cfg, expected);
    }

    #[test]
    fn menu_input_pace_preserves_legacy_defaults_and_round_trips_stable() {
        let legacy = AppConfig::from_json(r#"{"Timing":{"TapGapMs":175}}"#).unwrap();
        assert_eq!(legacy.timing.menu_input_pace, MenuInputPace::Smooth);
        assert_eq!(legacy.timing.tap_gap_ms, 175);
        let stable = AppConfig::from_json(
            r#"{"Timing":{"MenuInputPace":"Stable","TapGapMs":175}}"#,
        ).unwrap();
        let saved = serde_json::to_string(&stable).unwrap();
        let reloaded = AppConfig::from_json(&saved).unwrap();
        assert_eq!(reloaded.timing.menu_input_pace, MenuInputPace::Stable);
        assert_eq!(reloaded.timing.tap_gap_ms, 175);
    }

    #[test]
    fn idle_tap_mode_defaults_smart_and_roundtrips_custom() {
        let legacy = AppConfig::from_json(r#"{"Timing":{"TapGapMs":175}}"#).unwrap();
        assert_eq!(legacy.timing.idle_tap_mode, IdleTapMode::Smart);
        let custom = AppConfig::from_json(
            r#"{"Timing":{"IdleTapMode":"Custom","IdleTapMinMs":1500,"IdleTapMaxMs":3500}}"#,
        )
        .unwrap();
        assert_eq!(custom.timing.idle_tap_mode, IdleTapMode::Custom);
        let saved = serde_json::to_string(&custom).unwrap();
        let reloaded = AppConfig::from_json(&saved).unwrap();
        assert_eq!(reloaded.timing.idle_tap_mode, IdleTapMode::Custom);
        assert_eq!(reloaded.timing.idle_tap_min_ms, 1500);
        assert_eq!(reloaded.timing.idle_tap_max_ms, 3500);
    }

    #[test]
    fn partial_json_fills_defaults_and_null_sections() {
        let cfg = AppConfig::from_json(
            r#"{"Theme": "Sky", "Timing": null, "Yolo": {"ScoreThreshold": 0.5},
                "HidHide": {"DisabledPadDevs": null}}"#,
        )
        .unwrap();
        assert_eq!(cfg.theme, "Sky");
        assert_eq!(cfg.timing, TimingConfig::default());
        assert_eq!(cfg.yolo.score_threshold, 0.5);
        assert!(cfg.yolo.enabled);
        assert!(cfg.hid_hide.disabled_pad_devs.is_empty());
        assert_eq!(cfg.capture_mode, CaptureMode::Wgc);
        assert_eq!(cfg.schema_version, CURRENT_SCHEMA_VERSION);
    }

    /// 任务 8：主题两种写法往返——中文旧名读入归一化为规范英文名，写出后
    /// 再读一致；英文规范名与未知取值原样往返，不丢数据。
    #[test]
    fn theme_names_normalize_and_round_trip() {
        // 六个中文旧名 → 规范英文名。
        for (zh, en) in [
            ("黑曜极夜", "Obsidian"),
            ("霜银流光", "Silver"),
            ("玄夜幻紫", "Violet"),
            ("翡翠绿茵", "Emerald"),
            ("绯焰流火", "Crimson"),
            ("天蓝晴空", "Sky"),
        ] {
            let cfg = AppConfig::from_json(&format!(r#"{{"Theme": "{zh}"}}"#)).unwrap();
            assert_eq!(cfg.theme, en, "中文旧名 {zh} 应归一化为 {en}");
            // 写出是规范英文名，再读一致。
            let json = cfg.to_json_pretty().unwrap();
            assert!(json.contains(&format!("\"Theme\": \"{en}\"")));
            let back = AppConfig::from_json(&json).unwrap();
            assert_eq!(back.theme, en);
        }
        // 英文规范名原样往返。
        for en in ["Obsidian", "Silver", "Violet", "Emerald", "Crimson", "Sky"] {
            let cfg = AppConfig::from_json(&format!(r#"{{"Theme": "{en}"}}"#)).unwrap();
            assert_eq!(cfg.theme, en);
            let back = AppConfig::from_json(&cfg.to_json_pretty().unwrap()).unwrap();
            assert_eq!(back.theme, en);
        }
        // 未知取值原样保留，不丢数据。
        let cfg = AppConfig::from_json(r#"{"Theme": "MyCustomTheme"}"#).unwrap();
        assert_eq!(cfg.theme, "MyCustomTheme");
        let back = AppConfig::from_json(&cfg.to_json_pretty().unwrap()).unwrap();
        assert_eq!(back.theme, "MyCustomTheme");
    }

    #[test]
    fn unknown_fields_preserved_round_trip() {
        let text = r#"{
            "Theme": "Sky",
            "FutureFeature": {"x": 1, "name": "zzz"},
            "Timing": {"TapHoldMs": 150, "Bogus": 123},
            "OcrEngine": 2
        }"#;
        let cfg = AppConfig::from_json(text).unwrap();
        assert_eq!(cfg.timing.tap_hold_ms, 150);
        let json = cfg.to_json_pretty().unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["FutureFeature"]["x"], 1);
        assert_eq!(v["FutureFeature"]["name"], "zzz");
        assert_eq!(v["Timing"]["Bogus"], 123);
        // 再解析一次，仍在。
        let back = AppConfig::from_json(&json).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn unknown_enum_value_round_trips() {
        let cfg = AppConfig::from_json(r#"{"OcrEngine": 99, "Pad": {"Backend": 7}}"#).unwrap();
        // Pad.Backend 7 在加载时被 Normalize 归到 Vigem；OcrEngine 99 保留。
        assert_eq!(cfg.ocr_engine, OcrEngineKind::Unknown(99));
        assert_eq!(cfg.pad.backend, PadBackendKind::Viiper);
        let json = cfg.to_json_pretty().unwrap();
        assert!(json.contains("\"OcrEngine\": 99"));
        assert!(json.contains("\"Backend\": 0"));
    }

    #[test]
    fn migration_v1_full() {
        // 隐式 v1：无 SchemaVersion / PreviewIntervalMigrated / OcrEngineMigrated /
        // MotionMode；旧默认 300ms、RapidV6、1~10s、PageTransition=false、HidHide=false。
        let text = r#"{
            "Theme": "Obsidian",
            "OcrEngine": 0,
            "PreviewIntervalMs": 300,
            "Timing": {"IdleTapMinMs": 1000, "IdleTapMaxMs": 10000},
            "Appearance": {"PageTransition": false},
            "HidHide": {"HidePhysicalGamepad": false}
        }"#;
        let cfg = AppConfig::from_json(text).unwrap();
        assert_eq!(cfg.schema_version, 3);
        assert_eq!(cfg.preview_interval_ms, 50);
        assert!(cfg.preview_interval_migrated);
        assert_eq!(cfg.ocr_engine, OcrEngineKind::RustOcr);
        assert!(cfg.ocr_engine_migrated);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOff);
        assert_eq!(cfg.timing.idle_tap_min_ms, 1000);
        assert_eq!(cfg.timing.idle_tap_max_ms, 4000);
        assert!(cfg.hid_hide.hide_physical_gamepad);
    }

    #[test]
    fn migration_keeps_user_values() {
        // 用户手改过的值一律不动；已含迁移标记的字段不再二次迁移。
        let text = r#"{
            "SchemaVersion": 1,
            "PreviewIntervalMs": 100,
            "PreviewIntervalMigrated": true,
            "OcrEngine": 0,
            "OcrEngineMigrated": true,
            "Timing": {"IdleTapMinMs": 2000, "IdleTapMaxMs": 8000},
            "Appearance": {"PageTransition": false, "MotionMode": 1}
        }"#;
        let cfg = AppConfig::from_json(text).unwrap();
        assert_eq!(cfg.schema_version, 3);
        assert_eq!(cfg.preview_interval_ms, 100);
        assert_eq!(cfg.ocr_engine, OcrEngineKind::RapidV6);
        assert_eq!(cfg.timing.idle_tap_min_ms, 2000);
        assert_eq!(cfg.timing.idle_tap_max_ms, 8000);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOn);
    }

    #[test]
    fn migration_keys_are_read_only_at_their_expected_json_level() {
        let raw = r#"{
            "SchemaVersion":3, "PreviewIntervalMs":300,
            "Appearance":{"PageTransition":false},
            "Extension":{"PreviewIntervalMigrated":true,"MotionMode":0}
        }"#;
        let (cfg, needs_save) = AppConfig::from_json_with_migration(raw).unwrap();
        assert!(needs_save);
        assert_eq!(cfg.preview_interval_ms, 50);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOff);

        let raw = r#"{
            "SchemaVersion":3, "PreviewIntervalMs":300,
            "PreviewIntervalMigrated":true, "OcrEngineMigrated":true,
            "OcrTierMigrated":true, "Appearance":{"PageTransition":false,"MotionMode":1}
        }"#;
        let (cfg, needs_save) = AppConfig::from_json_with_migration(raw).unwrap();
        assert!(!needs_save);
        assert_eq!(cfg.preview_interval_ms, 300);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOn);
    }

    #[test]
    fn migration_v3_config_untouched() {
        // 已是 v3 且含全部标记：300ms 也不再动（C# 同样只看标记是否存在）。
        let cfg = AppConfig::from_json(
            r#"{"SchemaVersion": 3, "PreviewIntervalMs": 300, "PreviewIntervalMigrated": true,
                "OcrEngine": 0, "OcrEngineMigrated": true,
                "Timing": {"IdleTapMinMs": 1000, "IdleTapMaxMs": 10000},
                "HidHide": {"HidePhysicalGamepad": false}}"#,
        )
        .unwrap();
        assert_eq!(cfg.preview_interval_ms, 300);
        assert_eq!(cfg.ocr_engine, OcrEngineKind::RapidV6);
        assert_eq!(cfg.timing.idle_tap_max_ms, 10000);
        assert!(!cfg.hid_hide.hide_physical_gamepad);
    }

    #[test]
    fn duplicate_keys_currently_error_unlike_csharp_last_wins() {
        // 已知差异（C19，未修）：C# System.Text.Json 对重复键取最后一个值；
        // serde derive 遇到重复已知字段直接报错，文件会被改名 .bad。
        // 要 last-wins 需给全部 24 个配置段手写 Deserialize，改动过大，暂不修。
        let err = AppConfig::from_json(r#"{"Theme": "Sky", "Theme": "Violet"}"#).unwrap_err();
        assert!(err.to_string().contains("duplicate field"));
    }

    #[test]
    fn top_level_null_is_default_config() {
        // C# Deserialize<AppConfig> ?? new AppConfig()。
        let cfg = AppConfig::from_json("null").unwrap();
        assert_eq!(cfg, AppConfig::default());
        let cfg = AppConfig::from_json("  null  \n").unwrap();
        assert_eq!(cfg, AppConfig::default());
    }

    #[test]
    fn try_parse_seconds_accepts_surrounding_whitespace() {
        // C# double.TryParse 默认接受首尾空白。
        assert_eq!(
            TimingConfig::try_parse_seconds(" 1 ", "\t4\n"),
            Ok((1000, 4000))
        );
    }

    #[test]
    fn bom_config_loads_instead_of_going_bad() {
        let dir = temp_dir("bom");
        let path = dir.join("config.json");
        // UTF-8 BOM（Windows 记事本默认）：不得改名 .bad 跑默认。
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"SchemaVersion": 3, "Theme": "Sky"}"#);
        fs::write(&path, &bytes).unwrap();
        let cfg = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg.theme, "Sky");
        assert!(path.exists());
        assert!(!PathBuf::from(format!("{}.bad", path.display())).exists());

        // UTF-16 LE BOM：转码后解析。
        let text = r#"{"SchemaVersion": 3, "Theme": "Violet"}"#;
        let mut bytes16 = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes16.extend_from_slice(&u.to_le_bytes());
        }
        fs::write(&path, &bytes16).unwrap();
        let cfg = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg.theme, "Violet");
        assert!(!PathBuf::from(format!("{}.bad", path.display())).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn schema_v2_with_all_markers_still_writes_back_v3() {
        // C# AppConfig.cs:928：upgraded 分支——SchemaVersion:2 但四个标记齐全，
        // 也要回写升到 3；只看标记会漏掉，磁盘版本号永久滞后。
        let dir = temp_dir("schemav2");
        let path = dir.join("config.json");
        fs::write(
            &path,
            r#"{"SchemaVersion": 2, "PreviewIntervalMigrated": true,
                "OcrEngineMigrated": true, "Appearance": {"MotionMode": 0}}"#,
        )
        .unwrap();
        let cfg = AppConfig::load_from(&path, true).unwrap();
        assert_eq!(cfg.schema_version, 3);
        let on_disk = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(on_disk.schema_version, 3);
        let _ = fs::remove_dir_all(&dir);
    }

    /// 只在 Linux 上跑：这个用例靠 `/proc` 不可写来制造 IO 错误。Windows 上
    /// `/proc` 会被当成当前盘的 `\proc` 目录**真的建出来**（C:\proc 污染），
    /// 而且建目录能成功，`unwrap_err()` 直接 panic——本机跑一直是红。
    /// Windows 侧的“写盘失败不误判为腐蚀”由 `save_to` 的 temp+rename 覆盖。
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn update_on_disk_io_error_is_not_corrupt() {
        // /proc 不可写：load 读不到文件 → 默认配置；save 建目录失败 → IO 错误，
        // 必须报 Io 而不是 CorruptConfig。
        let path = PathBuf::from(format!(
            "/proc/v2-core-io-err-{}/config.json",
            std::process::id()
        ));
        let err = AppConfig::update_on_disk(&path, |c| c.theme = "Sky".to_string()).unwrap_err();
        assert!(
            matches!(err, ConfigError::Io(_)),
            "应为 IO 错误，实际: {err:?}"
        );
    }

    #[test]
    fn try_parse_seconds_cases() {
        assert_eq!(TimingConfig::try_parse_seconds("1", "4"), Ok((1000, 4000)));
        assert_eq!(
            TimingConfig::try_parse_seconds("0.2", "30"),
            Ok((200, 30000))
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("0.1", "4"),
            Err("最小不能小于 0.2 秒")
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("1", "31"),
            Err("最大不能大于 30 秒")
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("5", "2"),
            Err("最小不能大于最大")
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("abc", "4"),
            Err("请输入有效数字")
        );
        // round-half-to-even：2.5005s -> 2500.5ms -> 2500（偶数），与 C# Math.Round 一致。
        assert_eq!(
            TimingConfig::try_parse_seconds("2.5005", "4"),
            Ok((2500, 4000))
        );
    }

    #[test]
    fn hotkey_display_strings() {
        assert_eq!(HotkeyConfig::spec_display(0x54, 2, false), "Ctrl+T");
        assert_eq!(
            HotkeyConfig::spec_display(0x52, 2 | 4, false),
            "Ctrl+Shift+R"
        );
        assert_eq!(HotkeyConfig::spec_display(1, 0, true), "鼠标左键");
        assert_eq!(HotkeyConfig::spec_display(0x70, 0, false), "F1");
        assert_eq!(HotkeyConfig::spec_display(0x20, 8, false), "Win+空格");
        assert_eq!(HotkeyConfig::spec_display(0xAB, 0, false), "0xAB");
        assert_eq!(HotkeyConfig::default().display_string(), "Ctrl+T");
    }

    #[test]
    fn ocr_tier_default_small_and_one_time_migration() {
        // 默认 Tiny；缺字段的配置同样补 Tiny。
        assert_eq!(AppConfig::default().ocr_tier, OcrModelTier::Tiny);
        assert!(!AppConfig::default().ocr_tier_migrated);
        let cfg = AppConfig::from_json(r#"{"OcrTier": 1}"#).unwrap();
        assert_eq!(cfg.ocr_tier, OcrModelTier::Small);

        // 旧配置：OcrTier=0 保持 Tiny，同时置位 OcrTierMigrated 标记。
        let cfg = AppConfig::from_json(r#"{"OcrTier": 0}"#).unwrap();
        assert_eq!(cfg.ocr_tier, OcrModelTier::Tiny);
        assert!(cfg.ocr_tier_migrated);
        let cfg = AppConfig::from_json(r#"{"OcrTier": 0, "OcrTierMigrated": true}"#).unwrap();
        assert_eq!(cfg.ocr_tier, OcrModelTier::Tiny);
        assert!(cfg.ocr_tier_migrated);

        // 显式 Small / Tiny 写盘再读回不变（JSON 形状与 C# 一致：0=Tiny, 1=Small）。
        let cfg = AppConfig {
            ocr_tier: OcrModelTier::Small,
            ocr_tier_migrated: true,
            ..AppConfig::default()
        };
        let json = cfg.to_json_pretty().unwrap();
        assert!(json.contains("\"OcrTier\": 1"));
        let back = AppConfig::from_json(&json).unwrap();
        assert_eq!(back.ocr_tier, OcrModelTier::Small);
    }

    #[test]
    fn appearance_animations_gate() {
        let mut a = AppearanceConfig::default();
        assert!(a.animations_enabled(false));
        assert!(!a.animations_enabled(true));
        a.motion_mode = MotionPreference::ForceOff;
        assert!(!a.animations_enabled(false));
        a.motion_mode = MotionPreference::ForceOn;
        assert!(a.animations_enabled(true));
        // 保存时回写 PageTransition 镜像（MainWindow.Settings.cs:500）。
        a.motion_mode = MotionPreference::ForceOff;
        a.refresh_page_transition_mirror(false);
        assert!(!a.page_transition);
    }

    #[test]
    fn ocr_perf_any_enabled() {
        assert!(!OcrPerfConfig::default().any_enabled());
        assert!(OcrPerfConfig::default().prefer_int8);
        let p = OcrPerfConfig {
            line_reread: true,
            ..OcrPerfConfig::default()
        };
        assert!(p.any_enabled());
        // int8 关掉也算一项非默认（设置页“仅显示已修改”要能看到它）。
        let p = OcrPerfConfig {
            prefer_int8: false,
            ..OcrPerfConfig::default()
        };
        assert!(p.any_enabled());
        // 旧配置文件里没有 PreferInt8 时按默认 true 补（与 C# 默认一致），
        // 显式 false 写盘再读回不变。
        let cfg = AppConfig::from_json(r#"{"OcrPerf": {"DetLimitSideLength": 0}}"#).unwrap();
        assert!(cfg.ocr_perf.prefer_int8);
        let cfg = AppConfig::from_json(r#"{"OcrPerf": {"PreferInt8": false, "DesktopSmoothMode": true}}"#).unwrap();
        assert!(!cfg.ocr_perf.prefer_int8);
        assert!(cfg.ocr_perf.desktop_smooth_mode);
        assert!(cfg.ocr_perf.any_enabled());
    }

    #[test]
    fn file_round_trip_and_migration_save() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("config.json");

        // 缺失文件 → 默认。
        let cfg = AppConfig::load_from(&path, true).unwrap();
        assert_eq!(cfg, AppConfig::new_profile());

        // 写盘再读回，完全相等（含未知字段）。
        let mut cfg = AppConfig {
            theme: "Sky".to_string(),
            ..AppConfig::default()
        };
        cfg.extra
            .insert("FutureFeature".to_string(), serde_json::json!({"x": 1}));
        cfg.save_to(&path).unwrap();
        // 原子写盘不应残留 .tmp 文件。
        assert!(!fs::read_dir(&dir).unwrap().any(|e| e
            .map(|e| e.path().extension().is_some_and(|x| x == "tmp"))
            .unwrap_or(false)));
        let back = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg, back);

        // v1 文件 + save_on_upgrade=true → 读时迁移并回写，文件本身也被升级。
        let v1_path = dir.join("v1.json");
        fs::write(
            &v1_path,
            r#"{"OcrEngine": 0, "PreviewIntervalMs": 300, "Timing": {"IdleTapMaxMs": 10000}}"#,
        )
        .unwrap();
        let migrated = AppConfig::load_from(&v1_path, true).unwrap();
        assert_eq!(migrated.schema_version, 3);
        assert_eq!(migrated.preview_interval_ms, 50);
        let on_disk = AppConfig::load_from(&v1_path, false).unwrap();
        assert_eq!(on_disk, migrated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_renamed_to_bad() {
        let dir = temp_dir("corrupt");
        let path = dir.join("config.json");
        fs::write(&path, "{ not json").unwrap();
        let err = AppConfig::load_from(&path, false).unwrap_err();
        assert_eq!(err.path, path);
        assert!(!path.exists());
        assert!(PathBuf::from(format!("{}.bad", path.display())).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_failed_config_refuses_save() {
        let dir = temp_dir("loadfailed");
        let path = dir.join("config.json");
        fs::write(&path, "sentinel").unwrap();
        let cfg = AppConfig {
            load_failed: true,
            ..AppConfig::default()
        };
        cfg.save_to(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "sentinel");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_on_disk_and_preserve_cross_process_fields() {
        let dir = temp_dir("update");
        let path = dir.join("config.json");
        AppConfig::default().save_to(&path).unwrap();

        AppConfig::update_on_disk(&path, |c| c.theme = "Violet".to_string()).unwrap();
        let cfg = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg.theme, "Violet");

        // 磁盘上的 DisabledPadDevs / GamePaths 在 SavePreserving 时不被内存旧值覆盖。
        let mut disk = AppConfig::load_from(&path, false).unwrap();
        disk.hid_hide.disabled_pad_devs = vec!["DEV\\X".to_string()];
        disk.game_paths.intl_settings_tool = "C:\\game\\Settings.exe".to_string();
        disk.save_to(&path).unwrap();
        let mut stale = AppConfig::load_from(&path, false).unwrap();
        stale.hid_hide.disabled_pad_devs = vec![];
        stale.game_paths.intl_settings_tool = String::new();
        stale.save_preserving_cross_process_fields(&path).unwrap();
        let back = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(back.hid_hide.disabled_pad_devs, vec!["DEV\\X".to_string()]);
        assert_eq!(back.game_paths.intl_settings_tool, "C:\\game\\Settings.exe");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_helpers() {
        assert_eq!(sanitize_profile("A B!@#"), "AB");
        assert_eq!(sanitize_profile("a-b_c9"), "a-b_c9");
        assert_eq!(sanitize_profile("x".repeat(30).as_str()).len(), 24);
        // 注意：Path::join 用的是本机分隔符；这里用 POSIX 路径断言拼接逻辑，
        // Windows 上同一函数会拼出 `...\data\profile-A`。
        let exe = Path::new("/opt/bot");
        assert_eq!(data_dir(exe, ""), PathBuf::from("/opt/bot/data"));
        assert_eq!(data_dir(exe, "A"), PathBuf::from("/opt/bot/data/profile-A"));
        assert_eq!(
            config_path(&data_dir(exe, "")),
            PathBuf::from("/opt/bot/data/config.json")
        );
        assert_eq!(
            daily_stats_path(&data_dir(exe, "")),
            PathBuf::from("/opt/bot/data/daily-stats-v2.json")
        );
    }

    #[test]
    fn prevent_sleep_defaults_false_and_roundtrips() {
        let cfg = AppConfig::default();
        assert!(!cfg.prevent_sleep);
        let parsed: AppConfig = serde_json::from_str(r#"{"PreventSleep": true}"#).unwrap();
        assert!(parsed.prevent_sleep);
    }

    #[test]
    fn auto_window_config_defaults_and_roundtrips() {
        let cfg = AppConfig::default();
        assert!(cfg.auto_window_mode);
        assert_eq!(cfg.bot_window_resolution, "1280x720");
        assert!(cfg.restore_window_on_stop);

        let legacy: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(legacy.auto_window_mode);
        assert_eq!(legacy.bot_window_resolution, "1280x720");
        assert!(legacy.restore_window_on_stop);

        let parsed: AppConfig = serde_json::from_str(
            r#"{"AutoWindowMode": false, "BotWindowResolution": "1920x1080", "RestoreWindowOnStop": false}"#,
        )
        .unwrap();
        assert!(!parsed.auto_window_mode);
        assert_eq!(parsed.bot_window_resolution, "1920x1080");
        assert!(!parsed.restore_window_on_stop);
    }

    #[test]
    fn v45_and_v49_partial_legacy_json_migrates_and_roundtrips() {
        let legacy_json = r#"{
            "Timing": { "TapGapMs": 180 },
            "Pad": { "Backend": 1 },
            "Yolo": { "Enabled": true },
            "StudTraining": { "BuyOutfieldCount": 3 }
        }"#;
        let cfg = AppConfig::from_json(legacy_json).expect("legacy partial JSON must deserialize");
        let defaults = AppConfig::default();
        assert_eq!(cfg.timing.tap_gap_ms, 180);
        assert_eq!(cfg.timing.tap_hold_ms, defaults.timing.tap_hold_ms);
        assert_eq!(cfg.pad.backend, PadBackendKind::XInputProxy);
        assert_eq!(cfg.stud_training.buy_outfield_count, 3);
        assert_eq!(cfg.stud_training.buy_goalkeeper_count, defaults.stud_training.buy_goalkeeper_count);
        assert_eq!(cfg.ocr_tier, defaults.ocr_tier);
        assert_eq!(cfg.capture_mode, defaults.capture_mode);
        assert!(cfg.auto_window_mode);

        let reserialized = serde_json::to_string(&cfg).expect("roundtrip serialize");
        let reparsed = AppConfig::from_json(&reserialized).expect("roundtrip deserialize");
        assert_eq!(reparsed.timing.tap_gap_ms, 180);
        assert_eq!(reparsed.stud_training.buy_outfield_count, 3);
        assert_eq!(reparsed.ocr_tier, defaults.ocr_tier);
    }
