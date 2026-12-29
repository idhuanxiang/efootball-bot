use v2_bot::{contracts, popup_brain, scenario, BotAction, DecisionReason, InputReceipt, Observation, PopupButton};

#[test]
fn popup_button_is_the_single_shared_contract_type() {
    let button: PopupButton = PopupButton {
        label: "继续".into(),
        is_confirm: true,
        center_x: 0.5,
        center_y: 0.92,
        w: 0.3,
        h: 0.05,
        luma: 220,
        accent: 0.9,
    };
    let as_contract: contracts::PopupButton = button.clone();
    let as_popup_reexport: popup_brain::PopupButton = as_contract.clone();
    let mut observation = Observation::default();
    observation.popup_buttons.push(as_popup_reexport);
    assert_eq!(observation.popup_buttons.as_slice(), &[button]);
}

#[test]
fn decision_reason_reexports_are_identical_and_serialize_compatibly() {
    let reason: DecisionReason = DecisionReason::new("code_x", Some("page_y"), "short detail");
    let as_contract: contracts::DecisionReason = reason;
    let as_scenario_reexport: scenario::DecisionReason = as_contract;
    assert_eq!(as_scenario_reexport, reason);

    let with_page = serde_json::to_value(reason).expect("serialize DecisionReason with page");
    assert_eq!(
        with_page,
        serde_json::json!({
            "code": "code_x",
            "page": "page_y",
            "detail": "short detail",
        })
    );

    let without_page = serde_json::to_value(DecisionReason::new("code_z", None, "none detail"))
        .expect("serialize DecisionReason without page");
    assert_eq!(
        without_page,
        serde_json::json!({
            "code": "code_z",
            "page": null,
            "detail": "none detail",
        })
    );
}

#[test]
fn input_receipt_defaults_and_json_contract() {
    let default_receipt = InputReceipt::default();
    assert!(!default_receipt.submitted);
    assert!(!default_receipt.accepted);
    assert_eq!(default_receipt.sequence, 0);
    assert_eq!(default_receipt.request_frame, 0);
    assert_eq!(default_receipt.requested_at_ms, 0);
    assert_eq!(default_receipt.submitted_at_ms, 0);
    assert_eq!(default_receipt.session_id, 0);
    assert_eq!(default_receipt.proxy_read, None);
    assert_eq!(default_receipt.pad_sequence, None);
    assert_eq!(default_receipt.game_observed_frame, None);
    assert_eq!(default_receipt.game_changed, None);

    let receipt = contracts::InputReceipt {
        submitted: true,
        accepted: false,
        sequence: 42,
        request_frame: 88,
        requested_at_ms: 123_400,
        submitted_at_ms: 123_456,
        session_id: 7,
        proxy_read: Some(true),
        pad_sequence: Some(12),
        game_observed_frame: Some(99),
        game_changed: None,
    };
    let value = serde_json::to_value(receipt).expect("serialize InputReceipt");
    assert_eq!(
        value,
        serde_json::json!({
            "submitted": true,
            "accepted": false,
            "sequence": 42,
            "request_frame": 88,
            "requested_at_ms": 123400,
            "submitted_at_ms": 123456,
            "session_id": 7,
            "proxy_read": true,
            "pad_sequence": 12,
            "game_observed_frame": 99,
            "game_changed": null,
        })
    );
}

#[test]
fn popup_button_flows_from_observation_into_popup_brain() {
    let mut observation = Observation::default();
    observation.popup_buttons.push(contracts::PopupButton {
        label: "ok".into(),
        is_confirm: true,
        center_x: 0.5,
        center_y: 0.65,
        w: 0.14,
        h: 0.05,
        luma: 240,
        accent: 0.85,
    });
    let mut brain = popup_brain::PopupBrain::new();
    let action = brain.decide(&observation);
    assert_ne!(action, BotAction::Back, "focused OK button must not trigger Back");
}

#[test]
fn scenario_trait_dispatch_preserves_screen_labels_and_defaults() {
    use v2_bot::match_brain::PageKind;
    use v2_bot::Word;

    let word = |text: &str, x: f32, y: f32| Word {
        text: text.to_string(),
        x,
        y,
        w: 0.1,
        h: 0.03,
        score: 0.95,
    };

    let scenarios = v2_bot::scenarios::all_scenarios();
    let find = |id: &str| {
        scenarios
            .iter()
            .find(|s| s.id() == id)
            .unwrap_or_else(|| panic!("missing scenario {id}"))
    };

    // Weekly screen label on HasConfirm only allows the 6 popup kinds, not EventsList.
    let weekly_list = Observation {
        words: vec![word("对阵AI", 0.2, 0.1), word("对阵玩家", 0.45, 0.1)],
        ..Default::default()
    };
    let weekly = find("intlweekly");
    assert_eq!(weekly.describe_screen(PageKind::HasConfirm, &weekly_list), None);
    assert_eq!(
        weekly.describe_screen(PageKind::Unknown, &weekly_list),
        Some("每周活动·活动列表")
    );
    assert!(!weekly.goal_completed());
    assert!(!weekly.is_pause_without_skip(&Observation::default()));

    // Stud describes contract list on MainMenu/Unknown, while MyLeague swaptest stays None.
    let mut contract_list = Observation {
        words: vec![
            word("普通球员", 0.15, 0.10),
            word("筛选", 0.65, 0.90),
            word("排序", 0.78, 0.90),
            word("返回", 0.10, 0.90),
        ],
        ..Default::default()
    };
    contract_list.probes.has_pixels = true;
    let stud_buy = find("intlstudbuy");
    assert_eq!(
        stud_buy.describe_screen(PageKind::Unknown, &contract_list),
        Some("技巧工坊·标准球员列表")
    );
    assert_eq!(stud_buy.describe_screen(PageKind::InMatch, &contract_list), None);

    let swap_obs = Observation {
        words: vec![word("整体实力", 0.70, 0.15), word("替补球员", 0.15, 0.40)],
        ..Default::default()
    };
    assert_eq!(find("intlswaptest").describe_screen(PageKind::Unknown, &swap_obs), None);

    // Non-owning scenarios return false for pause/rating overrides.
    let ladder = find("intlladder");
    assert!(!ladder.is_pause_without_skip(&Observation::default()));
    assert!(!ladder.is_rating_receipt_override(&Observation::default()));
    assert!(!find("intl").is_rating_receipt_override(&Observation::default()));
}

#[cfg(windows)]
fn run_rust_arch_guard(repo_root: &std::path::Path) -> std::process::Output {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script = manifest_dir.join("../../../tools/arch-guard/rust-arch-guard.ps1");
    std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script.to_str().expect("utf-8 script path"),
            "-RepoRoot",
            repo_root.to_str().expect("utf-8 repo root path"),
        ])
        .output()
        .expect("failed to execute rust-arch-guard.ps1")
}

#[cfg(windows)]
fn write_clean_guard_mirror(root: &std::path::Path) {
    let files = [
        ("docs/MODULES.md", "# v2"),
        ("docs/MODULES-legacy-csharp.md", "# legacy"),
        ("tools/arch-guard/arch-guard.ps1", "# legacy guard"),
        ("v2/crates/v2-bot/src/contracts.rs", "pub struct PopupButton;"),
        ("v2/crates/v2-bot/src/perception.rs", "use crate::contracts::PopupButton;"),
        ("v2/crates/v2-bot/src/screen_predicates.rs", "pub fn pure() -> bool { true }"),
        ("v2/crates/v2-bot/src/post_match.rs", "pub fn pm() -> bool { crate::screen_predicates::pure() }"),
        ("v2/crates/v2-bot/src/engine.rs", "pub fn run() {}"),
        ("v2/crates/v2-bot/src/engine/side_channels.rs", "pub fn poll() {}"),
        (
            "v2/crates/v2-bot/src/scenarios/my_league.rs",
            "pub fn check() -> bool { let _ = crate::scenarios::weekly::classify_weekly; true }",
        ),
        (
            "v2/crates/v2-vision/src/lib.rs",
            "pub use vision_core::infer::YOLO_CLASSES_11; fn compatible_yolo_classes() {}",
        ),
    ];
    for (rel, content) in files {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn rust_arch_guard_passes_on_real_repo() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.join("../../..");
    let output = run_rust_arch_guard(&repo_root);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "rust-arch-guard.ps1 failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}

#[cfg(windows)]
#[test]
fn rust_arch_guard_blocks_injected_violations_and_ignores_comments() {
    let make_dir = |tag: &str| {
        let dir = std::env::temp_dir().join(format!(
            "rust-arch-guard-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_clean_guard_mirror(&dir);
        dir
    };

    // Baseline mirror + comment-only mention must pass.
    let comment_dir = make_dir("comment");
    std::fs::write(
        comment_dir.join("v2/crates/v2-bot/src/scenarios/my_league.rs"),
        "// crate::scenarios::weekly::WeeklyScenario::new()\n/* crate::scenarios::weekly::foo() */\npub fn ok() {}\n",
    )
    .unwrap();
    let comment_out = run_rust_arch_guard(&comment_dir);
    let _ = std::fs::remove_dir_all(&comment_dir);
    assert!(
        comment_out.status.success(),
        "comment-only mention must not fail: {}",
        String::from_utf8_lossy(&comment_out.stdout)
    );

    let cases = [
        (
            "contracts",
            "v2/crates/v2-bot/src/contracts.rs",
            "use crate::scenarios::weekly;",
            "RUST-ARCH-CONTRACTS-LEAF",
        ),
        (
            "perception_cycle",
            "v2/crates/v2-bot/src/perception.rs",
            "use crate::popup_brain::PopupButton;",
            "RUST-ARCH-NO-PERCEPTION-POPUP-CYCLE",
        ),
        (
            "post_match",
            "v2/crates/v2-bot/src/post_match.rs",
            "let _ = crate::scenarios::weekly::classify_weekly;",
            "RUST-ARCH-POST-MATCH-NO-SCENARIO",
        ),
        (
            "cross_scenario_new",
            "v2/crates/v2-bot/src/scenarios/my_league.rs",
            "let _ = crate::scenarios::weekly::WeeklyScenario::new();",
            "RUST-ARCH-SCENARIO-NO-CROSS-WRITE",
        ),
        (
            "cross_scenario_symbol",
            "v2/crates/v2-bot/src/scenarios/my_league.rs",
            "let _ = crate::scenarios::weekly::foo();",
            "RUST-ARCH-SCENARIO-NO-CROSS-WRITE",
        ),
        (
            "cross_scenario_nested",
            "v2/crates/v2-bot/src/scenarios/my_league/nested/navigation.rs",
            "let _ = crate::scenarios::weekly::WeeklyScenario::new();",
            "RUST-ARCH-SCENARIO-NO-CROSS-WRITE",
        ),
        (
            "engine_weekly",
            "v2/crates/v2-bot/src/engine.rs",
            "let _ = crate::scenarios::weekly::is_pause_without_skip(obs);",
            "RUST-ARCH-ENGINE-TRAIT-DISPATCH",
        ),
        (
            "engine_after_cfg_test_use",
            "v2/crates/v2-bot/src/engine.rs",
            "#[cfg(test)]\nuse progress::stall_observation;\nfn prod() { let _ = crate::scenarios::weekly::is_pause_without_skip(obs); }",
            "RUST-ARCH-ENGINE-TRAIT-DISPATCH",
        ),
        (
            "vision_legacy9",
            "v2/crates/v2-vision/src/lib.rs",
            "pub use vision_core::infer::{YOLO_CLASSES, YOLO_CLASSES_11}; fn compatible_yolo_classes() {}",
            "RUST-ARCH-VISION-11-CLASS-ONLY",
        ),
    ];

    for (tag, rel, body, expected_rule) in cases {
        let dir = make_dir(tag);
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        let output = run_rust_arch_guard(&dir);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !output.status.success(),
            "case {tag} should have been rejected by rust-arch-guard.ps1"
        );
        assert!(
            stdout.contains(expected_rule) || stderr.contains(expected_rule),
            "case {tag} expected rule {expected_rule}, got:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
}
