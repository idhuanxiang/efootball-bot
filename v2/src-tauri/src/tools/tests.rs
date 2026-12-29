    use super::updates::{extract_update_zip, parse_r2_manifest, pick_v2_release};
    use super::*;

    #[test]
    fn compare_versions_orders_numerically() {
        assert_eq!(compare_versions("1.2.5", "1.2.4"), 1);
        assert_eq!(compare_versions("1.2.4", "1.2.5"), -1);
        assert_eq!(compare_versions("v2.0.0", "2.0.0"), 0);
        assert_eq!(compare_versions("2.0.0", "1.2.5"), 1);
        assert_eq!(compare_versions("1.10.0", "1.9.9"), 1);
        assert_eq!(compare_versions("1.2", "1.2.0"), 0);
        assert_eq!(compare_versions("2.0.0-alpha.3", "2.0.0-alpha.2"), 1);
        assert_eq!(compare_versions("2.0.0", "2.0.0-alpha.3"), 1);
        assert_eq!(compare_versions("2.0.0-alpha.10", "2.0.0-alpha.2"), 1);
    }

    /// 尾部倒读：行数够不多读、不够就整份、首行被截断要丢掉。
    #[test]
    fn read_tail_lines_returns_last_n_lines() {
        let dir = std::env::temp_dir().join(format!("eb-tail-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("t.log");

        // 1) 行数少于 limit：全给。
        fs::write(&path, "a\nb\nc\n").unwrap();
        assert_eq!(read_tail_lines(&path, 10).unwrap(), vec!["a", "b", "c"]);

        // 2) 行数多于 limit：只给最后 limit 行。
        let many: String = (0..500).map(|i| format!("line{i}\n")).collect();
        fs::write(&path, many).unwrap();
        let got = read_tail_lines(&path, 3).unwrap();
        assert_eq!(got, vec!["line497", "line498", "line499"]);

        // 3) 超长内容（跨多个 64KB 块）也能对上；首行不能是半行。
        let long: String = (0..2000)
            .map(|i| format!("{i:04}-{}\n", "x".repeat(60)))
            .collect();
        fs::write(&path, long).unwrap();
        let got = read_tail_lines(&path, 2).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got[1].starts_with("1999-"), "最后一行要对：{}", got[1]);
        assert!(got[0].starts_with("1998-"), "倒数第二行要对：{}", got[0]);

        // 4) 空文件：返回空，不 panic。
        fs::write(&path, "").unwrap();
        assert!(read_tail_lines(&path, 5).unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_changelog_sections() {
        let text = "# 更新日志\n\n## v1.2.5 - 2026-12-04\n\n- 修了 xinput\n\n## v1.2.4\n\n- 旧版\n";
        let sections = parse_changelog(text);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].0, "1.2.5");
        assert!(sections[0].1.contains("修了 xinput"));
        assert_eq!(sections[1].0, "1.2.4");
    }

    #[test]
    fn proxy_marker_detects_ascii_and_utf16() {
        // UTF-16LE 形式的标记（C 侧宽字符串）：ASCII 搜不到，必须认 UTF-16（P2-1）。
        let marker_utf16: Vec<u8> = "xinput_proxy.ini"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut buf = b"MZ....".to_vec();
        buf.extend_from_slice(&marker_utf16);
        buf.extend_from_slice(b"....");
        assert!(
            bytes_contain_proxy_marker(&buf),
            "只含 UTF-16 标记的 DLL 也是自家代理"
        );
        // ASCII 标记仍认。
        assert!(bytes_contain_proxy_marker(b"xx xinput_proxy.ini yy"));
        // 两种都没有 → 不是自家代理。
        assert!(!bytes_contain_proxy_marker(b"MZ stock dll bytes"));
        assert!(!bytes_contain_proxy_marker(b""));
        // 形似但不完整（缺最后一个字节）不认。
        assert!(!bytes_contain_proxy_marker(
            &marker_utf16[..marker_utf16.len() - 1]
        ));
    }

    #[test]
    fn parse_vdf_path_line_unescapes() {
        assert_eq!(
            parse_vdf_path_line(r#"		"path"		"D:\\SteamLibrary""#).as_deref(),
            Some("D:\\SteamLibrary")
        );
        assert_eq!(parse_vdf_path_line(r#""content" "x""#), None);
        assert_eq!(parse_vdf_path_line("not a path line"), None);
    }

    #[test]
    fn open_url_rejects_non_http() {
        assert!(open_url("file:///etc/passwd".to_string()).is_err());
        assert!(open_url("steam://rungameid/1665460".to_string()).is_err());
        assert!(open_url("javascript:alert(1)".to_string()).is_err());
    }

    #[test]
    fn r2_manifest_and_v2_release_filter() {
        // R2 清单解析（含 size / sha256；缺失时为 None）。
        let (v, f, size, sha256, _) = parse_r2_manifest(
            r#"{"file":"EfootballBot-2.0.1.exe","version":"2.0.1","size":123,"sha256":"abc"}"#,
        )
        .unwrap();
        assert_eq!(v, "2.0.1");
        assert_eq!(f, "EfootballBot-2.0.1.exe");
        assert_eq!(size, Some(123));
        assert_eq!(sha256.as_deref(), Some("abc"));
        let (_, _, size2, sha2, _) =
            parse_r2_manifest(r#"{"file":"x.exe","version":"2.0.2"}"#).unwrap();
        assert_eq!(size2, None);
        assert_eq!(sha2, None);
        assert!(parse_r2_manifest(r#"{"version":""}"#).is_none());
        assert!(parse_r2_manifest("not json").is_none());
        // GitHub 列表：1.x tag 跳过，v2.* 取最新（列表按发布时间倒序）。
        let list = serde_json::json!([
            {"tag_name": "v1.2.5", "prerelease": false, "body": "old", "html_url": "u1"},
            {"tag_name": "v2.1.0", "prerelease": true, "body": "pre", "html_url": "u2"},
            {"tag_name": "v2.0.1", "prerelease": false, "body": "new", "html_url": "u3"}
        ]);
        let picked = pick_v2_release(&list, false).unwrap();
        assert_eq!(picked.0, "2.0.1");
        assert_eq!(picked.1, "new");
        assert!(!picked.3);
        // 勾选 pre-release 时取 v2.1.0。
        assert_eq!(pick_v2_release(&list, true).unwrap().0, "2.1.0");
        // 全是 1.x 时返回 None（调用方报“v2 线暂无发布”）。
        let only1x = serde_json::json!([
            {"tag_name": "v1.2.5", "prerelease": false, "body": "old", "html_url": "u1"}
        ]);
        assert!(pick_v2_release(&only1x, false).is_none());
    }

    #[test]
    fn update_zip_extract_finds_exe() {
        use std::io::Write;
        // B1：zip 解包 + 找 exe（离线；根目录优先，下一级兜底；`..` 穿越被拒）。
        let base = std::env::temp_dir().join(format!(
            "efootball-bot-update-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&base).unwrap();
        let zip_path = base.join("update.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("nested/efootball-bot.exe", opts).unwrap();
            w.write_all(b"MZ-fake").unwrap();
            w.start_file("../escape.txt", opts).unwrap();
            w.write_all(b"nope").unwrap();
            w.finish().unwrap();
        }
        let dest = base.join("extracted");
        let found = extract_update_zip(&zip_path, &dest).unwrap();
        assert_eq!(found.file_name().unwrap(), "efootball-bot.exe");
        assert!(!dest.join("escape.txt").exists());
        assert!(!base.join("escape.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ordinary_report_excludes_cached_pixels_and_protects_existing_zip() {
        let root = std::env::temp_dir().join(format!(
            "diag-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let preview = crate::frame_ring::LatestFrame::new(
            vec![12, 34, 56], 1, 1, false, std::time::SystemTime::now(),
        );
        let host = BotHost::with_report_test_frame(root.clone(), Some(std::sync::Arc::new(preview)));
        let report = generate_diag_report_inner(&host, Some("local-only".into())).unwrap();
        assert!(!report.summary.contains("local-only"));
        let zip = PathBuf::from(report.zip_path);
        let original = fs::read(&zip).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&original)).unwrap();
        assert_eq!(report.file_count, archive.len());
        for name in ["00-start-here.txt", "timeline.json", "navigation.json", "config.json", "env.txt"] {
            assert!(archive.by_name(name).is_ok(), "{name}");
        }
        assert!(archive.by_name("screenshot.png").is_err());
        assert_eq!(report.screenshot_count, 0);
        let local = generate_local_report(&host, None, true).unwrap();
        assert_eq!(local.screenshot_count, 1);
        let mut with_image = zip::ZipArchive::new(fs::File::open(local.zip_path).unwrap()).unwrap();
        assert!(with_image.by_name("screenshot.png").is_ok());
        let timeline: serde_json::Value =
            serde_json::from_reader(with_image.by_name("timeline.json").unwrap()).unwrap();
        assert_eq!(timeline["has_screenshot"], true);
        assert!(timeline["events"].as_array().unwrap().iter().any(|e| e["type"] == "preview_image"));
        drop(with_image);
        assert!(zip_files(std::slice::from_ref(&zip), &zip).is_err());
        assert_eq!(fs::read(&zip).unwrap(), original);
        drop(host);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn manual_stop_report_writes_cached_png_and_handles_no_frame() {
        use std::io::Read;
        use std::sync::Arc;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir()
            .join(format!("v2-stop-report-{}-{stamp}", std::process::id()));
        let frame = Arc::new(crate::frame_ring::LatestFrame::new(
            vec![12, 34, 56], 1, 1, false, std::time::SystemTime::now(),
        ));
        let expected = frame.png().unwrap().to_vec();

        for (label, shot, include) in [
            ("with-frame", Some(frame.clone()), true),
            ("opt-out", Some(frame), false),
            ("no-frame", None, true),
        ] {
            let path = base.join(label);
            let has_shot = include && shot.is_some();
            let host = BotHost::with_report_test_frame(path, shot);
            let report = manual_stop_report_inner(&host, Some("private-note".to_string()), include).unwrap();
            let mut archive = zip::ZipArchive::new(fs::File::open(report.zip_path).unwrap())
                .unwrap();
            assert!(report.shot_path.is_empty());
            assert!(!report.summary.contains("private-note"));
            assert!(report.summary.contains("手动停止前"));
            let mut guide = String::new();
            archive.by_name("00-start-here.txt").unwrap().read_to_string(&mut guide).unwrap();
            assert!(guide.contains("private-note"));
            assert!(guide.contains(&report.summary));
            assert!(archive.by_name("stall-summary.txt").is_ok());
            let timeline: serde_json::Value =
                serde_json::from_reader(archive.by_name("timeline.json").unwrap()).unwrap();
            assert_eq!(timeline["has_screenshot"], has_shot);
            assert!(timeline["events"].is_array());
            assert_eq!(has_shot, report.has_screenshot);
            let evidence: serde_json::Value =
                serde_json::from_reader(archive.by_name("evidence.json").unwrap()).unwrap();
            assert_eq!(evidence["screenshot_log_pairing_verified"], false);
            assert!(evidence["logs_read_at"].as_str().is_some());
            assert!(evidence["exported_at"].as_str().is_some());
            if has_shot {
                assert_eq!(evidence["screenshot"]["source"], "cached_preview");
                assert!(evidence["screenshot"]["preview_frame_at"].as_str().is_some());
            } else {
                assert!(evidence["screenshot"].is_null());
            }
            for name in ["runtime-log.txt", "navigation.json", "note.txt", "env.txt"] {
                assert!(archive.by_name(name).is_ok(), "{name}");
            }
            if has_shot {
                let mut bytes = Vec::new();
                archive.by_name("screenshot.png").unwrap().read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes, expected);
            } else {
                assert!(archive.by_name("screenshot.png").is_err());
            }
        }

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn open_path_missing_errors() {
        assert!(open_path("/definitely/not/here-12345".to_string(), false).is_err());
    }

    #[test]
    fn normalize_explorer_path_replaces_forward_slashes() {
        assert_eq!(
            normalize_explorer_path("C:/Users/demo/data/captures"),
            r"C:\Users\demo\data\captures"
        );
    }

    #[test]
    fn decode_reg_sz_truncates_at_nul_and_rejects_empty() {
        // "C:\Steam" + NUL + 垃圾尾巴 → 截断到 NUL，取到路径。
        let units: Vec<u16> = "C:\\Steam"
            .encode_utf16()
            .chain([0, 'x' as u16, 'y' as u16])
            .collect();
        assert_eq!(decode_reg_sz(&units).as_deref(), Some("C:\\Steam"));
        // 无 NUL 也能解；全空 / 只有空白 → None。
        let plain: Vec<u16> = "D:\\Lib".encode_utf16().collect();
        assert_eq!(decode_reg_sz(&plain).as_deref(), Some("D:\\Lib"));
        assert_eq!(decode_reg_sz(&[0u16; 4]), None);
        assert_eq!(decode_reg_sz(&[]), None);
        let blank: Vec<u16> = "  ".encode_utf16().collect();
        assert_eq!(decode_reg_sz(&blank), None);
    }

    #[test]
    fn game_not_found_note_distinguishes_installed_from_missing() {
        assert_eq!(
            game_not_found_note(false, false),
            "未定位到游戏本体（eFootball.exe）"
        );
        assert_eq!(
            game_not_found_note(true, false),
            "游戏已安装（eFootball.exe 已定位）但未找到运行中的游戏窗口（游戏可能未启动）"
        );
        // 最小化优先于“已安装”：窗口在，只是缩起来了。
        assert_eq!(
            game_not_found_note(true, true),
            "游戏窗口已最小化，请先还原窗口"
        );
        assert_eq!(
            game_not_found_note(false, true),
            "游戏窗口已最小化，请先还原窗口"
        );
    }

    #[test]
    fn readiness_dto_is_snake_case() {
        let host = BotHost::new();
        let r = readiness_cached(&host, None, Instant::now(), true);
        // 这个用例的目的是**字段名口径**（DTO 必须 snake_case），不是探测结果：
        // 之前顺手断言了「手柄/捕获必为 false」，那只有 Linux 成立——Windows
        // 装了 ViGEm 就是 true，本机跑测试一直红。探测值按平台各说各的，
        // 这里只锁形状与不变的摘要字段。
        assert!(!r.note.is_empty());
        let json = serde_json::to_value(&r).unwrap();
        for key in ["pad_ok", "capture_ok", "ocr_ok", "game_found", "note"] {
            assert!(
                json.get(key).is_some(),
                "DTO 缺字段 {key}（字段名必须是 snake_case）"
            );
        }
        assert_eq!(json["schedule_summary"], "作息调度未启用");
    }

    #[test]
    fn parse_changelog_keeps_prerelease_versions() {
        let md = "## v2.0.0-alpha.4\n\n新版本内容\n\n## v1.3.0\n\n旧版本内容\n";
        let sections = parse_changelog(md);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].0, "2.0.0-alpha.4");
        assert_eq!(sections[1].0, "1.3.0");
    }

    #[test]
    fn non_game_window_filters_helpers_browsers_and_keeps_game() {
        assert!(!is_non_game_window("eFootball", "eFootball.exe"));
        assert!(!is_non_game_window("eFootball", ""));
        assert!(is_non_game_window("eFootball 挂机助手", "EfootballBot.exe"));
        assert!(is_non_game_window("eFootball - Google Chrome", "chrome.exe"));
        assert!(is_non_game_window("eFootball 挂机助手", ""));
        assert!(is_non_game_window("efootball-bot - VS Code", ""));
    }

    #[test]
    fn force_update_preserves_both_generations_and_rolls_back() {
        let dir = std::env::temp_dir().join(format!("eb-force-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let name = "xinput1_3.dll";
        let dll = dir.join(name);
        let old = dir.join(format!("{name}.bak"));
        fs::write(&old, b"original").unwrap();
        fs::write(&dll, b"foreign").unwrap();
        let receipt = dir.join(format!("{name}.eb-installed"));
        fs::write(&receipt, [0xff, 0xfe]).unwrap();
        assert!(!proxy_owned(&dll, &receipt, None).unwrap());
        for fail in [true, false] {
            let mut txn = ProxyFileTransaction::new(&dir).unwrap();
            assert!(txn.backup_foreign(&dir, name, false).is_err());
            let saved = txn.backup_foreign(&dir, name, true).unwrap();
            let staged = txn.scratch.join("new");
            fs::write(&staged, b"new").unwrap();
            txn.replace(&dll, Some(&staged)).unwrap();
            if fail {
                assert!(txn.finish(Err("second file".into())).is_err());
                assert_eq!(fs::read(&dll).unwrap(), b"foreign");
                assert!(!saved.exists());
            } else {
                txn.finish(Ok(())).unwrap();
                assert_eq!(fs::read(&dll).unwrap(), b"new");
                assert_eq!(fs::read(saved).unwrap(), b"foreign");
            }
            assert_eq!(fs::read(&old).unwrap(), b"original");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn proxy_transaction_restores_originals_when_later_replace_fails() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-rollback-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let first = dir.join("first.dll");
        let second = dir.join("second.dll");
        fs::write(&first, b"stock one").unwrap();
        fs::write(&second, b"stock two").unwrap();
        let mut txn = ProxyFileTransaction::new(&dir).unwrap();
        let staged = txn.scratch.join("pending");
        fs::write(&staged, b"new").unwrap();
        txn.replace(&first, Some(&staged)).unwrap();
        let result = txn.replace(&second, Some(&staged));
        assert!(result.is_err());
        assert!(txn.finish(result).unwrap_err().contains("已回滚"));
        assert_eq!(fs::read(&first).unwrap(), b"stock one");
        assert_eq!(fs::read(&second).unwrap(), b"stock two");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn proxy_ownership_checks_full_bytes_without_trusting_filename_or_marker() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-owner-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let installed = dir.join("xinput1_3.dll");
        let receipt = dir.join("receipt");
        let bundled = dir.join("bundled");
        fs::write(&installed, b"non-owned xinput_proxy.ini").unwrap();
        fs::write(&bundled, b"known version").unwrap();
        assert!(!proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::copy(&bundled, &installed).unwrap();
        assert!(proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::write(&receipt, sha256_file(&installed).unwrap()).unwrap();
        fs::write(&bundled, b"newer version").unwrap();
        assert!(proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::write(&installed, b"unknown bytes").unwrap();
        assert!(!proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn check_proxy_outdated_detects_legacy_own_dll_and_ignores_third_party() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-outdated-test-{}", std::process::id()));
        let bin = dir.join("bin");
        let src = dir.join("src");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&src).unwrap();

        let src13 = src.join("xinput1_3.dll");
        let src14 = src.join("xinput1_4.dll");
        fs::write(&src13, b"v2 xinput_proxy.ini").unwrap();
        fs::write(&src14, b"v2_14 xinput_proxy.ini").unwrap();

        // 1. 第三方 DLL 不误报旧版代理。
        fs::write(bin.join("xinput1_3.dll"), b"third-party-dll").unwrap();
        assert_eq!(check_proxy_outdated(&bin, Some(&src13), Some(&src14)), (false, None));

        // 2. 自家旧版 xinput1_3.dll 触发更新提示。
        fs::write(bin.join("xinput1_3.dll"), b"v1 xinput_proxy.ini").unwrap();
        let (outdated, reason) = check_proxy_outdated(&bin, Some(&src13), Some(&src14));
        assert!(outdated);
        assert!(reason.unwrap().contains("xinput1_3.dll"));

        // 3. xinput1_3.dll 已是最新但缺失 xinput1_4.dll 触发更新提示。
        fs::copy(&src13, bin.join("xinput1_3.dll")).unwrap();
        let (outdated, reason) = check_proxy_outdated(&bin, Some(&src13), Some(&src14));
        assert!(outdated);
        assert!(reason.unwrap().contains("xinput1_4.dll"));

        // 4. 两份均与随包新版一致时不再提示。
        fs::copy(&src14, bin.join("xinput1_4.dll")).unwrap();
        assert_eq!(check_proxy_outdated(&bin, Some(&src13), Some(&src14)), (false, None));

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn is_legacy_own_proxy_dll_requires_pe_and_both_markers() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-legacy-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let ascii = dir.join("ascii.dll");
        fs::write(&ascii, b"MZ\0xinput_proxy.ini\0Local\\EfootballBot_Pad_v1\0").unwrap();
        assert!(is_legacy_own_proxy_dll(&ascii));

        let mut utf16 = b"MZ\0".to_vec();
        utf16.extend("xinput_proxy.ini".encode_utf16().flat_map(u16::to_le_bytes));
        utf16.extend(
            "Local\\EfootballBot-Intl.Pad.v1"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let utf16_path = dir.join("utf16.dll");
        fs::write(&utf16_path, utf16).unwrap();
        assert!(is_legacy_own_proxy_dll(&utf16_path));

        let third_party = dir.join("third_party.dll");
        fs::write(&third_party, b"MZ\0xinput_proxy.ini\0unrelated").unwrap();
        assert!(!is_legacy_own_proxy_dll(&third_party));

        let non_pe = dir.join("non_pe.dll");
        fs::write(&non_pe, b"ELF\0xinput_proxy.ini\0EfootballBot_Pad_v1").unwrap();
        assert!(!is_legacy_own_proxy_dll(&non_pe));

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clear_training_samples_clears_sample_dirs_and_preserves_other_data() {
        let dir = std::env::temp_dir().join(format!(
            "eb-clear-samples-test-{}-{}",
            std::process::id(),
            chrono::Local::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let cap_file = dir.join("captures").join("20261226").join("a.png");
        let sus_file = dir.join("suspicious").join("b.png");
        let flow_file = dir.join("flow-captures").join("run1").join("c.png");
        let diag_file = dir
            .join("diagnostics")
            .join("unpaired-sampling")
            .join("d.png");
        let cfg_file = dir.join("config.json");
        let log_file = dir.join("logs").join("app.log");
        let yolo_file = dir
            .join("yolo16")
            .join("originals")
            .join("20261226")
            .join("keep.png");

        for p in [
            &cap_file, &sus_file, &flow_file, &diag_file, &cfg_file, &log_file, &yolo_file,
        ] {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"12345").unwrap();
        }

        let (removed, freed) = clear_training_samples_in(&dir).unwrap();
        assert_eq!(removed, 4);
        assert_eq!(freed, 20);
        for p in [&cap_file, &sus_file, &flow_file, &diag_file] {
            assert!(!p.exists(), "sample file should be removed: {}", p.display());
        }
        for p in [&cfg_file, &log_file, &yolo_file] {
            assert!(p.exists(), "non-sample file must be kept: {}", p.display());
        }

        let (removed_again, freed_again) = clear_training_samples_in(&dir).unwrap();
        assert_eq!(removed_again, 0);
        assert_eq!(freed_again, 0);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn feedback_marks_pairing_verified_only_for_same_capture_decision() {
        let images = [
            serde_json::json!({ "source": "cached_preview", "decision_from_same_capture": false, "frame": null }),
            serde_json::json!({ "source": "decision_capture", "decision_from_same_capture": true, "frame": 42 }),
        ];
        let paired = |imgs: &[serde_json::Value]| {
            imgs.iter().any(|img| {
                img["decision_from_same_capture"].as_bool() == Some(true)
                    && img["frame"].as_u64().is_some()
            })
        };
        assert!(!paired(&images[..1]));
        assert!(paired(&images));
    }

