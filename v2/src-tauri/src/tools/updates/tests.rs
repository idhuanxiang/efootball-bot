use super::*;

#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir()
            .join(format!("v2-upd-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // Each expected request is served by a fresh local HTTP connection. Bound the
    // test server's wait so a missing fallback cannot hang a failing test.
    fn serve(
        responses: Vec<(&'static str, &'static str, Vec<u8>)>,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let task = std::thread::spawn(move || {
            for (path, status, body) in responses {
                let until = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < until =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("waiting for {path}: {e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.split_whitespace().nth(1), Some(path));
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        (base, task)
    }

    #[test]
    fn unavailable_r2_falls_back_to_manual_v2_release_without_auto_install() {
        let releases = br#"[
          {"tag_name":"v1.3.8","prerelease":false},
          {"tag_name":"v2.0.0-alpha.19","prerelease":true,
           "html_url":"https://github.com/example/project/releases/tag/v2.0.0-alpha.19"}
        ]"#;
        let (base, server) = serve(vec![
            ("/v2/latest-pre.json", "503 Service Unavailable", vec![]),
            ("/v2/latest.json", "404 Not Found", vec![]),
            (
                "/repos/example/project/releases?per_page=100",
                "200 OK",
                releases.to_vec(),
            ),
        ]);
        let info = check_update_sources(
            "2.0.0-alpha.18".into(),
            &base,
            "example/project",
            false,
            (false, 0),
            |url, _| {
                let url = url.replacen("https://api.github.com", &base, 1);
                crate::http_client::http_get(&url, 3)
            },
        )
        .unwrap();
        server.join().unwrap();
        assert!(info.available);
        assert_eq!(info.latest_version, "2.0.0-alpha.19");
        assert!(!info.can_install);
        assert!(info.release_url.is_some());
        assert!(info.download_url.is_empty());
        assert!(!startup_update_result(info, true).auto_download_install);
    }

    fn stable_check_with_fixture(
        r2: Result<&str, &str>,
        github: Result<&str, &str>,
    ) -> Result<UpdateInfo, String> {
        let mut calls = Vec::new();
        let result = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            false,
            (false, 0),
            |url, _| {
                calls.push(url.to_string());
                match url {
                    "https://test.invalid/v2/latest.json" => {
                        r2.map(str::to_string).map_err(str::to_string)
                    }
                    "https://api.github.com/repos/example/project/releases?per_page=100" => {
                        github.map(str::to_string).map_err(str::to_string)
                    }
                    _ => panic!("stable check must not consult the preview manifest: {url}"),
                }
            },
        );
        assert_eq!(calls.len(), 2);
        assert!(calls[0].ends_with("/v2/latest.json"));
        assert!(calls[1].starts_with("https://api.github.com/"));
        result
    }

    #[test]
    fn stable_upgrade_matrix_preserves_version_and_source_guards() {
        for (current, available) in [("2.9.3", true), ("2.9.4", false), ("3.0.5", false)] {
            for fallback in [false, true] {
                let info = check_update_sources(
                    current.into(), "https://test.invalid", "example/project", false, (false, 0),
                    |url, _| {
                        if url.contains("api.github.com") {
                            Ok(r#"[{"tag_name":"v2.9.4","draft":false,"prerelease":false}]"#.into())
                        } else if fallback {
                            Err("503".to_string())
                        } else {
                            Ok(format!(r#"{{"version":"2.9.4","file":"v2/EfootballBot-2.9.4.exe","size":42,"sha256":"{}"}}"#, "a".repeat(64)))
                        }
                    },
                ).unwrap();
                assert_eq!(info.available, available);
                assert_eq!(info.can_install, available && !fallback);
                assert_eq!(info.notes.contains("阻止自动降级"), current == "3.0.5");
            }
        }
    }

    #[test]
    fn stable_fallback_uses_actual_v2_releases_after_invalid_or_failed_r2() {
        let releases = r#"[
            {"tag_name":"v2.9.0-rc.1","prerelease":false},
            {"tag_name":"v2.8.0","prerelease":false,"draft":true},
            {"tag_name":"v2.7.0","prerelease":true},
            {"tag_name":"v2.0.2-","prerelease":false},
            {"tag_name":"v2.0.4.1","prerelease":false},
            {"tag_name":"v2.0.2","prerelease":false},
            {"tag_name":"v2.0.3","prerelease":false,
             "html_url":"https://github.com/example/project/releases/tag/v2.0.3"}
        ]"#;
        let invalid_hash =
            r#"{"version":"2.0.9","file":"v2/EfootballBot-2.0.9.exe","size":42,"sha256":"abcd"}"#;
        let wrong_channel = format!(
            r#"{{"version":"2.0.9-rc.1","file":"v2/EfootballBot-2.0.9-rc.1.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        let wrong_file = format!(
            r#"{{"version":"2.0.9","file":"v2/EfootballBot-2.0.8.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        for manifest in [
            Err("请求失败：http status: 404"),
            Err("请求失败：http status: 503"),
            Ok("broken-json"),
            Ok(invalid_hash),
            Ok(wrong_channel.as_str()),
            Ok(wrong_file.as_str()),
        ] {
            let info = stable_check_with_fixture(manifest, Ok(releases)).unwrap();
            assert_eq!(info.latest_version, "2.0.3");
            assert!(info.available);
            assert!(!info.is_prerelease);
            assert!(!info.can_install);
            assert!(info.download_url.is_empty());
            assert!(info.release_url.is_some());
            assert!(!startup_update_result(info, true).auto_download_install);
        }
    }

    #[test]
    fn stable_fallback_checks_one_extra_page_if_releases_are_all_previews() {
        let first = serde_json::Value::Array(
            (0..100)
                .map(
                    |n| serde_json::json!({"tag_name":format!("v2.1.0-rc.{n}"), "prerelease":true}),
                )
                .collect(),
        )
        .to_string();
        let info = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            false,
            (false, 0),
            |url, timeout| match url {
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 404".into()),
                "https://api.github.com/repos/example/project/releases?per_page=100" => {
                    Ok(first.clone())
                }
                "https://api.github.com/repos/example/project/releases?per_page=100&page=2" => {
                    assert_eq!(timeout, 5);
                    Ok(r#"[{"tag_name":"v2.0.2","prerelease":false}]"#.into())
                }
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap();
        assert!(info.available && !info.is_prerelease && !info.can_install);
        assert_eq!(info.latest_version, "2.0.2");
    }

    #[test]
    fn stable_fallback_distinguishes_absent_from_unverified() {
        let preview_json = r#"[{"tag_name":"v2.1.0-alpha.1","prerelease":true}]"#;
        let missing = Err("请求失败：http status: 404");
        let info = stable_check_with_fixture(missing, Ok(preview_json)).unwrap();
        assert!(!info.is_prerelease && !info.available && !info.can_install);
        assert!(info.latest_version.is_empty());
        assert!(startup_update_result(info, true)
            .message
            .contains("未找到 v2 正式版"));

        let outage = Err("请求失败：http status: 503");
        for github in [
            Ok(preview_json),
            Err("请求失败：http status: 403"),
            Ok("{}"),
        ] {
            let error = stable_check_with_fixture(outage, github).unwrap_err();
            assert!(error.contains("503"));
            assert!(!error.contains("仅有预发布版"));
        }
    }

    #[test]
    fn actual_http_404_does_not_look_like_a_transient_failure() {
        let (base, server) = serve(vec![
            ("/v2/latest.json", "404 Not Found", vec![]),
            (
                "/repos/example/project/releases?per_page=100",
                "200 OK",
                b"[]".to_vec(),
            ),
        ]);
        let info = check_update_sources(
            "2.0.1".into(),
            &base,
            "example/project",
            false,
            (false, 0),
            |url, _| {
                let url = url.replacen("https://api.github.com", &base, 1);
                crate::http_client::http_get(&url, 3)
            },
        )
        .unwrap();
        server.join().unwrap();
        assert!(!info.available && !info.can_install);
        assert!(info.latest_version.is_empty());
    }

    #[test]
    fn preview_manifest_reports_real_channel_of_mirrored_stable_release() {
        let body = format!(
            r#"{{"version":"2.0.2","file":"v2/EfootballBot-2.0.2.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        let info = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            true,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest-pre.json" => Ok(body.clone()),
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 404".into()),
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap();
        assert!(info.available && info.can_install);
        assert!(!info.is_prerelease);
        assert_eq!(info.latest_version, "2.0.2");
    }

    #[test]
    fn legacy_numeric_preview_uses_preview_pointer_without_manual_opt_in() {
        let body = format!(
            r#"{{"version":"2.0.2.4","file":"v2/EfootballBot-2.0.2.4.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        let info = check_update_sources(
            "2.0.2.3".into(),
            "https://test.invalid",
            "example/project",
            false,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest-pre.json" => Ok(body.clone()),
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 404".into()),
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap();
        assert!(info.available && info.can_install && info.is_prerelease);
        assert_eq!(info.latest_version, "2.0.2.4");
    }

    #[test]
    fn preview_and_stable_choose_newest_valid_candidate_and_preserve_its_integrity() {
        let manifest = |version: &str, size: u64, byte: &str| {
            serde_json::json!({
                "version": version,
                "file": format!("v2/EfootballBot-{version}.exe"),
                "size": size,
                "sha256": byte.repeat(64),
            })
            .to_string()
        };
        let check = |preview: Result<String, String>, stable: Result<String, String>| {
            check_update_sources(
                "2.0.2-alpha.1".into(),
                "https://test.invalid",
                "example/project",
                true,
                (true, 2),
                |url, timeout| match url {
                    "https://test.invalid/v2/latest-pre.json" => {
                        assert_eq!(timeout, HTTP_TIMEOUT_SECS - 5);
                        preview.clone()
                    }
                    "https://test.invalid/v2/latest.json" => {
                        assert_eq!(timeout, 5);
                        stable.clone()
                    }
                    _ => panic!("GitHub is not needed with a usable R2 manifest: {url}"),
                },
            )
            .unwrap()
        };

        let newer_stable = check(
            Ok(manifest("2.0.2-alpha.1", 12, "a")),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert!(newer_stable.available && newer_stable.can_install && !newer_stable.is_prerelease);
        assert_eq!(newer_stable.latest_version, "2.0.2");
        assert_eq!(newer_stable.size, Some(24));
        assert_eq!(newer_stable.expected_sha256, Some("b".repeat(64)));
        assert!(newer_stable.download_url.ends_with("2.0.2.exe"));
        assert_eq!(newer_stable.accelerated_domains, 2);

        let newer_preview = check(
            Ok(manifest("2.0.3-alpha.1", 13, "a")),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert!(newer_preview.is_prerelease && newer_preview.can_install);
        assert_eq!(newer_preview.latest_version, "2.0.3-alpha.1");

        let same_version = check(
            Ok(manifest("2.0.2", 12, "a")),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert_eq!(same_version.expected_sha256, Some("b".repeat(64)));

        let invalid_stable = check(
            Ok(manifest("2.0.3-alpha.1", 13, "a")),
            Ok(manifest("2.0.9-alpha.1", 24, "b")),
        );
        assert_eq!(invalid_stable.latest_version, "2.0.3-alpha.1");

        let missing_preview = check(
            Err("请求失败：http status: 503".into()),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert!(!missing_preview.is_prerelease && missing_preview.can_install);
    }

    #[test]
    fn preview_fallback_does_not_treat_one_missing_manifest_as_both_absent() {
        let error = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            true,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest-pre.json" => Err("请求失败：http status: 404".into()),
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 503".into()),
                "https://api.github.com/repos/example/project/releases?per_page=100" => Ok("[]".into()),
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap_err();
        assert!(error.contains("latest-pre.json") && error.contains("latest.json"));
        assert!(error.contains("503"));
    }

    fn local_exe_update(base: &str, expected_size: u64, expected: String) -> UpdateInfo {
        UpdateInfo {
            available: true,
            can_install: true,
            release_url: None,
            current_version: "2.0.0-alpha.18".into(),
            latest_version: "2.0.0-alpha.19".into(),
            notes: String::new(),
            is_prerelease: true,
            channel: "v2".into(),
            source: "R2".into(),
            download_url: format!("{base}/v2/new.exe"),
            size: Some(expected_size),
            expected_sha256: Some(expected),
            accelerated: false,
            accelerated_domains: 0,
        }
    }

    #[test]
    fn corrupt_r2_delta_falls_back_to_the_verified_whole_payload() {
        let dir = tmpdir("delta-fallback");
        let current = dir.join("old.exe");
        let input = dir.join("fixture.bin");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        fs::write(&current, b"old").unwrap();
        let payload = b"whole-payload";
        fs::write(&input, payload).unwrap();
        let hash = sha256_file(&input).unwrap();
        let (base, server) = serve(vec![
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "200 OK",
                b"bad patch".to_vec(),
            ),
            ("/v2/new.exe", "200 OK", payload.to_vec()),
        ]);
        let info = local_exe_update(&base, payload.len() as u64, hash.clone());
        let staged =
            prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {}).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&staged).unwrap(), payload);
        assert_eq!(fs::read(&current).unwrap(), b"old");
        assert_eq!(
            fs::read_dir(&stage).unwrap().count(),
            1,
            "bad patch is removed"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn valid_r2_delta_uses_the_published_path_and_skips_whole_download() {
        use sha2::{Digest, Sha256};

        let dir = tmpdir("canonical-delta");
        let current = dir.join("old.exe");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        fs::write(&current, b"old").unwrap();
        let payload = b"new payload";
        let digest = Sha256::digest(payload);
        let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        // One INSERT op with the independently verified digest as its trailer.
        let mut patch = b"EBDP1\0".to_vec();
        patch.extend_from_slice(&(payload.len() as i64).to_le_bytes());
        patch.extend_from_slice(&1_i32.to_le_bytes());
        patch.push(2);
        patch.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        patch.extend_from_slice(payload);
        patch.extend_from_slice(&digest);
        let (base, server) = serve(vec![
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "200 OK",
                patch,
            ),
        ]);
        let info = local_exe_update(&base, payload.len() as u64, hash.clone());
        let staged =
            prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {}).unwrap();
        server.join().unwrap();
        assert_eq!(staged, stage.join("delta_new.exe"));
        assert_eq!(fs::read(staged).unwrap(), payload);
        assert_eq!(fs::read(&current).unwrap(), b"old");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn valid_ebdp2_delta_is_preferred_over_legacy_bin() {
        use sha2::{Digest, Sha256};

        let dir = tmpdir("ebdp2-delta");
        let current = dir.join("old.exe");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        let old = b"old binary bytes for ebdp2";
        fs::write(&current, old).unwrap();
        let payload = b"new binary bytes for ebdp2";
        let digest = Sha256::digest(payload);
        let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let mut bsdiff_buf = Vec::new();
        qbsdiff::Bsdiff::new(old, payload)
            .compression_level(9)
            .compare(std::io::Cursor::new(&mut bsdiff_buf))
            .unwrap();
        let mut patch = b"EBDP2\0".to_vec();
        patch.extend_from_slice(&(payload.len() as i64).to_le_bytes());
        patch.extend_from_slice(&bsdiff_buf);
        patch.extend_from_slice(&digest);
        let (base, server) = serve(vec![(
            "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
            "200 OK",
            patch,
        )]);
        let info = local_exe_update(&base, payload.len() as u64, hash.clone());
        let staged =
            prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {}).unwrap();
        server.join().unwrap();
        assert_eq!(staged, stage.join("delta_new.exe"));
        assert_eq!(fs::read(staged).unwrap(), payload);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mismatched_whole_payload_does_not_touch_current_executable() {
        let dir = tmpdir("bad-package");
        let current = dir.join("old.exe");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        fs::write(&current, b"old").unwrap();
        let config = dir.join("config.json");
        let stats = dir.join("daily-stats-v2.json");
        fs::write(&config, b"config fixture").unwrap();
        fs::write(&stats, b"stats fixture").unwrap();
        let (base, server) = serve(vec![
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "404 Not Found",
                vec![],
            ),
            ("/v2/new.exe", "200 OK", b"same size".to_vec()),
        ]);
        let hash = "a".repeat(64);
        let info = local_exe_update(&base, 9, hash.clone());
        let failure = prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {})
            .unwrap_err();
        server.join().unwrap();
        assert!(failure.contains("SHA256 校验失败"));
        assert_eq!(fs::read(&current).unwrap(), b"old");
        assert!(!current.with_extension("old").exists());
        assert_eq!(fs::read(config).unwrap(), b"config fixture");
        assert_eq!(fs::read(stats).unwrap(), b"stats fixture");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn failed_launch_restores_a_launchable_previous_executable() {
        let dir = tmpdir("launch-rollback");
        let current = dir.join("current.exe");
        let new_exe = dir.join("new.exe");
        // Not a runnable format: force the actual OS spawn failure without
        // launching a real eFootball process or replacing the test executable.
        fs::write(&new_exe, b"not an executable format").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(&current, b"#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&current, fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(&new_exe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(windows)]
        {
            let cmd = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("cmd.exe");
            fs::copy(cmd, &current).unwrap();
        }
        let before = sha256_file(&current).unwrap();
        let result = install_and_launch_update(&new_exe, &current, &dir, |installed| {
            Command::new(installed).spawn().map(|_| ()).map_err(LaunchFailure::Stopped)
        });
        assert!(result.unwrap_err().contains("已恢复旧版"));
        assert_eq!(sha256_file(&current).unwrap(), before);
        assert!(!current.with_extension("old").exists());
        let mut cmd = Command::new(&current);
        #[cfg(windows)]
        cmd.args(["/D", "/C", "exit", "0"]);
        assert!(cmd.status().unwrap().success());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn update_watchdog_test_child() {
        if std::env::var("EB_UPDATE_WATCHDOG_TEST").as_deref() == Ok("hang") {
            std::thread::sleep(std::time::Duration::from_secs(15));
        }
    }

    #[test]
    fn candidate_that_exits_or_hangs_before_ready_restores_previous_file() {
        use std::process::Stdio;
        use std::time::Duration;
        for (mode, timeout) in [
            ("exit", Duration::from_secs(4)),
            ("hang", Duration::from_millis(150)),
        ] {
            let dir = tmpdir(mode);
            let current = dir.join("current.exe");
            let new_exe = dir.join("new.exe");
            fs::write(&current, b"old file").unwrap();
            fs::write(&new_exe, b"new file").unwrap();
            let config = dir.join("config.json");
            let stats = dir.join("daily-stats-v2.json");
            fs::write(&config, b"config fixture").unwrap();
            fs::write(&stats, b"stats fixture").unwrap();
            let handoff = update_handoff::Handoff::create(&current, "123-456", "2.0.3").unwrap();
            let result = install_and_launch_update(&new_exe, &current, &dir, |installed| {
                assert_eq!(fs::read(installed).unwrap(), b"new file");
                assert_eq!(fs::read(current.with_extension("old")).unwrap(), b"old file");
                let mut child = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "tools::updates::tests::update_watchdog_test_child"])
                    .env("EB_UPDATE_WATCHDOG_TEST", mode)
                    .stdout(Stdio::null()).stderr(Stdio::null())
                    .spawn().unwrap();
                watch_update_candidate(&handoff, &mut child, timeout)
            });
            assert!(result.unwrap_err().contains("已恢复旧版"));
            assert_eq!(fs::read(&current).unwrap(), b"old file");
            assert!(!current.with_extension("old").exists());
            assert_eq!(fs::read(config).unwrap(), b"config fixture");
            assert_eq!(fs::read(stats).unwrap(), b"stats fixture");
            drop(handoff);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn update_stages_and_verifies_before_replacing_the_executable() {
        let dir = tmpdir("swap-staged");
        let current = dir.join("current.exe");
        let missing = dir.join("missing.exe");
        let update = dir.join("download.exe");
        fs::write(&current, b"current").unwrap();
        assert!(swap_exe_at(&missing, &current).is_err());
        assert_eq!(fs::read(&current).unwrap(), b"current");
        assert!(!current.with_extension("old").exists());
        fs::write(&update, b"updated").unwrap();
        let backup = swap_exe_at(&update, &current).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"current");
        assert_eq!(fs::read(&current).unwrap(), b"updated");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn find_extracted_exe_prefers_fixed_main_name_over_first() {
        // 更新包夹带其它 exe 时不能取“第一个”：固定主程序名优先（P2-2）。
        let dir = tmpdir("fixed-name");
        fs::write(dir.join("vc_redist.exe"), b"x").unwrap();
        fs::write(dir.join("EfootballBot.exe"), b"y").unwrap();
        fs::write(dir.join("driver-setup.exe"), b"z").unwrap();
        assert_eq!(
            find_extracted_exe(&dir).unwrap().file_name().unwrap(),
            "EfootballBot.exe"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn find_extracted_exe_prefers_current_process_name() {
        // 当前进程同名排第一（C# FindExtractedExe.Pick 同款）。
        // 直接测 pick_exe_in_dir：Linux 下测试进程本身没有 .exe 后缀，
        // 读 current_exe() 测不到这个分支。
        let dir = tmpdir("current-name");
        fs::write(dir.join("EfootballBot.exe"), b"y").unwrap();
        fs::write(dir.join("MyApp.exe"), b"z").unwrap();
        assert_eq!(
            pick_exe_in_dir(&dir, Some("MyApp.exe"))
                .unwrap()
                .file_name()
                .unwrap(),
            "MyApp.exe"
        );
        // 大小写不同也算同名（C# OrdinalIgnoreCase）。
        assert_eq!(
            pick_exe_in_dir(&dir, Some("myapp.EXE"))
                .unwrap()
                .file_name()
                .unwrap(),
            "MyApp.exe"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn find_extracted_exe_falls_back_to_first_and_subdir() {
        // 既无同名也无固定名时才取第一个；根目录没有时看下一级目录。
        let dir = tmpdir("fallback");
        fs::write(dir.join("something.exe"), b"x").unwrap();
        assert_eq!(
            find_extracted_exe(&dir).unwrap().file_name().unwrap(),
            "something.exe"
        );
        let dir2 = tmpdir("subdir");
        let sub = dir2.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("EfootballBot.exe"), b"y").unwrap();
        assert_eq!(
            find_extracted_exe(&dir2).unwrap().file_name().unwrap(),
            "EfootballBot.exe"
        );
        assert!(find_extracted_exe(&dir2.join("nope")).is_none());
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }
}

#[cfg(test)]
mod installability_tests {
    use super::*;

    fn available_update(can_install: bool, release_url: Option<&str>) -> UpdateInfo {
        UpdateInfo {
            available: true,
            can_install,
            release_url: release_url.map(str::to_string),
            current_version: "2.0.0-alpha.10".into(),
            latest_version: "2.0.0-alpha.11".into(),
            notes: String::new(),
            is_prerelease: true,
            channel: "v2".into(),
            source: String::new(),
            download_url: String::new(),
            size: None,
            expected_sha256: None,
            accelerated: false,
            accelerated_domains: 0,
        }
    }

    #[test]
    fn r2_auto_install_requires_a_newer_supported_file_and_valid_sha256() {
        let hash = "a".repeat(64);
        assert!(can_install_r2_update(true, "v2/new.EXE", Some(&hash)));
        assert!(can_install_r2_update(true, "v2/new.zip", Some(&hash)));
        assert!(!can_install_r2_update(false, "v2/new.exe", Some(&hash)));
        assert!(!can_install_r2_update(true, "v2/new.exe", None));
        assert!(!can_install_r2_update(true, "v2/new.exe", Some("abcd")));
        assert!(!can_install_r2_update(true, "v2/release-page", Some(&hash)));
    }

    #[test]
    fn startup_announces_manual_release_without_arming_auto_install() {
        let info = available_update(
            false,
            Some("https://github.com/example/project/releases/tag/v2.0.0-alpha.11"),
        );
        let result = startup_update_result(info, true);
        assert!(result.available);
        assert!(!result.can_install);
        assert!(!result.auto_download_install);
        assert_eq!(result.latest_version, "2.0.0-alpha.11");
    }

    #[test]
    fn startup_respects_auto_install_preference_for_installable_update() {
        let info = available_update(true, None);
        assert!(startup_update_result(info.clone(), true).auto_download_install);
        assert!(!startup_update_result(info, false).auto_download_install);
    }

    #[test]
    fn published_version_supports_v2_and_newer_majors_and_rejects_legacy() {
        assert_eq!(published_v2_version("2.8.1"), Some(("2.8.1", false)));
        assert_eq!(published_v2_version("v3.0.0"), Some(("3.0.0", false)));
        assert_eq!(published_v2_version("3.0.5"), Some(("3.0.5", false)));
        assert_eq!(
            published_v2_version("3.0.6-beta.1"),
            Some(("3.0.6-beta.1", true))
        );
        assert_eq!(published_v2_version("3.0.6.1"), Some(("3.0.6.1", true)));
        assert_eq!(published_v2_version("4.0.0"), Some(("4.0.0", false)));
        assert_eq!(
            published_v2_version("v4.0.0-beta.1"),
            Some(("4.0.0-beta.1", true))
        );
        assert_eq!(published_v2_version("10.0.0"), Some(("10.0.0", false)));
        assert_eq!(published_v2_version("0.9.0"), None);
        assert_eq!(published_v2_version("1.3.9"), None);
        assert_eq!(published_v2_version("02.0.0"), None);
        assert_eq!(published_v2_version("3.0"), None);
        assert_eq!(published_v2_version("3.01.0"), None);

        assert!(compare_versions("2.8.1", "3.0.0") < 0);
        assert!(compare_versions("3.0.5", "3.0.6") < 0);
        assert!(compare_versions("3.0.6-beta.1", "3.0.6") < 0);
        assert_eq!(compare_versions("3.0.5", "3.0.5"), 0);
        assert!(compare_versions("3.0.5", "2.8.1") > 0);
        assert!(compare_versions("3.9.4", "4.0.0") < 0);
        assert!(compare_versions("4.0.0", "10.0.0") < 0);
    }

    #[test]
    fn pick_release_accepts_v2_plus_and_respects_prerelease_filter() {
        let releases = serde_json::json!([
            { "tag_name": "v1.9.9", "draft": false, "prerelease": false, "body": "legacy", "html_url": "https://example.com/1.9.9" },
            { "tag_name": "v2.8.1", "draft": false, "prerelease": false, "body": "v2", "html_url": "https://example.com/2.8.1" },
            { "tag_name": "v3.0.5", "draft": false, "prerelease": false, "body": "v3", "html_url": "https://example.com/3.0.5" },
            { "tag_name": "v3.0.6-beta.1", "draft": false, "prerelease": true, "body": "v3-pre", "html_url": "https://example.com/3.0.6-beta.1" },
            { "tag_name": "v4.0.0", "draft": false, "prerelease": false, "body": "v4", "html_url": "https://example.com/4.0.0" },
            { "tag_name": "v4.0.1-beta.1", "draft": false, "prerelease": true, "body": "v4-pre", "html_url": "https://example.com/4.0.1-beta.1" }
        ]);
        let stable = pick_v2_release(&releases, false).expect("pick stable v4");
        assert_eq!(stable.0, "4.0.0");
        assert!(!stable.3);
        let pre = pick_v2_release(&releases, true).expect("pick pre v4");
        assert_eq!(pre.0, "4.0.1-beta.1");
        assert!(pre.3);
    }

    #[test]
    fn r2_manifest_uses_inline_notes_or_fetches_github_tag_body() {
        let with_notes = format!(
            "{{\"version\":\"4.2.0\",\"file\":\"v2/EfootballBot-4.2.0.exe\",\"size\":1234,\"sha256\":\"{}\",\"notes\":\"## 更新内容\\n- 改进更新页\"}}",
            "a".repeat(64)
        );
        let info = check_update_sources(
            "4.1.6".into(),
            "https://test.invalid",
            "owner/repo",
            false,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest.json" => Ok(with_notes.clone()),
                other => Err(format!("unexpected url: {other}")),
            },
        )
        .unwrap();
        assert!(info.notes.contains("改进更新页"));
        assert_eq!(
            info.release_url.as_deref(),
            Some("https://github.com/owner/repo/releases/tag/v4.2.0")
        );

        let without_notes = format!(
            r#"{{"version":"4.2.0","file":"v2/EfootballBot-4.2.0.exe","size":1234,"sha256":"{}"}}"#,
            "b".repeat(64)
        );
        let mut enriched = check_update_sources(
            "4.1.6".into(),
            "https://test.invalid",
            "owner/repo",
            false,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest.json" => Ok(without_notes.clone()),
                other => Err(format!("unexpected url: {other}")),
            },
        )
        .unwrap();
        enrich_r2_release_notes(&mut enriched, "owner/repo", |url, _| match url {
            "https://api.github.com/repos/owner/repo/releases/tags/v4.2.0" => {
                Ok("{\"body\":\"### 修复\\n- 维护守卫联动\"}".into())
            }
            other => Err(format!("unexpected url: {other}")),
        });
        assert!(enriched.notes.contains("维护守卫联动"));
    }

    #[test]
    fn update_base_rejects_authority_confusion() {
        for url in [
            "http://localhost:80@example.com/v2",
            "http://127.0.0.1:80@example.com/v2",
            "http://[::1]:80@example.com/v2",
            "https://user:secret@example.com/v2",
            "https://",
            "http://localhost:bogus/v2",
        ] {
            assert!(!is_allowed_update_base(url), "unexpected allowed update base: {url}");
        }
        for url in ["https://example.com/v2", "http://localhost:8080/v2", "http://127.0.0.1:8080", "http://[::1]:8080"] {
            assert!(is_allowed_update_base(url), "unexpected rejected update base: {url}");
        }
    }

    #[test]
    fn update_base_rejects_non_loopback_http_and_zip_cap_rejects_oversized_entry() {
        assert!(is_allowed_update_base("https://example.com/v2"));
        assert!(is_allowed_update_base("http://127.0.0.1:8080/v2"));
        assert!(is_allowed_update_base("http://localhost:9000"));
        assert!(is_allowed_update_base("http://[::1]:9000"));
        assert!(!is_allowed_update_base("http://attacker.example/v2"));
        assert!(!is_allowed_update_base("ftp://example.com/v2"));

        let dir = std::env::temp_dir().join(format!("v2-upd-zipcap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("small.zip");
        let out_dir = dir.join("out");
        {
            use std::io::Write;
            let file = fs::File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("payload.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&vec![0u8; 2048]).unwrap();
            writer.finish().unwrap();
        }
        let err = extract_update_zip_capped(&zip_path, &out_dir, 512).unwrap_err();
        assert!(err.contains("上限"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn r2_update_with_release_url_is_allowed_to_apply() {
        let sha = "a".repeat(64);
        let r2_info = UpdateInfo {
            available: true,
            can_install: true,
            release_url: Some("https://github.com/owner/repo/releases/tag/v4.2.5".into()),
            current_version: "4.2.1".into(),
            latest_version: "4.2.5".into(),
            is_prerelease: false,
            channel: "v2".into(),
            notes: "notes".into(),
            source: "R2（v2 清单）".into(),
            download_url: "https://example.invalid/v2/EfootballBot-4.2.5.exe".into(),
            size: Some(1234),
            expected_sha256: Some(sha.clone()),
            accelerated: false,
            accelerated_domains: 0,
        };
        assert_eq!(validate_apply_target(&r2_info).unwrap(), sha);

        let gh_fallback = UpdateInfo {
            can_install: false,
            source: "GitHub Releases（v2 兜底）".into(),
            download_url: String::new(),
            expected_sha256: None,
            ..r2_info
        };
        let err = validate_apply_target(&gh_fallback).unwrap_err();
        assert!(err.contains("GitHub 兜底通道"));
    }
}
