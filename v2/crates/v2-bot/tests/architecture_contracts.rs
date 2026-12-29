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
    assert_eq!(default_receipt.submitted_at_ms, 0);

    let receipt = contracts::InputReceipt {
        submitted: true,
        accepted: false,
        sequence: 42,
        submitted_at_ms: 123_456,
    };
    let value = serde_json::to_value(receipt).expect("serialize InputReceipt");
    assert_eq!(
        value,
        serde_json::json!({
            "submitted": true,
            "accepted": false,
            "sequence": 42,
            "submitted_at_ms": 123456,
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
