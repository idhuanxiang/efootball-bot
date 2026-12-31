use super::StudScenario;
use crate::Scenario;
use crate::{Observation, Word};

fn w(text: &str) -> Word {
    Word {
        text: text.to_string(),
        x: 0.1,
        y: 0.1,
        w: 0.2,
        h: 0.05,
        score: 0.9,
    }
}

fn obs(texts: &[&str]) -> Observation {
    Observation {
        words: texts.iter().map(|t| w(t)).collect(),
        ..Default::default()
    }
}

fn contract_detail(gk: bool) -> Observation {
    let mut o = obs(&["商品详情", "签下"]);
    o.probes.has_pixels = true;
    o.words.push(Word { text: if gk { "GK" } else { "SS" }.into(),
        x: 0.312, y: 0.207, w: 0.033, h: 0.034, score: 0.98 });
    o
}

fn detail_frame(purchase: bool) -> Observation {
    let mut o = obs(&["球员动作", "切换显示", "能力点", "卡牌类型"]);
    o.words[0].x = 0.28; o.words[0].y = 0.92; o.words[0].w = 0.07;
    o.words[1].x = 0.55; o.words[1].y = 0.92; o.words[1].w = 0.08;
    o.probes.has_pixels = true;
    if purchase {
        o.probes.blue_advance_button = true;
        let mut left = w("下-"); left.x = 0.87; left.y = 0.92; left.w = 0.02;
        let mut right = w("步"); right.x = 0.90; right.y = 0.92; right.w = 0.02;
        o.words.extend([left,right]);
    } else {
        let mut back = w("返回"); back.x = 0.07; back.y = 0.92; back.w = 0.04;
        o.words.push(back);
    }
    o
}

#[test]
fn release_replay_stud_purchase_split_next_is_owned_and_advances_without_generic_footer() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let o = detail_frame(true);
    assert_eq!(super::classify_stud(&o), super::StudScreen::PostAcquireDetail);
    let mut s = StudScenario::buy();
    s.ensure_cfg(&cfg);
    let remaining = (s.gk_left, s.outfield_left);
    assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
    assert_eq!((s.gk_left, s.outfield_left), remaining);
    s.phase = super::Phase::BuyPostAcquire;
    assert!(s.suppress_popup_brain(&o));
    let mut engine = crate::engine::BotEngine::new(cfg);
    engine.register(Box::new(s));
    assert_eq!(engine.active_scenario_id(), Some("intlstudbuy"));
    assert_eq!(*engine.tick(&o).inner(), BotAction::Confirm);
    let mut wrong = detail_frame(true);
    wrong.probes.blue_advance_button = false;
    assert_ne!(super::classify_stud(&wrong), super::StudScreen::PostAcquireDetail);
    let mut wrong = detail_frame(true);
    wrong.words.push(w("付款确认"));
    assert_eq!(super::classify_stud(&wrong), super::StudScreen::PaymentConfirm);
    let mut wrong = detail_frame(true);
    wrong.words[0].y = 0.2;
    assert_ne!(super::classify_stud(&wrong), super::StudScreen::PostAcquireDetail);
    assert_eq!(super::classify_stud(&detail_frame(false)), super::StudScreen::TrainingPlayerDetail);
}

// v4.1.4 field report: Tiny did not provide both small capacity-header
// tokens on the owned-player list although card boxes were present. The
// same layout and footer are present on the checked-in stud screenshots.
fn training_list_without_capacity() -> Observation {
    let mut o = obs(&[]);
    o.probes.has_pixels = true;
    for (label, x, y) in [("球员", 0.081, 0.087), ("返回", 0.086, 0.925),
                          ("动作", 0.284, 0.925), ("切换显示", 0.552, 0.925),
                          ("等级1/49", 0.196, 0.285)] {
        let mut word = w(label);
        word.x = x; word.y = y; word.w = 0.055; word.h = 0.024;
        o.words.push(word);
    }
    o.detects.push(crate::Detect { c: 0, s: 0.974, x: 0.084, y: 0.213,
        w: 0.094, h: 0.111 });
    o.detects.push(crate::Detect { c: 0, s: 0.976, x: 0.517, y: 0.545,
        w: 0.093, h: 0.110 });
    o
}

#[test]
fn release_replay_stud_training_missing_capacity_header_keeps_list_and_quota() {
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.skill_card_count = 10;
    cfg.stud_training.skill_card_all = false;
    let list = training_list_without_capacity();
    assert_eq!(super::classify_stud(&list), super::StudScreen::Unknown);
    assert_eq!(super::classify_training_stud(&list), super::StudScreen::SquadList);
    assert!(super::owns_training_menu(&list));
    assert_eq!(super::read_visible_player_count(&list), None);
    // Startup on owned list still goes through filters, not direct skill spend.
    let mut s = StudScenario::train();
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(300));
    assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
    assert_eq!(s.phase, super::Phase::TrainOpenFilter);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
    assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
    // An early detail after applying filters goes back once, then the
    // recognized list initializes its index and continues with X at detail.
    let mut s = StudScenario::train();
    s.ensure_cfg(&cfg);
    s.phase = super::Phase::TrainApplied;
    let detail = detail_frame(false);
    assert_eq!(s.step(&detail, &cfg), BotAction::Back);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
    assert_eq!(s.phase, super::Phase::TrainPickPlayer);
    assert_eq!(s.train_remaining, 10);
    assert_eq!(s.trained_runs, 0);
    assert_eq!(s.step(&detail, &cfg), BotAction::Wait(300));
    let mut engine = crate::engine::BotEngine::new(cfg);
    engine.register(Box::new(s));
    assert_eq!(*engine.tick(&detail).inner(), BotAction::PressX);
}

#[test]
fn release_replay_stud_training_ignored_x_is_bounded() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let list = training_list_without_capacity();
    let mut s = StudScenario::train();
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(300));
    for _ in 0..2 {
        assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
    }
    assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
    assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
    assert!(s.should_stop());
    assert_eq!(s.aborted_reason(), Some("球员列表动作菜单未打开"));
}

#[test]
fn release_replay_stud_training_list_fallback_rejects_overlay_detail_or_incomplete_frame() {
    let mut list = training_list_without_capacity();
    list.evidence_stale = true;
    assert!(!super::verified_training_squad_list(&list));
    list.evidence_stale = false;
    list.mostly_black = true;
    assert!(!super::verified_training_squad_list(&list));
    list.mostly_black = false;
    list.probes.dialog_panel_on_black = true;
    assert!(!super::verified_training_squad_list(&list));
    assert!(!super::verified_training_squad_list(&detail_frame(false)));
    assert!(!super::verified_training_squad_list(&detail_frame(true)));
    let mut no_card = training_list_without_capacity();
    no_card.detects.clear();
    assert!(!super::verified_training_squad_list(&no_card));
    let mut overlay = training_list_without_capacity();
    let mut words = overlay.words.clone();
    words.push(w("选择视图"));
    words.push(w("取消"));
    overlay.replace_words(words);
    assert!(!super::verified_training_squad_list(&overlay));
    let mut buy = training_list_without_capacity();
    let mut words = buy.words.clone();
    words.push(w("普通球员"));
    buy.replace_words(words);
    assert!(!super::verified_training_squad_list(&buy));
}

#[test]
fn release_replay_stud_training_detail_footer_alone_is_not_ready() {
    use crate::BotAction;
    let mut s = StudScenario::train();
    s.phase = super::Phase::TrainGoPlayers;
    let cfg = v2_core::AppConfig::default();
    let mut transition = detail_frame(false);
    let words = transition.words.iter().filter(|w| w.text != "能力点" && w.text != "卡牌类型").cloned().collect();
    transition.replace_words(words);
    assert_eq!(super::classify_stud(&transition), super::StudScreen::TrainingPlayerDetail);
    assert_eq!(super::classify_training_stud(&transition), super::StudScreen::Unknown);
    assert!(!super::owns_training_menu(&transition));
    assert!(matches!(s.step(&transition, &cfg), BotAction::Wait(_)));
}

#[test]
#[ignore = "requires local screenshot and OCR model assets"]
fn actual_training_list_missing_capacity_and_transition_both_tiers() {
    use crate::{BotAction, popup_brain::PopupBrain, probes::compute_screen_probes};
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Frame, Ep, Vision, VisionOptions,
        YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let model = root.join("src/EfootballBot/models");
    let samples = root.join("tests/EfootballBot.Tests/TestData/stud");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut v = Vision::from_models_dir(&model, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
        let mut read = |path: &std::path::Path| {
            let (bgra,w,h)=load_image_bgra(path).unwrap();
            let frame=Frame{bgra,w,h,stride:w*4,dbg:String::new()};
            let words=v.recognize(&frame.as_bgra()).unwrap();
            let detects=v.detect(&frame.as_bgra(),YOLO_DEFAULT_SCORE_THRESH,YOLO_DEFAULT_IOU_THRESH).unwrap();
            let mut o=Observation{probes:compute_screen_probes(&frame,&words),
                mostly_black:frame.mostly_black(),width:w,height:h,words,detects,..Default::default()};
            PopupBrain::observe_buttons(&mut o,&frame);
            o
        };
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.skill_card_count = 10;
        for name in ["stud_15_squad_list.png", "stud_25_squad_after_filter.png"] {
            let mut list=read(&samples.join(name));
            let words = list.words.iter().filter(|w| !(w.y < 0.18 && w.x > 0.5)).cloned().collect();
            list.replace_words(words);
            assert!(super::verified_training_squad_list(&list), "{tier:?} {name}");
            assert_eq!(super::classify_training_stud(&list), super::StudScreen::SquadList);
            assert!(super::owns_training_menu(&list));
            let mut s = StudScenario::train();
            s.ensure_cfg(&cfg);
            s.phase = super::Phase::TrainApplied;
            assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
            assert_eq!(s.train_remaining, 10);
        }
        if let Some(files) = std::env::var_os("EFB_SKILL_RESULTS") {
            let mut s = StudScenario::train();
            s.ensure_cfg(&cfg);
            for (index, path) in std::env::split_paths(&files).enumerate() {
                let o = read(&path);
                s.begin_card();
                s.phase = super::Phase::TrainSkillResult;
                s.skill_result_recorded = false;
                let mut weak = o.clone();
                weak.replace_words(vec![w("技巧训练")]);
                assert!(super::expected_skill_ok(&weak), "{tier:?} {index} missing physical OK");
                s.transaction_sent_at = Some(std::time::Instant::now());
                assert!(super::expected_skill_ok(&o), "{tier:?} missing result panel");
                println!("{tier:?} result {}x{} card {}", o.width, o.height, index + 1);
                assert!(s.step(&o, &cfg).is_confirm());
                assert_eq!(s.step(&o, &cfg), BotAction::Wait(300));
                assert!(s.step(&o, &cfg).is_confirm());
                assert_eq!(s.skill_results.values().sum::<i32>(), index as i32 + 1);
            }
        }
        if let Ok(path) = std::env::var("STUD_REPLAY_TRANSITION") {
            let transition = read(std::path::Path::new(&path));
            assert_ne!(super::classify_training_stud(&transition), super::StudScreen::TrainingPlayerDetail, "{tier:?}");
            assert!(!super::owns_training_menu(&transition), "{tier:?}");
        }
    }
}

#[test]
fn release_replay_stud_training_filter_done_needs_current_focus_before_confirm() {
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.skill_card_count = 10;
    let mut filter = obs(&["筛选", "俱乐部球队", "完成"]);
    filter.probes.has_pixels = true;
    filter.words[2].x = 0.47;
    filter.words[2].y = 0.92;
    filter.words[2].w = 0.06;
    filter.words[2].h = 0.02;
    let mut s = StudScenario::train();
    s.ensure_cfg(&cfg);
    s.phase = super::Phase::TrainFilterComplete;
    assert_eq!(s.step(&filter, &cfg), BotAction::DpadDown);
    assert_eq!(s.phase, super::Phase::TrainFilterComplete);
    filter.probes.stud_filter_focus_y = Some(0.93);
    assert_eq!(*s.step(&filter, &cfg).inner(), BotAction::Confirm);
    assert_eq!(s.phase, super::Phase::TrainApplied);
    assert!(matches!(s.step(&training_list_without_capacity(), &cfg), BotAction::Wait(_)));
    assert_eq!(s.phase, super::Phase::TrainPickPlayer);
}

#[test]
fn release_replay_stud_training_rejoins_filtered_list_and_dispatches_x_from_player_detail() {
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.skill_card_count = 1;
    let o = detail_frame(false);
    assert!(super::owns_training_menu(&o));
    let mut s = StudScenario::train();
    s.ensure_cfg(&cfg);
    assert_eq!(s.step(&o, &cfg), BotAction::Back);
    assert_eq!(s.trained_runs, 0);
    assert_eq!(s.step(&detail_frame(true), &cfg), BotAction::Confirm);
    assert_eq!(s.trained_runs, 0);
    s.phase = super::Phase::TrainApplied;
    assert_eq!(s.step(&o, &cfg), BotAction::Back);
    assert_eq!(s.phase, super::Phase::TrainApplied);
    let list = obs(&["储备球员", "数量"]);
    assert!(matches!(s.step(&list, &cfg), BotAction::Wait(_)));
    assert_eq!(s.phase, super::Phase::TrainPickPlayer);
    assert!(matches!(s.step(&o, &cfg), BotAction::Wait(_)));
    assert_eq!(s.phase, super::Phase::TrainPlayerDetail);
    let mut engine = crate::engine::BotEngine::new(cfg);
    engine.register(Box::new(s));
    assert_eq!(engine.active_scenario_id(), Some("intlstudtrain"));
    assert_eq!(*engine.tick(&o).inner(), BotAction::PressX);
}

#[test]
fn release_replay_stud_purchase_receipt_detail_list_chain_counts_once() {
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 1;
    let mut s = StudScenario::buy();
    s.ensure_cfg(&cfg);
    s.buying_gk = false;
    s.phase = super::Phase::BuyAcquired;
    s.transaction_sent_at = Some(std::time::Instant::now());
    let mut receipt = obs(&["获得", "OK", "在我的球队球员查看新球员"]);
    receipt.probes.has_pixels = true;
    assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
    assert_eq!(s.outfield_left, 0);
    s.step(&receipt, &cfg);
    s.step(&receipt, &cfg);
    assert_eq!(s.outfield_left, 0);
    let detail = detail_frame(true);
    if s.phase == super::Phase::BuyAcquired {
        s.step(&detail, &cfg);
    }
    assert_eq!(s.step(&detail, &cfg), BotAction::Confirm);
    let list = obs(&["普通球员", "排序", "筛选"]);
    s.step(&list, &cfg);
    assert!(s.should_stop());
    assert!(s.goal_completed());
}

fn stock_frame(right: &str) -> Observation {
    let mut o = obs(&["技巧训练", "附加技巧", "技巧列表"]);
    o.probes.has_pixels = true;
    let mut left = w("40"); left.x = 0.59; left.y = 0.055; left.w = 0.028;
    let mut random = w(right); random.x = 0.72; random.y = 0.055; random.w = 0.02;
    o.words.extend([left, random]);
    o
}

#[test]
fn release_replay_stud_expected_result_without_description_or_header() {
    let cfg = v2_core::AppConfig::default();
    let mut s = StudScenario::train();
    s.ensure_cfg(&cfg);
    s.phase = super::Phase::TrainSkillResult;
    s.transaction_sent_at = Some(std::time::Instant::now());
    let mut o = obs(&["假摔", "OK"]);
    for (word, y) in o.words.iter_mut().zip([0.54, 0.78]) {
        word.x = 0.4;
        word.y = y;
    }
    o.probes.has_pixels = true;
    assert!(!s.step(&o, &cfg).is_confirm());
    o.probes.stud_skill_panel = true;
    for label in ["取消", "付款确认", "执行训练课", "奖励"] {
        assert!(!s.step(&o.with_additional_words([w(label)]), &cfg).is_confirm());
    }
    assert!(s.step(&o, &cfg).is_confirm());
    assert_eq!(s.skill_results.values().sum::<i32>(), 1);
}

#[test]
fn release_replay_stud_late_payment() {
    use super::{Phase, StudScreen};
    let mut s = StudScenario::buy();
    let o = contract_detail(false);
    assert!(s.buy_detail(StudScreen::ContractDetail, &o).is_confirm());
    assert!(s.expects_free_payment());
    assert!(!s.buy_payment(StudScreen::ContractDetail, &o).is_confirm());
    assert_eq!(s.phase, Phase::BuyPayment);
    assert!(!s.buy_payment(StudScreen::PaymentConfirm, &o).is_confirm());
}

fn transaction_words(training: bool) -> Vec<Word> {
    let at = |text, x, y, w, h| Word { text: String::from(text), x, y, w, h, score: 0.96 };
    vec![
        at(if training { "执行训练课" } else { "付款确认" }, 0.43, 0.326, 0.14, 0.042),
        at(if training { "将使用随机技巧代币" } else { "使用GP签下这名球员" },
            0.39, 0.434, 0.24, 0.021),
        at(if training { "×1" } else { "0" }, 0.50, 0.537, 0.025, 0.027),
        at("取消", 0.485, 0.636, 0.035, 0.030),
    ]
}

#[test]
fn release_replay_stud_noisy_gp_amount_needs_an_independent_zero() {
    use crate::probes::{compute_screen_probes, recover_free_gp_focus};
    use v2_vision::{load_image_bgra, Frame};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/EfootballBot.Tests/TestData/stud/stud_09_payment.png");
    let (bgra, w, h) = load_image_bgra(&path).unwrap();
    let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
    let mut words = transaction_words(false);
    let digit = words[2].clone();

    // Tiny can merge the GP icon and digit. Small sometimes splits "G" and ")0".
    for label in ["G₀", "₀", "GP₀", "G ₀", "G O", "G∩", ")0"] {
        words[2].text = label.into();
        let mut noisy = words.clone();
        if label == ")0" || label == "₀" {
            noisy.push(Word { text: "G".into(), ..digit.clone() });
        }
        assert_eq!(compute_screen_probes(&frame, &noisy).stud_transaction_focus, None);
        let mut reads = 0;
        assert_eq!(recover_free_gp_focus(&frame, &noisy, |_| {
            reads += 1;
            Some(digit.clone())
        }), Some(false), "{label}");
        assert_eq!(reads, 1);
        assert_eq!(recover_free_gp_focus(&frame, &noisy, |_| None), None);
        for (text, score) in [("0", 0.84), ("O", 0.99), ("₀", 0.99), ("1", 0.99), ("10", 0.99)] {
            assert_eq!(recover_free_gp_focus(&frame, &noisy, |_| {
                Some(Word { text: text.into(), score, ..digit.clone() })
            }), None, "{label} / {text}");
        }
        for extra in ["0", "₀", ")0", "1", "10", "G∩"] {
            let mut conflict = noisy.clone();
            conflict.push(Word { text: extra.into(), ..digit.clone() });
            assert_eq!(recover_free_gp_focus(&frame, &conflict, |_| panic!("conflicting amount")), None);
        }
    }
    for label in ["G₁", "G1₀", "G₀0", "G00", ")10", "₀₀", "G1", "G-0", "10GP", "G 1 0", "0 0", "⑤O"] {
        words[2].text = label.into();
        assert_eq!(recover_free_gp_focus(&frame, &words, |_| panic!("unsafe reread: {label}")), None);
    }
}

#[test]
fn release_replay_stud_public_transactions_require_intent_and_current_focus() {
    use crate::probes::compute_screen_probes;
    use v2_vision::{load_image_bgra, Frame};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/EfootballBot.Tests/TestData/stud");
    for (training, name) in [(false, "stud_09_payment.png"), (true, "stud_32_skill_confirm.png")] {
        let (bgra, w, h) = load_image_bgra(&root.join(name)).unwrap();
        let mut frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
        // OCR boxes are annotated to the actual public fixture. Its
        // native pixels prove the initial blue cancel state.
        let words = transaction_words(training);
        if !training {
            let mut incomplete = words.clone();
            let zero = incomplete.remove(2);
            let recover = |text: &str| crate::probes::recover_free_gp_focus(&frame, &incomplete,
                |_| Some(Word { text: text.into(), ..zero.clone() }));
            assert_eq!(recover("0"), Some(false));
            let mut partial = incomplete.clone();
            partial[0].text = "付款".into();
            partial[1].text = "使用GP签下".into();
            assert_eq!(crate::probes::recover_free_gp_focus(&frame, &partial,
                |_| Some(zero.clone())), Some(false));
            partial[1].text = "使用GP续约".into();
            assert_eq!(crate::probes::recover_free_gp_focus(&frame, &partial,
                |_| Some(zero.clone())), None);
            // Exercise the complete free purchase with actual public pixels
            // for Cancel, then a synthetic focus-only change preserving the
            // GP icon and amount ink. No real consumption or game input.
            let mut selected = Frame { bgra: frame.bgra.clone(), w, h, stride: w*4, dbg: String::new() };
            for y in h*51/100..h*585/1000 {
                for x in w*34/100..w*66/100 {
                    let i=((y*w+x)*4) as usize;
                    let px=&mut selected.bgra[i..i+4];
                    if px[0]>180 && px[1]>180 && px[2]>180 && px[0].abs_diff(px[2])<30 {
                        px.copy_from_slice(&[243,150,33,255]);
                    } else if px[0]<110 && px[1]<110 && px[2]<110 {
                        px.copy_from_slice(&[245,245,245,255]);
                    }
                }
            }
            for y in h*61/100..h*69/100 {
                for x in w*34/100..w*66/100 {
                    let i=((y*w+x)*4) as usize;
                    selected.bgra[i..i+4].copy_from_slice(&[245,245,245,255]);
                }
            }
            let mut first=Observation { words: incomplete.clone(), probes: compute_screen_probes(&frame, &incomplete), ..Default::default() };
            first.probes.stud_transaction_focus = recover("0");
            let mut after=Observation { words: incomplete.clone(), probes: compute_screen_probes(&selected, &incomplete), ..Default::default() };
            after.probes.stud_transaction_focus = crate::probes::recover_free_gp_focus(&selected,&incomplete,
                |_| Some(Word { text: "0".into(), ..zero.clone() }));
            assert_eq!(after.probes.stud_transaction_focus, Some(true));
            let mut cfg=v2_core::AppConfig::default();
            cfg.stud_training.buy_goalkeeper_count=0; cfg.stud_training.buy_outfield_count=1;
            let mut s=StudScenario::buy(); s.ensure_cfg(&cfg); s.buying_gk=false;
            s.phase=super::Phase::BuyPayment;
            let initial=s.remaining();
            assert_eq!(s.step(&first,&cfg),crate::BotAction::DpadUp.with_wait(500));
            assert_eq!(s.step(&first,&cfg),crate::BotAction::DpadUp.with_wait(500));
            after.evidence_stale=true;
            assert!(!s.step(&after,&cfg).is_confirm());
            after.evidence_stale=false;
            assert_eq!(s.step(&after,&cfg),crate::BotAction::Confirm);
            assert!(!s.step(&after,&cfg).is_confirm());
            assert_eq!(s.remaining(),initial);
            let mut receipt=obs(&["获得球员", "OK", "在我的球队球员查看新球员"]);
            receipt.probes.has_pixels=true;
            assert_eq!(s.step(&receipt,&cfg),crate::BotAction::Confirm);
            assert_eq!(s.outfield_left,0);
            let _=s.step(&receipt,&cfg);
            assert_eq!(s.outfield_left,0);
            // Three purchases on the same controller. The last frame has an
            // unreadable body and Cancel label, but the actual pixels are unchanged.
            cfg.stud_training.buy_outfield_count = 3;
            let mut chain = StudScenario::buy();
            chain.ensure_cfg(&cfg);
            chain.phase = super::Phase::BuyPick;
            let list = obs(&["普通球员", "排序", "筛选"]);
            for remaining in (0..3).rev() {
                if remaining < 2 {
                    chain.step(&list, &cfg);
                    chain.step(&list, &cfg);
                }
                for _ in 0..4 { chain.step(&list, &cfg); }
                assert!(matches!(chain.phase, super::Phase::BuyDetail));
                assert!(chain.step(&contract_detail(false), &cfg).is_confirm());
                let mut current = first.clone();
                if remaining == 0 {
                    let mut damaged = words.clone();
                    damaged[1].text = "使用GP整下这名球员".into();
                    damaged[3].text = "取洲".into();
                    current.replace_words(damaged);
                    current.probes = compute_screen_probes(&frame, &current.words);
                    assert_eq!(current.probes.stud_transaction_focus, None);
                    assert_eq!(crate::probes::recover_free_gp_focus(&frame, &current.words,
                        |_| Some(zero.clone())), None);
                    let brief = Word { text: "gp 签下 球员".into(), ..words[1].clone() };
                    let mut lines = [zero.clone(), brief, words[3].clone()].into_iter();
                    current.probes.stud_transaction_focus =
                        crate::probes::recover_free_gp_focus(&frame, &current.words, |_| lines.next());
                }
                assert_eq!(chain.step(&current, &cfg), crate::BotAction::DpadUp.with_wait(500));
                assert!(chain.step(&after, &cfg).is_confirm());
                assert!(!chain.step(&after, &cfg).is_confirm());
                assert!(chain.step(&receipt, &cfg).is_confirm());
                assert_eq!(chain.outfield_left, remaining);
            }
            let mut paid_pixels = Frame { bgra: frame.bgra.clone(), w, h, stride: w * 4, dbg: String::new() };
            for y in h*54/100..h*55/100 {
                let offset = (y * w + w*53/100) as usize * 4;
                paid_pixels.bgra[offset..offset+12].fill(0);
            }
            assert_eq!(crate::probes::recover_free_gp_focus(&paid_pixels, &incomplete,
                |_| panic!("extra digit must not be cropped away")), None);
            // The full pass says "0" with high confidence, but the physical
            // row has extra ink consistent with a nonzero or cropped amount.
            assert_eq!(compute_screen_probes(&paid_pixels, &words).stud_transaction_focus, None);
            for bad in ["O","Go","1","00","10","1,000","-0"] {
                assert_eq!(recover(bad), None);
            }
            for bad in ["10", "1,000", "-0", "０１", "100GP"] {
                let mut paid = words.clone();
                paid[2].text = bad.into();
                assert_eq!(compute_screen_probes(&frame, &paid).stud_transaction_focus, None);
                assert_eq!(crate::probes::recover_free_gp_focus(&frame, &paid, |_| panic!("paid reread")), None);
            }
        }
        assert_eq!(compute_screen_probes(&frame, &words).stud_transaction_focus,
            Some(false), "{name}");
        let mut wrong = words.clone();
        wrong[1].text = if training { "将使用选择技巧代币" } else { "消耗我的联赛积分" }.into();
        assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
        wrong = words.clone();
        wrong[2].text = "100".into();
        assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
        wrong = words.clone();
        wrong.push(wrong[2].clone());
        assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
        assert_eq!(compute_screen_probes(&frame, &words[..3]).stud_transaction_focus, None);
        // Simulated post-direction focus on the same public layout. Change
        // only the two button fills; no claim of a second live screenshot.
        for (ya, yb, color) in [(0.51, 0.585, [243,150,33,255]),
            (0.61, 0.69, [245,245,245,255])] {
            for y in (ya * h as f32) as usize..(yb * h as f32) as usize {
                for x in (w as usize * 34 / 100)..(w as usize * 66 / 100) {
                    let i = (y * w as usize + x) * 4;
                    frame.bgra[i..i+4].copy_from_slice(&color);
                }
            }
        }
        assert_eq!(compute_screen_probes(&frame, &words).stud_transaction_focus, if training { Some(true) } else { None }, "{name}");
        assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
    }
}

#[test]
fn release_replay_stud_transactions_do_not_retry_consume_or_count_ambiguous_results() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    for training in [false, true] {
        let mut s = if training { StudScenario::train() } else { StudScenario::buy() };
        s.ensure_cfg(&cfg);
        s.phase = if training { super::Phase::TrainSkillConfirm } else { super::Phase::BuyPayment };
        let mut o = Observation { words: transaction_words(training), ..Default::default() };
        o.probes.has_pixels = true;
        o.probes.stud_transaction_focus = Some(false);
        let before = (s.remaining(), s.trained_runs());
        assert_eq!(s.step(&o, &cfg), BotAction::DpadUp.with_wait(500));
        assert!(s.wants_fresh_ocr());
        assert!(s.seq.is_empty());
        assert_eq!(s.step(&o, &cfg), BotAction::DpadUp.with_wait(500));
        o.probes.stud_transaction_focus = None;
        assert_eq!(s.step(&o, &cfg), BotAction::Wait(350));
        o.probes.stud_transaction_focus = Some(true);
        o.evidence_stale = true;
        assert!(!s.step(&o, &cfg).is_confirm());
        o.evidence_stale = false;
        assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
        assert_eq!(s.step(&o, &cfg), BotAction::Wait(500));
        let wrong = if training { obs(&["技巧训练", "物品不足", "无法执行动作", "OK"]) }
            else { obs(&["获得奖励", "OK"]) };
        assert!(!s.step(&wrong, &cfg).is_confirm());
        assert_eq!((s.remaining(), s.trained_runs()), before);
        s.fast_forward_clock(std::time::Duration::from_secs(13));
        assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
        assert!(s.should_stop() && !s.goal_completed());
        assert_eq!((s.remaining(), s.trained_runs()), before);
    }
}

#[test]
fn release_replay_stud_prior_receipts_and_oscillating_focus_do_not_count() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let mut s = StudScenario::buy();
    s.ensure_cfg(&cfg);
    s.phase = super::Phase::BuyAcquired;
    let before = s.remaining();
    let mut generic = obs(&["获得奖励", "OK"]);
    generic.probes.has_pixels = true;
    assert!(!s.step(&generic, &cfg).is_confirm());
    let mut prior = obs(&["获得球员", "OK", "在我的球队球员查看新球员"]);
    prior.probes.has_pixels = true;
    assert_eq!(s.step(&prior, &cfg), BotAction::Confirm);
    assert_eq!(s.remaining(), before);
    let mut s = StudScenario::buy();
    s.ensure_cfg(&cfg);
    s.phase = super::Phase::BuyPayment;
    let mut o = Observation { words: transaction_words(false), ..Default::default() };
    o.probes.has_pixels = true;
    assert_eq!(s.step(&o, &cfg), BotAction::Wait(350));
    assert!(s.suppress_popup_brain(&obs(&[])));
    assert!(!s.step(&obs(&[]), &cfg).is_confirm());
    s.fast_forward_clock(std::time::Duration::from_secs(13));
    assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
    assert!(s.should_stop() && !s.goal_completed());
}

#[test]
fn release_replay_stud_skill_card_shortage_stops_without_input_or_completion() {
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.skill_card_count = 1;
    cfg.stud_training.skill_card_all = false;
    let mut zero = stock_frame("0");
    // Even queued input must be discarded before it can press A.
    let mut s = StudScenario::train();
    s.ensure_cfg(&cfg);
    s.phase = super::Phase::TrainSkillPage;
    s.seq.push(BotAction::Confirm);
    assert_eq!(super::random_skill_stock(&zero), Some(0));
    assert_eq!(s.step(&zero, &cfg), BotAction::Nothing);
    assert!(s.should_stop() && !s.goal_completed());
    assert_eq!(s.trained_runs(), 0);
    assert_eq!(s.train_remaining, 1);
    assert!(s.seq.is_empty());
    assert!(s.stop_reason().unwrap().contains("技能卡数量不足"));
    // A foreground error over the chooser is not a successful skill result.
    let mut shortage = obs(&["技巧训练", "选择要使用的物品", "无法执行动作", "物品不足。", "OK", "取消"]);
    shortage.probes.has_pixels = true;
    shortage.probes.dialog_panel_on_black = true;
    assert!(super::skill_card_shortage(&shortage));
    let mut scenario = StudScenario::train();
    scenario.phase = super::Phase::TrainSkillConfirm;
    let mut bot = crate::engine::BotEngine::new(cfg.clone());
    bot.register(Box::new(scenario));
    assert_eq!(*bot.tick(&shortage).inner(), BotAction::Nothing);
    let side = bot.poll_side_channels();
    assert!(side.stop_requested);
    // Positive and incomplete observations must not be mistaken for zero.
    assert_eq!(super::random_skill_stock(&stock_frame("20")), Some(20));
    assert_eq!(super::random_skill_stock(&stock_frame("?")), None);
    let mut missing = stock_frame("0");
    missing.words.remove(3);
    assert_eq!(super::random_skill_stock(&missing), None);
    let mut wrong = stock_frame("0");
    wrong.words[4].y = 0.5;
    assert_eq!(super::random_skill_stock(&wrong), None);
    zero.evidence_stale = true;
    assert_eq!(super::random_skill_stock(&zero), None);
    assert!(!super::skill_card_shortage(&obs(&["技巧训练", "选择要使用的物品", "OK"])));
    assert!(!super::skill_card_shortage(&obs(&["无法执行动作", "物品不足", "OK"])));
    let mut buy = StudScenario::buy();
    let _ = buy.step(&shortage, &cfg);
    assert!(!buy.should_stop());
}

// Local-only actual screenshot replay. Never check private files in.
#[test]
#[ignore = "requires local private frames and ONNX Runtime"]
fn stud_private_real_detail_replay() {
    use crate::{BotAction, popup_brain::PopupBrain, probes::compute_screen_probes};
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Frame, Ep, Vision, VisionOptions,
        YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH};
    let models = std::env::var("STUD_REPLAY_MODELS").unwrap();
    let purchase = std::env::var("STUD_REPLAY_PURCHASE").unwrap();
    let training = std::env::var("STUD_REPLAY_TRAINING").unwrap();
    let filter = std::env::var("STUD_REPLAY_FILTER").unwrap();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
        assert!(vision.has_ocr() && vision.ocr_tier() == tier && vision.yolo.is_some());
        let mut read = |path: &str| {
            let (bgra,w,h)=load_image_bgra(std::path::Path::new(path)).unwrap();
            let frame=Frame{bgra,w,h,stride:w*4,dbg:String::new()};
            let words=vision.recognize(&frame.as_bgra()).unwrap();
            let detects=vision.detect(&frame.as_bgra(),YOLO_DEFAULT_SCORE_THRESH,YOLO_DEFAULT_IOU_THRESH).unwrap();
            let mut o=Observation{probes:compute_screen_probes(&frame,&words),
                mostly_black:frame.mostly_black(),width:w,height:h,words,detects,..Default::default()};
            PopupBrain::observe_buttons(&mut o,&frame);
            o
        };
        let p=read(&purchase);
        assert_eq!(super::classify_stud(&p),super::StudScreen::PostAcquireDetail);
        let cfg=v2_core::AppConfig::default();
        let mut buy=StudScenario::buy(); buy.ensure_cfg(&cfg); buy.phase=super::Phase::BuyPostAcquire;
        let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(buy));
        assert_eq!(*bot.tick(&p).inner(),BotAction::Confirm);
        let t=read(&training);
        assert_eq!(super::classify_stud(&t),super::StudScreen::TrainingPlayerDetail);
        let mut train=StudScenario::train(); train.ensure_cfg(&cfg); train.phase=super::Phase::TrainPlayerDetail;
        let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(train));
        assert_eq!(*bot.tick(&t).inner(),BotAction::PressX);
        let mut train=StudScenario::train(); train.ensure_cfg(&cfg); train.phase=super::Phase::TrainApplied;
        let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(train));
        assert_eq!(*bot.tick(&t).inner(),BotAction::Back);
        let f=read(&filter);
        assert_eq!(super::classify_stud(&f),super::StudScreen::Filter);
        assert!(super::owns_training_menu(&f));
        if let Ok(path) = std::env::var("STUD_REPLAY_SHORTAGE") {
            let o=read(&path);
            assert!(super::skill_card_shortage(&o));
            let mut train=StudScenario::train(); train.ensure_cfg(&cfg);
            train.phase=super::Phase::TrainSkillItem;
            let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(train));
            assert_eq!(*bot.tick(&o).inner(),BotAction::Nothing);
            assert!(bot.poll_side_channels().stop_requested);
        }
    }
}

#[test]
fn player_actions_skips_homing_only_when_first_row_is_white() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    for first_focused in [false, true] {
        let mut s = StudScenario::train();
        s.phase = super::Phase::TrainPlayerActions;
        let mut frame = obs(&["球员动作", "技巧训练", "取消"]);
        frame.probes.stud_player_actions_first_focused = first_focused;
        if !first_focused {
            for _ in 0..9 {
                assert_eq!(s.step(&frame, &cfg), BotAction::DpadUp);
            }
        }
        assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown);
        assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown);
        assert_eq!(s.step(&frame, &cfg), BotAction::Confirm);
    }
}

#[test]
fn owned_player_actions_keeps_directional_sequence_in_engine() {
    use crate::BotAction;
    let mut scenario = StudScenario::train();
    scenario.phase = super::Phase::TrainPlayerActions;
    let mut engine = crate::engine::BotEngine::new(v2_core::AppConfig::default());
    engine.register(Box::new(scenario));
    let mut frame = obs(&["球员动作", "等级训练", "误读标签"]);
    frame.words[0].x = 0.54;
    frame.words[1].x = 0.54;
    frame.words[1].y = 0.2;
    frame.probes.has_pixels = true;
    frame.probes.stud_player_actions_panel = true;
    frame.probes.stud_player_actions_first_focused = true;
    assert!(super::owns_training_menu(&frame));
    assert_eq!(engine.tick(&frame), BotAction::DpadDown);
    assert_eq!(engine.tick(&frame), BotAction::DpadDown);
    assert_eq!(engine.tick(&frame), BotAction::Confirm);
    frame.probes.dialog_panel_on_black = true;
    assert!(!super::owns_training_menu(&frame));
}

#[test]
fn training_menu_does_not_take_a_stale_frame_or_overlaid_confirmation() {
    let mut frame = obs(&["筛选", "完成", "重设", "俱乐部球队"]);
    frame.words[1].y = 0.91;
    frame.probes.has_pixels = true;
    frame.probes.stud_filter_focus_y = Some(0.93);
    assert!(super::owns_training_menu(&frame));
    frame.evidence_stale = true;
    assert!(!super::owns_training_menu(&frame));
    frame.evidence_stale = false;
    let mut confirmation = frame.words.clone();
    confirmation.push(w("执行训练课"));
    frame.replace_words(confirmation);
    assert_eq!(super::classify_stud(&frame), super::StudScreen::SkillConfirm);
    assert!(!super::owns_training_menu(&frame));
}

#[test]
#[ignore = "requires local OCR models and optional EFB_STUD_FREE_PAYMENT image"]
fn actual_free_payment_focus_for_both_tiers() {
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut samples = vec![root.join("tests/EfootballBot.Tests/TestData/stud/stud_09_payment.png")];
    samples.extend(
        std::env::split_paths(&std::env::var_os("EFB_STUD_FREE_PAYMENT").unwrap_or_default())
            .filter(|p| !p.as_os_str().is_empty()),
    );
    let mut errors = 0;
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = v2_core::AppConfig {
            ocr_tier: tier,
            ..Default::default()
        };
        for sample in &samples {
            let (bgra, w, h) = load_image_bgra(sample).unwrap();
            let mut cases = Vec::new();
            // Small client offsets caused Tiny to read "G₀" or "G∩" and
            // Small to read "G" + ")0". Check the resulting action, not OCR spelling.
            if sample == &samples[0] {
                let stride = w as usize * 4;
                let left = 4 * 4; // four BGRA pixels
                for up in [0, 1, 2] {
                    let mut shifted = vec![0; bgra.len()];
                    for y in 0..h as usize - up {
                        let row = (y + up) * stride;
                        shifted[y * stride..(y + 1) * stride - left]
                            .copy_from_slice(&bgra[row + left..row + stride]);
                    }
                    cases.push((shifted, w, h));
                }
            }
            if w == 2560 && h == 1440 {
                let mut hd = Vec::with_capacity(1920 * 1080 * 4);
                for y in 0..1080 {
                    for x in 0..1920 {
                        let i = ((y * 4 / 3) * 2560 + x * 4 / 3) * 4;
                        hd.extend_from_slice(&bgra[i..i + 4]);
                    }
                }
                cases.push((hd, 1920, 1080));
                for (width, inset) in [(1280usize, 0), (1273, 0), (1273, 7)] {
                    let mut scaled = Vec::new();
                    for y in 0..720 {
                        for x in 0..width {
                            let i = (y * 2560 + x + inset) * 8;
                            for k in i..i + 4 {
                                scaled.push(
                                    ((bgra[k] as u16
                                        + bgra[k + 4] as u16
                                        + bgra[k + 10240] as u16
                                        + bgra[k + 10244] as u16)
                                        / 4) as u8,
                                );
                            }
                        }
                    }
                    cases.push((scaled, width as u32, 720));
                }
            }
            cases.push((bgra, w, h));
            for (bgra, w, h) in cases {
                let mut e = crate::engine::BotEngine::new(cfg.clone());
                e.register(Box::new(StudScenario::buy()));
                assert!(e.set_active("intlstudbuy"));
                let mut vision = Vision::from_models_dir(
                    root.join("src/EfootballBot/models"),
                    Ep::Cpu,
                    VisionOptions {
                        tier,
                        ..Default::default()
                    },
                )
                .unwrap();
                let frame = Frame {
                    bgra,
                    w,
                    h,
                    stride: w * 4,
                    dbg: String::new(),
                };
                let obs = e.observe(&frame, &mut vision).unwrap();
                let focus = obs.probes.stud_transaction_focus;
                let mut scenario = StudScenario::buy();
                scenario.ensure_cfg(&cfg);
                scenario.phase = super::Phase::BuyPayment;
                assert_eq!(
                    scenario.step(&obs, &cfg),
                    crate::BotAction::DpadUp.with_wait(500)
                );
                // A background player card can cross the 0.25 cutoff on DirectML.
                // Neither the card nor its confidence can authorize payment.
                for score in [0.251221, 0.95] {
                    let mut noisy = obs.clone();
                    noisy.detects.push(crate::Detect { c: crate::match_brain::CLASS_PLAYER_CARD,
                        s: score, x: 0.044, y: 0.064, w: 0.122, h: 0.317 });
                    let mut buy = StudScenario::buy();
                    buy.ensure_cfg(&cfg);
                    buy.phase = super::Phase::BuyPayment;
                    assert_eq!(super::classify_stud(&noisy), super::StudScreen::PaymentConfirm);
                    assert_eq!(buy.step(&noisy,&cfg), crate::BotAction::DpadUp.with_wait(500));
                }
                let mut missing = obs.words.clone();
                missing.retain(|w| {
                    !(0.51..0.60).contains(&(w.y + w.h * 0.5))
                        || !(0.35..0.65).contains(&(w.x + w.w * 0.5))
                });
                let recovered = crate::probes::recover_free_gp_focus(&frame, &missing, |crop| {
                    crate::engine::BotEngine::stud_line(&mut vision, crop)
                });
                println!("{tier:?} {w}x{h} focus={focus:?} missing-digit recovery={recovered:?}");
                errors += usize::from(recovered != Some(false));
                errors += usize::from(
                    focus != Some(false)
                        || super::classify_stud(&obs) != super::StudScreen::PaymentConfirm,
                );
            }
        }
    }
    assert_eq!(errors, 0);
}

#[test]
#[ignore = "requires local eFootball screenshot and OCR model assets"]
fn actual_filter_frames_use_current_highlight_for_both_tiers() {
    use crate::BotAction;
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let model = root.join("src/EfootballBot/models");
    let samples = root.join("tests/EfootballBot.Tests/TestData/stud");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = v2_core::AppConfig {
            ocr_tier: tier,
            ..Default::default()
        };
        let mut vision = Vision::from_models_dir(&model, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
        for (sample, target, expected) in [
            ("stud_17_filter_top.png", "最佳位置", BotAction::DpadDown),
            ("stud_18_filter_scrolled.png", "最佳位置", BotAction::Confirm),
            ("stud_20_filter_after.png", "培育", BotAction::Confirm),
            ("stud_24_filter_done.png", "完成", BotAction::Confirm),
            ("stud_24_filter_done.png", "球员评价", BotAction::DpadUp),
        ] {
            let mut e = crate::engine::BotEngine::new(cfg.clone());
            e.register(Box::new(StudScenario::train()));
            let (bgra, w, h) = load_image_bgra(&samples.join(sample)).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let observed = e.observe(&frame, &mut vision).unwrap();
            let step = super::filter_focus_action(&observed, target);
            println!("{tier:?} {sample} {:?} {:?} {step:?} {:?}", super::classify_stud(&observed), observed.probes.stud_filter_focus_y, observed.words.iter().filter(|w|w.text.contains(target)||w.text.contains("筛选")).map(|w|(&w.text,w.x,w.y,w.w,w.h)).collect::<Vec<_>>());
            assert_eq!(step, Some(expected), "{tier:?} {sample}");
        }
    }
}

fn submenu(header: &str, rows: &[(&str, f32, f32)]) -> Observation {
    let mut frame = obs(&[header]);
    frame.words.extend(rows.iter().map(|(text, x, y)| {
        let mut word = w(text);
        word.x = *x;
        word.y = *y;
        word.w = 0.06;
        word
    }));
    frame
}

fn focused_submenu(header: &str, rows: &[(&str, f32, f32)], x: f32, y: f32) -> Observation {
    let mut frame = submenu(header, rows);
    frame.probes.has_pixels = true;
    frame.probes.stud_submenu_focus_x = Some(x);
    frame.probes.stud_submenu_focus_y = Some(y);
    frame
}

#[test]
fn buy_submenu_requires_each_fresh_focus_and_target_card() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let mut scenario = StudScenario::buy();
    scenario.phase = super::Phase::BuyGoNormal;
    let rows = [("特殊球员名单", 0.08, 0.72), ("组合包", 0.42, 0.72),
        ("可自定义物品", 0.69, 0.72), ("普通球员", 0.98, 0.35)];
    let first = focused_submenu("合约", &rows, 0.2, 0.522);
    assert_eq!(scenario.step(&first, &cfg), BotAction::DpadRight.with_wait(350));
    assert!(scenario.wants_fresh_ocr());
    let mut stale = first.clone();
    stale.evidence_stale = true;
    assert_eq!(scenario.step(&stale, &cfg), BotAction::Wait(350));
    let middle = focused_submenu("合约", &rows, 0.5, 0.522);
    assert_eq!(scenario.step(&middle, &cfg), BotAction::DpadRight.with_wait(350));
    let final_rows = [("可自定义物品", 0.42, 0.72), ("普通球员", 0.69, 0.35),
        ("普通主教练", 0.69, 0.79)];
    let manager = focused_submenu("合约", &final_rows, 0.8, 0.6995);
    assert_eq!(scenario.step(&manager, &cfg), BotAction::DpadUp.with_wait(350));
    let players = focused_submenu("合约", &final_rows, 0.8, 0.344);
    assert_eq!(scenario.step(&players, &cfg), BotAction::Confirm.with_wait(1600));
}

#[test]
fn train_submenu_uses_exact_player_label_and_stadium_alias() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let mut scenario = StudScenario::train();
    scenario.phase = super::Phase::TrainGoPlayers;
    let rows = [("比赛计划", 0.08, 0.72), ("球员", 0.42, 0.64),
        ("球衣", 0.69, 0.44), ("球场", 0.69, 0.79)];
    let plan = focused_submenu("我的球队", &rows, 0.2, 0.522);
    assert_eq!(scenario.step(&plan, &cfg), BotAction::DpadRight.with_wait(350));
    let stadium = focused_submenu("我的球队", &rows, 0.8, 0.6995);
    assert_eq!(scenario.step(&stadium, &cfg), BotAction::DpadLeft.with_wait(350));
    let players = focused_submenu("我的球队", &rows, 0.5, 0.522);
    assert_eq!(scenario.step(&players, &cfg), BotAction::Confirm.with_wait(1600));
}

#[test]
fn weak_ocr_and_stacked_card_mismatch_never_confirm() {
    use crate::BotAction;
    let rows = [("特殊球员名单", 0.08, 0.72), ("普通球员", 0.69, 0.35)];
    let mut frame = focused_submenu("合约", &rows, 0.8, 0.6995);
    assert_eq!(StudScenario::enter_submenu_tile(super::StudScreen::ContractHome, &frame, "普通球员"), BotAction::Wait(350));
    frame.probes.stud_submenu_focus_y = Some(0.344);
    frame.probes.stud_submenu_focus_x = None;
    assert_eq!(StudScenario::enter_submenu_tile(super::StudScreen::ContractHome, &frame, "普通球员"), BotAction::Wait(350));
}

#[test]
fn workshop_fix_sort_close_keeps_one_verified_sort_and_exact_slots() {
    use super::{Phase, StudScreen};
    use crate::BotAction::*;
    for (gk, out, slots) in [(0, 1, vec![2]), (2, 0, vec![1,1]), (2, 3, vec![1,1,2,2,2])] {
        for linger in [0, 1, 3] {
            let mut s = StudScenario::buy();
            let mut cfg = v2_core::AppConfig::default();
            cfg.stud_training.buy_goalkeeper_count = gk;
            cfg.stud_training.buy_outfield_count = out;
            let mut list = obs(&["普通球员", "排序", "筛选"]);
            list.probes.has_pixels = true;
            let mut sort = obs(&["排序", "价格", "取消"]);
            sort.probes.has_pixels = true;
            sort.probes.stud_sort_price_focused = true;
            sort.probes.swap.sort_arrow_up = Some(true);
            assert_eq!(super::classify_stud(&list), StudScreen::ContractPlayerList);
            let _ = s.step(&list, &cfg);
            assert_eq!(s.step(&list, &cfg), PressX);
            for _ in 0..9 { assert_eq!(s.step(&sort, &cfg), DpadUp); }
            for _ in 0..3 { assert_eq!(s.step(&sort, &cfg), DpadDown); }
            assert_eq!(s.step(&sort, &cfg), Confirm);
            assert_eq!(s.step(&sort, &cfg), Back);
            for _ in 0..linger { assert!(matches!(s.step(&sort, &cfg), Wait(_))); }
            for &slot in &slots {
                let mut keys = vec![];
                for _ in 0..8 {
                    let key = s.step(&list, &cfg);
                    if key == Confirm { break; }
                    if !matches!(key, Wait(_)) { keys.push(key); }
                }
                assert_eq!(keys, if slot == 1 { vec![DpadUp,DpadUp] } else { vec![DpadUp,DpadUp,DpadDown] }, "linger={linger}");
                assert_eq!(s.phase, Phase::BuyDetail);
                assert_eq!(s.buying_gk, slot == 1);
                s.count_acquired_once();
                s.count_acquired_once();
                s.phase = Phase::BuyAfterList;
            }
            assert_eq!((s.gk_left, s.outfield_left), (0,0));
        }
    }
}

#[test]
fn workshop_fix_missing_or_stuck_sort_cannot_pick_or_reopen_after_confirmation() {
    use super::{Phase, StudScreen};
    use crate::BotAction::*;
    let mut s = StudScenario::buy();
    let mut sort = obs(&["排序", "价格", "取消"]);
    sort.probes.has_pixels = true;
    sort.probes.stud_sort_price_focused = true;
    sort.probes.swap.sort_arrow_up = Some(true);
    s.phase = Phase::BuySortConfirm;
    assert_eq!(s.buy_sort_confirm(StudScreen::ContractPlayerList, &sort), Wait(300));
    assert_eq!(s.phase, Phase::BuySortOpen);
    s.phase = Phase::BuySortConfirm;
    assert_eq!(s.buy_sort_confirm(StudScreen::SortPopup, &sort), Confirm);
    assert_eq!(s.buy_sort_close(StudScreen::SortPopup), Back);
    for _ in 0..8 { assert_eq!(s.buy_sort_close(StudScreen::SortPopup), Wait(250)); }
    assert_eq!(s.buy_sort_close(StudScreen::SortPopup), Nothing);
    assert!(s.stop_requested && !s.debit_requested);
}

#[test]
fn workshop_fix_wrong_position_reanchors_without_skipping_slots() {
    use super::{Phase, StudScreen};
    use crate::BotAction::*;
    let mut s = StudScenario::buy();
    let cfg = v2_core::AppConfig::default();
    let list = obs(&["普通球员", "排序", "筛选"]);
    s.ensure_cfg(&cfg);
    s.phase = Phase::BuyDetail;
    assert_eq!(s.buy_detail(StudScreen::ContractDetail, &contract_detail(true)), Back.with_wait(600));
    let keys = (0..4).map(|_| s.step(&list, &cfg)).collect::<Vec<_>>();
    assert_eq!(keys, vec![DpadUp, DpadUp, DpadDown, Confirm]);
}

#[test]
fn workshop_fix_spend_dialog_never_navigates() {
    for intent in ["是否签下", "是否要签下此球员", "使用 100 GP", "使用 100 金币",
        "是否购入", "是否购買", "是否使用", "确认签下"] {
        let mut f = submenu("游戏主菜单", &[("我的球队", 0.293, 0.80), ("合约", 0.47, 0.80)]);
        f.probes.has_pixels = true;
        f.probes.stud_main_focus_x = Some(0.50);
        f.words.push(Word { text:intent.into(), x:0.4, y:0.36, w:0.2, h:0.04, score:0.99 });
        f.words.push(Word { text:"100 GP".into(), x:0.4, y:0.48, w:0.2, h:0.04, score:0.99 });
        assert_eq!(StudScenario::stud_main_menu_action(&f, "合约"), crate::BotAction::Wait(350), "{intent}");
    }
}

#[test]
fn workshop_main_menu_checks_visible_target_and_bounds_unreadable_card_recovery() {
    use crate::BotAction::*;
    let mut s = StudScenario::buy();
    let mut f = submenu("游戏主菜单", &[
        ("合约", 0.10, 0.80), ("我的球队", 0.25, 0.80), ("比赛", 0.40, 0.80),
    ]);
    f.probes.has_pixels = true;
    f.probes.stud_main_focus_x = Some(0.43);
    assert_eq!(s.step_main_menu(&f, "合约"), DpadLeft.with_wait(350));
    f.probes.stud_main_focus_x = Some(0.13);
    assert_eq!(s.step_main_menu(&f, "合约"), Confirm.with_wait(1800));
    f.words.extend(submenu("游戏主菜单", &[("合约", 0.7, 0.80)]).words);
    assert_eq!(s.step_main_menu(&f, "合约"), Wait(350));

    let mut home = submenu("游戏主菜单", &[
        ("比赛", 0.10, 0.80), ("我的球队", 0.25, 0.80),
        ("任务", 0.54, 0.80), ("每日小游戏", 0.69, 0.80),
    ]);
    home.probes.has_pixels = true;
    for _ in 0..6 {
        home.probes.stud_main_focus_x = None;
        assert_eq!(s.step_main_menu(&home, "合约"), Wait(350));
        home.probes.stud_main_focus_x = Some(0.86);
        home.evidence_stale = true;
        assert_eq!(s.step_main_menu(&home, "合约"), Wait(350));
        home.evidence_stale = false;
        assert_eq!(s.step_main_menu(&home, "合约"), DpadLeft.with_wait(350));
    }
    assert_eq!(s.step_main_menu(&home, "合约"), Wait(350));
}

#[test]
fn compact_main_caption_needs_focus_and_consistent_neighbours() {
    use crate::BotAction::*;
    for (label, target, x) in [
        ("台约", "合约", 0.425), ("合s", "合约", 0.425), ("我的家队", "我的球队", 0.278),
    ] {
        let mut o = submenu("游戏主菜单", &[]);
        o.probes.has_pixels = true;
        for (text, center, y) in [(label, x, 0.831), ("任务", 0.572, 0.813), ("每日小游戏", 0.719, 0.813)] {
            o.words.push(Word { text: text.into(), x: center - 0.02, y: y - 0.01, w: 0.04, h: 0.02, score: 0.95 });
        }
        let action = |obs: &Observation| StudScenario::stud_main_menu_action(obs, target);
        assert_eq!(action(&o), Wait(350));
        o.probes.stud_main_focus_x = Some(x);
        assert_eq!(action(&o), Confirm.with_wait(1800));
        let mut conflict = o.clone();
        conflict.words[1].y -= 0.018;
        assert_eq!(action(&conflict), Wait(350));
        conflict = o.clone();
        conflict.words[2].x += 0.04;
        assert_eq!(action(&conflict), Wait(350));
        conflict = o.clone();
        conflict.words[1].text = "t9".into();
        assert_eq!(action(&conflict), Wait(350));
        o.words.pop();
        assert_eq!(action(&o), Wait(350));
    }
}

#[test]
fn workshop_main_focus_navigation_never_uses_fixed_queue() {
    use crate::BotAction;
    let mut frame = submenu("游戏主菜单", &[("比赛", 0.117, 0.80),
        ("我的球队", 0.293, 0.80), ("合约", 0.47, 0.80)]);
    frame.probes.has_pixels = true;
    frame.probes.stud_top_focus_verified = true;
    assert_eq!(StudScenario::stud_main_menu_action(&frame, "合约"), BotAction::DpadDown.with_wait(350));
    frame.probes.stud_top_focus_verified = false;
    assert_eq!(StudScenario::stud_main_menu_action(&frame, "合约"), BotAction::Wait(350));
    frame.probes.stud_main_focus_x = Some(0.323);
    assert_eq!(StudScenario::stud_main_menu_action(&frame, "合约"), BotAction::DpadRight.with_wait(350));
    assert_eq!(StudScenario::stud_main_menu_action(&frame, "我的球队"), BotAction::Confirm.with_wait(1800));
    frame.probes.stud_main_focus_x = Some(0.50);
    assert_eq!(StudScenario::stud_main_menu_action(&frame, "合约"), BotAction::Confirm.with_wait(1800));
    frame.evidence_stale = true;
    assert_eq!(StudScenario::stud_main_menu_action(&frame, "合约"), BotAction::Wait(350));
}

#[test]
fn release_replay_stud_forward_navigation_both_tiers() {
    use crate::BotAction;
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let model = root.join("src/EfootballBot/models");
    let samples = root.join("tests/EfootballBot.Tests/TestData/stud");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = v2_core::AppConfig { ocr_tier: tier, ..Default::default() };
        let mut vision = Vision::from_models_dir(&model, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
        for (sample, screen, target, expected) in [
            ("stud_01_main_menu.png", super::StudScreen::MainMenu, "合约", BotAction::Confirm.with_wait(1800)),
            ("stud_02_main_menu_myteam.png", super::StudScreen::MainMenu, "我的球队", BotAction::DpadDown.with_wait(350)),
            ("stud_12_main_menu_after.png", super::StudScreen::MainMenu, "合约", BotAction::DpadRight.with_wait(350)),
            ("stud_12_main_menu_after.png", super::StudScreen::MainMenu, "我的球队", BotAction::Confirm.with_wait(1800)),
            ("stud_03_contract_home.png", super::StudScreen::ContractHome, "普通球员", BotAction::DpadRight.with_wait(350)),
            ("stud_04_contract_normal.png", super::StudScreen::ContractHome, "普通球员", BotAction::Confirm.with_wait(1600)),
            ("stud_13_myteam_home.png", super::StudScreen::MyTeamHome, "球员", BotAction::DpadRight.with_wait(350)),
            ("stud_14_myteam_players.png", super::StudScreen::MyTeamHome, "球员", BotAction::Confirm.with_wait(1600)),
        ] {
            let mut e = crate::engine::BotEngine::new(cfg.clone());
            e.register(Box::new(StudScenario::buy()));
            let (bgra, w, h) = load_image_bgra(&samples.join(sample)).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: sample.to_owned() };
            let obs = e.observe(&frame, &mut vision).unwrap();
            let decide = |o: &Observation| if screen == super::StudScreen::MainMenu {
                StudScenario::stud_main_menu_action(o, target)
            } else {
                StudScenario::enter_submenu_tile(screen, o, target)
            };
            let action = decide(&obs);
            println!("{tier:?} {sample} {target}: actual={action:?}; page={:?}; main={:?}; sub={:?}/{:?}; top={}; OCR={:?}",
                super::classify_stud(&obs), obs.probes.stud_main_focus_x,
                obs.probes.stud_submenu_focus_x, obs.probes.stud_submenu_focus_y, obs.probes.stud_top_focus_verified,
                obs.words.iter().map(|w| (&w.text, w.x, w.y, w.w, w.h)).collect::<Vec<_>>());
            assert_eq!(action, expected, "{tier:?} {sample} {target}");
            let mut stale = obs.clone(); stale.evidence_stale = true;
            assert_eq!(decide(&stale), BotAction::Wait(350));
            if expected.is_confirm() {
                let mut missing = obs.clone();
                missing.words.retain(|w| crate::ocr_norm::normalize_text(&w.text) != target);
                assert!(!decide(&missing).is_confirm(), "{tier:?} {sample} missing target");
                let mut nofocus = obs.clone();
                nofocus.probes.stud_main_focus_x = None;
                nofocus.probes.stud_submenu_focus_x = None;
                nofocus.probes.stud_submenu_focus_y = None;
                assert!(!decide(&nofocus).is_confirm(), "{tier:?} {sample} no focus");
                if sample == "stud_04_contract_normal.png" {
                    let mut manager = obs.clone();
                    manager.probes.stud_submenu_focus_y = Some(0.6995);
                    assert!(!decide(&manager).is_confirm(), "{tier:?} manager not normal player");
                }
            }
        }
    }
}

#[test]
fn release_replay_p0_stud_points_are_not_a_player_acquisition() {
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 1;
    let mut scenario = StudScenario::buy();
    scenario.ensure_cfg(&cfg);
    scenario.phase = super::Phase::BuyAcquired;
    scenario.buying_gk = false;
    let mut points = obs(&["获得的活动积分", "OK"]);
    points.words[0].x = 0.43;
    points.words[0].y = 0.52;
    points.words[1].x = 0.45;
    points.words[1].y = 0.72;
    assert_eq!(super::classify_stud(&points), super::StudScreen::Unknown);
    assert!(!scenario.prepare_activity_reward());
    assert!(!scenario.step(&points, &cfg).is_confirm());
    assert_eq!(scenario.outfield_left, 1);
    assert_eq!(scenario.phase, super::Phase::BuyAcquired);
}

#[test]
fn acquired_popup_consumes_the_last_purchase_in_engine_tick() {
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 1;
    let mut scenario = StudScenario::buy();
    scenario.phase = super::Phase::BuyAcquired;
    scenario.transaction_sent_at = Some(std::time::Instant::now());
    scenario.buying_gk = false;
    let mut engine = crate::engine::BotEngine::new(cfg);
    engine.register(Box::new(scenario));
    let mut popup = obs(&["获得", "OK", "在我的球队球员查看新球员"]);
    popup.probes.has_pixels = true;
    popup.words[1].x = 0.45;
    popup.words[1].y = 0.60;

    assert_eq!(engine.tick(&popup), crate::BotAction::Confirm);
    let list = obs(&["普通球员", "排序", "筛选"]);
    engine.tick(&list);
    engine.tick(&list);
    assert!(engine.poll_side_channels().stop_requested);
}

#[test]
fn skill_result_consumes_the_last_training_card_in_engine_tick() {
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.skill_card_all = false;
    cfg.stud_training.skill_card_count = 1;
    let mut scenario = StudScenario::train();
    scenario.phase = super::Phase::TrainSkillResult;
    scenario.transaction_sent_at = Some(std::time::Instant::now());
    let mut engine = crate::engine::BotEngine::new(cfg);
    engine.register(Box::new(scenario));
    let mut popup = obs(&["技巧训练", "OK", "守门员低弹道凌空球"]);
    popup.probes.has_pixels = true;
    popup.words[2].y = 0.54;
    popup.words[1].x = 0.45;
    popup.words[1].y = 0.60;

    assert_eq!(engine.tick(&popup), crate::BotAction::Confirm);
    engine.tick(&obs(&["技巧训练", "附加技巧", "技巧列表"]));
    engine.tick(&obs(&["球员动作", "切换显示"]));
    engine.tick(&obs(&["储备球员", "数量"]));
    assert!(engine.poll_side_channels().stop_requested);
}

#[test]
fn finite_training_quota_is_not_met_when_list_is_exhausted() {
    let mut s = StudScenario::train();
    s.train_remaining = 2;
    s.list_player_count = 1;
    s.list_count_exact = true;
    assert_eq!(s.train_skill_back_list(super::StudScreen::SquadList, &obs(&[])), crate::BotAction::Nothing);
    assert!(!s.goal_completed());
    assert!(s.stop_reason().unwrap().contains("完成 0 次"));
}

#[test]
fn is_at_menu_on_league_home_words() {
    // P1-4：种马打的是我的联赛比赛，菜单即我的联赛主页（C# `isHome` 同款词路）。
    let s = StudScenario::train();
    assert!(s.is_at_menu(&obs(&["前往比赛"])));
    assert!(!s.is_at_menu(&obs(&["球员列表", "培训"])));
}

#[test]
fn train_pick_player_zero_confirms_without_blind_dpad_up() {
    let mut s = StudScenario::train();
    s.phase = super::Phase::TrainPickPlayer;
    s.player_index = 0;
    let mut list = obs(&["储备球员", "数量"]);
    list.probes.has_pixels = true;
    let action = s.train_pick_player(super::StudScreen::SquadList, &list);
    assert!(action.is_confirm(), "expected direct Confirm at index 0, got {action:?}");
    assert!(s.seq.is_empty(), "should not queue blind DpadUp presses at index 0");
}

#[test]
fn buy_and_train_chains_from_buy_to_train_and_backs_out_of_other_modules() {
    let mut s = StudScenario::buy_and_train();
    assert_eq!(s.id(), "intlstud");
    s.gk_left = 0;
    s.outfield_left = 0;
    s.phase = super::Phase::BuyAfterList;
    let action = s.buy_after_list(super::StudScreen::ContractPlayerList);
    assert!(matches!(action, crate::BotAction::Wait(_)));
    assert!(s.training);
    assert_eq!(s.phase, super::Phase::TrainGoMyTeam);
    assert!(!s.stop_requested);
    // From ContractPlayerList it backs out toward MainMenu.
    assert_eq!(s.train_go_my_team(super::StudScreen::ContractPlayerList, &obs(&[])), crate::BotAction::Back);

    // Started from another match module (e.g. LeaguePage with bottom-left 返回): backs out!
    let mut other = obs(&["前往比赛", "赛程表", "联赛信息", "返回"]);
    other.probes.has_pixels = true;
    for (word, (x,y)) in other.words.iter_mut().zip([(0.10,0.23),(0.08,0.36),(0.08,0.72),(0.08,0.92)]) {
        word.x=x;word.y=y;word.w=0.06;word.h=0.035;
    }
    let back = s.train_go_my_team(super::StudScreen::Unknown, &other);
    assert!(back.is_back(), "expected Back from LeaguePage, got {back:?}");
}

#[test]
fn completed_skill_keeps_first_card_while_skip_advances() {
    let mut s = StudScenario::train();
    s.train_remaining = 3;
    s.list_player_count = 4;
    s.list_count_exact = true;
    s.player_index = 0;
    s.skill_completed = true;
    let mut list = obs(&["储备球员", "数量:3/900"]);
    list.probes.has_pixels = true;
    assert!(matches!(
        s.train_skill_back_list(super::StudScreen::SquadList, &list),
        crate::BotAction::Wait(_)
    ));
    assert_eq!(s.player_index, 0, "trained card left the list; stay on card #1");
    assert_eq!(s.train_remaining, 2);
    assert_eq!(s.list_player_count, 3);
    let next = s.train_pick_player(super::StudScreen::SquadList, &list);
    assert!(next.is_confirm(), "next pick should confirm card #1 directly");
    assert!(s.seq.is_empty());

    // A skipped player stays in the list, so player_index advances.
    s.skill_completed = false;
    assert!(matches!(
        s.train_skill_back_list(super::StudScreen::SquadList, &list),
        crate::BotAction::Wait(_)
    ));
    assert_eq!(s.player_index, 1);
}

#[test]
fn owns_buy_menu_accepts_list_and_rejects_payment_and_popups() {
    let mut list = obs(&["普通球员", "筛选", "排序", "返回"]);
    list.probes.has_pixels = true;
    assert!(super::owns_buy_menu(&list));

    let mut sort = obs(&["排序", "价格", "取消"]);
    sort.probes.has_pixels = true;
    assert!(super::owns_buy_menu(&sort));

    let mut stale = list.clone();
    stale.evidence_stale = true;
    assert!(!super::owns_buy_menu(&stale));

    let mut payment = obs(&["付款确认", "购买", "取消"]);
    payment.probes.has_pixels = true;
    assert!(!super::owns_buy_menu(&payment));

    let mut acquired = obs(&["获得", "OK"]);
    acquired.probes.has_pixels = true;
    assert!(!super::owns_buy_menu(&acquired));

    let mut with_popup = list.clone();
    with_popup.probes.unlabelled_popup_button = true;
    assert!(!super::owns_buy_menu(&with_popup));
}

#[test]
fn describe_stud_screen_reports_stud_labels_and_ignores_other_modes() {
    let mut contract_list = obs(&["普通球员", "筛选", "排序", "返回"]);
    contract_list.probes.has_pixels = true;
    assert_eq!(
        super::describe_stud_screen("intlstudbuy", &contract_list),
        Some("技巧工坊·标准球员列表")
    );
    assert_eq!(
        super::describe_stud_screen("intlstud", &contract_list),
        Some("技巧工坊·标准球员列表")
    );
    assert_eq!(
        super::describe_stud_screen("intl", &contract_list),
        None
    );

    let mut stale = contract_list.clone();
    stale.evidence_stale = true;
    assert_eq!(super::describe_stud_screen("intlstudbuy", &stale), None);

    let mut squad_list = obs(&["球员", "储备球员", "数量:4/900", "返回", "动作", "切换显示"]);
    squad_list.probes.has_pixels = true;
    assert_eq!(
        super::describe_stud_screen("intlstudtrain", &squad_list),
        Some("技巧工坊·球员列表")
    );
}

#[test]
fn sort_arrow_uses_pixel_probe_and_ignores_reassigned_yolo_classes() {
    let mut with_pixels = obs(&["排序"]);
    with_pixels.probes.has_pixels = true;
    with_pixels.probes.swap.sort_arrow_up = Some(false);
    with_pixels.detects.push(v2_vision::Detect {
        c: 7,
        s: 0.90,
        x: 0.92,
        y: 0.06,
        w: 0.04,
        h: 0.06,
    });
    assert_eq!(super::sort_arrow_up(&with_pixels), Some(false));

    let mut reassigned_only = obs(&["排序"]);
    reassigned_only.probes.has_pixels = false;
    reassigned_only.detects.push(v2_vision::Detect {
        c: 7,
        s: 0.90,
        x: 0.92,
        y: 0.06,
        w: 0.04,
        h: 0.06,
    });
    assert_eq!(super::sort_arrow_up(&reassigned_only), None);
}

#[test]
fn release_replay_stud_result_overlay_after_early_confirm_counts_once() {
    let cfg = v2_core::AppConfig::default();
    let mut s = StudScenario::train();
    s.ensure_cfg(&cfg);
    s.phase = super::Phase::TrainSkillResult;
    s.transaction_sent_at = Some(std::time::Instant::now());
    let mut o = obs(&[]);
    o.probes.has_pixels = true;
    for (label, y, h) in [("压迫", 0.535, 0.069), ("使球员能够向持球者施压", 0.668, 0.035),
        ("OK", 0.784, 0.032), ("技巧训练", 0.10, 0.04)] {
        o.words.push(Word { text: label.into(), x: 0.46, y, w: 0.08, h, score: 0.98 });
    }
    assert!(s.step(&o, &cfg).is_confirm());
    o.replace_words(o.words[..3].to_vec());
    assert!(!o.contains_joined("技巧训练"));
    assert_eq!(s.step(&o, &cfg), crate::BotAction::Wait(300));
    assert!(s.step(&o, &cfg).is_confirm());
    assert_eq!(s.skill_results.values().sum::<i32>(), 1);
    assert!(s.transaction_sent_at.is_none());
    for label in ["取消", "付款确认", "执行训练课", "使用物品"] {
        let bad = o.with_additional_words([w(label)]);
        assert!(!super::verified_skill_receipt(&bad));
    }
    o.evidence_stale = true;
    assert!(!super::verified_skill_receipt(&o));
    o.evidence_stale = false;
    o.words[2].x = 0.88;
    assert!(!super::verified_skill_receipt(&o));
}

#[test]
fn release_replay_stud_restart_on_free_payment_reselects_without_signing() {
    let cfg = v2_core::AppConfig::default();
    let mut s = StudScenario::buy();
    s.ensure_cfg(&cfg);
    let before = s.remaining();
    let mut o = Observation { words: transaction_words(false), ..Default::default() };
    o.probes.has_pixels = true;
    assert_eq!(s.step(&o, &cfg), s.wait());
    for selected in [false, true] {
        o.probes.stud_transaction_focus = Some(selected);
        o.evidence_stale = true;
        assert_eq!(s.step(&o, &cfg), s.wait());
        o.evidence_stale = false;
        assert_eq!(s.step(&o, &cfg), crate::BotAction::Back.with_wait(800));
    }
    assert!(s.transaction_sent_at.is_none());
    assert_eq!(s.remaining(), before);
}


#[test]
fn release_replay_stud_two_cards_late_ok_does_not_spend_twice() {
    use super::{Phase, StudScreen};
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.skill_card_count = 2;
    cfg.stud_training.skill_card_all = false;
    let mut s = StudScenario::train();
    s.ensure_cfg(&cfg);
    s.train_remaining = 2;
    s.list_player_count = 4;
    let mut confirm = Observation { words: transaction_words(true), ..Default::default() };
    confirm.probes.has_pixels = true;
    for run in 1..=2 {
        s.train_pick_player(StudScreen::SquadList, &obs(&[]));
        s.phase = Phase::TrainSkillConfirm;
        confirm.probes.stud_transaction_focus = Some(false);
        assert_eq!(s.step(&confirm, &cfg), crate::BotAction::DpadUp.with_wait(500));
        confirm.probes.stud_transaction_focus = Some(true);
        assert!(s.step(&confirm, &cfg).is_confirm());
        assert!(!s.step(&confirm, &cfg).is_confirm());
        let mut result = obs(&["技巧训练", "压迫", "使球员能够施压", "OK"]);
        result.probes.has_pixels = true;
        for (word, y) in result.words[1..].iter_mut().zip([0.54, 0.66, 0.78]) {
            word.x = 0.4;
            word.y = y;
        }
        let opening = result.with_additional_words([w("技巧槽")]);
        assert_eq!(s.step(&opening, &cfg), crate::BotAction::Wait(180));
        assert!(s.transaction_sent_at.is_some());
        assert_eq!(s.skill_results.values().sum::<i32>(), run - 1);
        assert!(s.wants_fresh_ocr());
        assert!(s.step(&result, &cfg).is_confirm());
        if run == 2 {
            result.replace_words(result.words[1..].to_vec());
            assert_eq!(s.step(&result, &cfg), crate::BotAction::Wait(300));
            assert!(s.step(&result, &cfg).is_confirm());
        }
        assert_eq!(s.skill_results.values().sum::<i32>(), run);
        s.train_skill_back_list(StudScreen::SquadList, &obs(&[]));
        assert_eq!(s.trained_runs, run);
        assert_eq!(s.train_remaining, 2 - run);
    }
}

#[test]
fn release_replay_stud_blocked_amounts_do_not_submit() {
    let cfg = v2_core::AppConfig::default();
    for (label, reason) in [("100", "非零"), ("", "未读到按钮"), ("G1", "非零")] {
        let mut s = StudScenario::buy();
        s.phase = super::Phase::BuyPayment;
        let mut o = Observation { words: transaction_words(false), ..Default::default() };
        o.probes.has_pixels = true;
        o.words[2].text = label.into();
        assert_eq!(s.step(&o, &cfg), crate::BotAction::Wait(350));
        assert!(s.stud_progress().unwrap().status.contains(reason));
        s.fast_forward_clock(std::time::Duration::from_secs(13));
        assert_eq!(s.step(&o, &cfg), crate::BotAction::Nothing);
        assert!(s.stop_reason().unwrap().contains(reason));
        assert!(s.transaction_sent_at.is_none());
    }
}

#[test]
fn release_replay_stud_focus_budget_and_receipt_timeout_are_separate() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    for training in [false, true] {
        let mut s = if training { StudScenario::train() } else { StudScenario::buy() };
        s.phase = if training { super::Phase::TrainSkillConfirm } else { super::Phase::BuyPayment };
        let mut o = Observation { words: transaction_words(training), ..Default::default() };
        o.probes.has_pixels = true;
        o.probes.stud_transaction_focus = Some(false);
        for _ in 0..3 {
            assert_eq!(s.step(&o, &cfg), BotAction::DpadUp.with_wait(500));
        }
        assert_eq!(s.step(&o, &cfg), BotAction::Wait(350));
        assert!(s.stud_progress().unwrap().status.contains("三次"));
        o.probes.stud_transaction_focus = Some(true);
        assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
        assert!(!s.step(&o, &cfg).is_confirm());
        assert!(s.stud_progress().unwrap().status.contains("不重复"));
        s.fast_forward_clock(std::time::Duration::from_secs(13));
        assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
        assert!(s.stop_reason().unwrap().contains("未确认结果"));
        s.reset();
        assert!(s.transaction_sent_at.is_none() && s.stud_progress().is_none());
        assert_eq!(s.focus_moves, 0);
    }
}

fn skill_card(name: &str) -> Observation {
    let mut card = obs(&[name, "控球时更容易造成对手犯规。", "OK"]);
    for (word, y) in card.words.iter_mut().zip([0.54, 0.66, 0.78]) {
        word.x = 0.4;
        word.y = y;
    }
    card.probes.has_pixels = true;
    card.probes.stud_skill_panel = true;
    card
}

#[test]
fn release_replay_stud_last_token_does_not_hide_pending_result() {
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.skill_card_count = 1;
    cfg.stud_training.skill_card_all = false;
    let mut s = StudScenario::train();
    s.phase = super::Phase::TrainSkillResult;
    s.transaction_sent_at = Some(std::time::Instant::now());
    let empty = stock_frame("0");
    assert_eq!(s.step(&empty, &cfg), BotAction::Wait(500));
    assert!(!s.should_stop());
    let mut card = skill_card("压迫").with_additional_words(empty.words.clone());
    card.replace_words(card.words.iter().filter(|w| w.text != "OK").cloned().collect());
    assert_eq!(s.step(&card, &cfg), BotAction::Confirm);
    assert_eq!(s.stud_progress().unwrap().trained, 1);
    assert_eq!(s.step(&empty, &cfg), BotAction::Nothing);
    assert!(s.goal_completed());
    assert_eq!(s.trained_runs, 1);
    assert_eq!(s.stud_progress().unwrap().trained, 1);
}

#[test]
fn release_replay_stud_twenty_buys_then_twenty_skills_one_session() {
    workshop_sequence(20, false);
}

#[test]
fn release_replay_stud_fifty_buys_then_fifty_skills_one_session() {
    workshop_sequence(50, false);
}

#[test]
fn release_replay_stud_fifty_buys_and_skills_durable_journal_counts_every_receipt() {
    workshop_sequence(50, true);
}

fn workshop_sequence(total: i32, durable: bool) {
    use super::{journal, Phase};
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = total;
    cfg.stud_training.train_goalkeepers = true;
    cfg.stud_training.skill_card_count = total;
    cfg.stud_training.skill_card_all = false;
    let mut s = StudScenario::buy_and_train();
    let dir = durable.then(|| std::env::temp_dir().join(format!("efb-stud-50x50-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    if let Some(dir) = &dir {
        cfg.dry_run = false;
        s.configure_stud_guard(dir.clone(),std::sync::Arc::new(||Some(1)));
    }
    let list = obs(&["普通球员", "排序", "筛选"]);
    let mut sort = obs(&["排序", "价格", "取消"]);
    sort.probes.swap.sort_arrow_up = Some(true);
    sort.probes.has_pixels = true;
    sort.probes.stud_sort_price_focused = true;
    s.step(&list, &cfg);
    assert_eq!(s.step(&list, &cfg), BotAction::PressX);
    for _ in 0..12 { s.step(&sort, &cfg); }
    assert!(s.step(&sort, &cfg).is_confirm());
    s.step(&list, &cfg);
    let mut receipt = obs(&["获得", "OK", "在我的球队球员查看新球员"]);
    receipt.probes.has_pixels = true;
    let submit = |s: &mut StudScenario, training| {
        let mut dialog = Observation { words: transaction_words(training), ..Default::default() };
        dialog.probes.has_pixels = true;
        dialog.probes.stud_transaction_focus = Some(false);
        if !training { dialog.probes.stud_amount_review = Some("0"); }
        assert_eq!(s.step(&dialog, &cfg), BotAction::DpadUp.with_wait(500));
        assert_eq!(s.focus_moves, 1);
        dialog.probes.stud_transaction_focus = Some(true);
        dialog.evidence_stale = true;
        assert_eq!(s.step(&dialog, &cfg), BotAction::Wait(350));
        dialog.evidence_stale = false;
        assert_eq!(s.step(&dialog, &cfg), BotAction::Confirm);
        assert!(s.stud_debit_requested());
        s.finish_stud_debit(crate::scenario::StudDelivery::ProxyRead);
        assert_eq!(s.stud_progress().unwrap().delivery, "代理已回报读取");
        assert_eq!(s.step(&dialog, &cfg), BotAction::Wait(500));
        assert!(s.transaction_sent_at.is_some());
    };
    for n in 1..=total {
        assert_eq!(s.phase, Phase::BuyPick);
        for _ in 0..3 { s.step(&list, &cfg); }
        assert!(s.step(&list, &cfg).is_confirm());
        assert!(s.step(&contract_detail(false), &cfg).is_confirm());
        assert_eq!(s.stud_review().unwrap().0, "0 GP 付款");
        submit(&mut s, false);
        assert_eq!(s.stud_progress().unwrap().player, n);
        assert_eq!(s.stud_review().unwrap().0, "签约结果");
        assert!(s.step(&receipt, &cfg).is_confirm());
        s.step(&receipt, &cfg);
        assert!(s.step(&receipt, &cfg).is_confirm());
        assert_eq!(s.stud_progress().unwrap().bought, n);
        if let Some(dir) = &dir {
            let ledger = journal::guard_summary(dir,1).unwrap().unwrap();
            assert_eq!(ledger.outfield_left,total-n);
            assert!(ledger.pending.is_none() && !ledger.completed);
        }
        assert!(s.step(&detail_frame(true), &cfg).is_confirm());
        s.step(&list, &cfg);
    }
    assert_eq!(s.phase, Phase::TrainGoMyTeam);
    assert_eq!(s.remaining(), (0, 0));
    let squad = training_list_without_capacity();
    s.step(&squad, &cfg);
    assert_eq!(*s.step(&squad, &cfg).inner(), BotAction::PressX);
    let mut filter = obs(&["球员筛选", "完成"]);
    filter.words[1].x = 0.4;
    filter.words[1].y = 0.91;
    s.step(&filter, &cfg);
    assert_eq!(s.step(&filter, &cfg), BotAction::PressY);
    s.step(&filter, &cfg);
    let mut unfinished = obs(&["未完成培育"]);
    unfinished.probes.stud_training_uncompleted_selected = true;
    s.step(&unfinished, &cfg);
    assert!(s.step(&unfinished, &cfg).is_confirm());
    s.step(&filter, &cfg);
    let rating = obs(&["球员评价"]);
    s.step(&rating, &cfg);
    for _ in 0..13 { s.step(&rating, &cfg); }
    assert!(s.step(&rating, &cfg).is_confirm());
    assert_eq!(s.step(&rating, &cfg), BotAction::Back);
    filter.probes.has_pixels = true;
    filter.probes.stud_filter_focus_y = Some(0.935);
    assert!(s.step(&filter, &cfg).is_confirm());
    s.step(&squad, &cfg);
    let mut actions = obs(&["球员动作", "技巧训练", "取消"]);
    actions.probes.stud_player_actions_first_focused = true;
    let mut slots = stock_frame("55");
    slots.probes.stud_empty_skill_slot = true;
    let chooser = obs(&["选择要使用的物品"]);
    for n in 1..=total {
        assert_eq!(s.phase, Phase::TrainPickPlayer);
        assert!(s.step(&squad, &cfg).is_confirm());
        assert_eq!(*s.step(&detail_frame(false), &cfg).inner(), BotAction::PressX);
        for _ in 0..2 { assert_eq!(s.step(&actions, &cfg), BotAction::DpadDown); }
        assert!(s.step(&actions, &cfg).is_confirm());
        assert!(s.step(&slots, &cfg).is_confirm());
        assert_eq!(s.step(&chooser, &cfg), BotAction::DpadUp);
        assert_eq!(s.step(&chooser, &cfg), BotAction::DpadRight);
        assert!(s.step(&chooser, &cfg).is_confirm());
        submit(&mut s, true);
        assert_eq!(s.stud_progress().unwrap().card, n);
        assert_eq!(s.stud_progress().unwrap().player, n);
        assert_eq!(s.stud_review().unwrap().0, "技巧结果");
        let mut card = skill_card(if (total == 20 && n % 2 == 0) || (total == 50 && matches!(n % 4, 0 | 1)) { "假摔" } else { "守门员低弹道凌空球" });
        if n % 2 == 0 { card.words.pop(); }
        let opening = card.with_additional_words([w("技巧槽")]);
        assert_eq!(s.step(&opening, &cfg), BotAction::Wait(180));
        assert!(s.step(&card, &cfg).is_confirm());
        assert_eq!(s.step(&card, &cfg), BotAction::Wait(300));
        assert!(s.step(&card, &cfg).is_confirm());
        assert_eq!(s.stud_progress().unwrap().trained, n);
        if let Some(dir) = &dir {
            let ledger = journal::guard_summary(dir,1).unwrap().unwrap();
            assert_eq!(ledger.trained,n);
            assert_eq!(ledger.train_remaining,total-n);
            assert!(ledger.pending.is_none() && !ledger.completed);
        }
        assert_eq!(s.step(&slots, &cfg), BotAction::Back);
        assert_eq!(s.step(&detail_frame(false), &cfg), BotAction::Back);
        s.step(&squad, &cfg);
        assert_eq!(s.trained_runs, n);
    }
    assert!(s.goal_completed());
    assert_eq!(s.skill_results["假摔"], total / 2);
    assert_eq!(s.skill_results["守门员低弹道凌空球"], total / 2);
    assert_eq!(s.stud_progress().unwrap().bought, total);
    if let Some(dir) = &dir {
        let ledger = journal::guard_summary(dir,1).unwrap().unwrap();
        assert!(ledger.completed && ledger.pending.is_none());
        assert_eq!((ledger.trained,ledger.train_remaining,ledger.outfield_left),(total,0,0));
        assert!(journal::acknowledge_completed_guard(dir,1,&ledger.mode,ledger.config).unwrap());
        assert!(journal::guard_summary(dir,1).unwrap().is_none());
        std::fs::remove_dir(dir.join("stud-journal")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    s.reset();
    assert!(s.skill_results.is_empty() && !s.is_training());
}

fn debit_dialog(training: bool) -> Observation {
    let mut dialog = Observation { words: transaction_words(training), ..Default::default() };
    dialog.probes.has_pixels = true;
    dialog.probes.stud_transaction_focus = Some(true);
    dialog
}

#[test]
fn release_replay_stud_delivery_and_pause_never_repeat_possible_debit() {
    use crate::{BotAction, scenario::StudDelivery::*};
    use std::time::{Duration, Instant};
    for training in [false, true] {
        for delivery in [Unknown, Submitted, ProxyRead, BlockedBeforePress] {
            let mut cfg = v2_core::AppConfig::default();
            cfg.stud_training.buy_outfield_count = 7;
            let mut s = if training { StudScenario::train() } else { StudScenario::buy() };
            s.phase = if training { super::Phase::TrainSkillConfirm } else { super::Phase::BuyPayment };
            let mut o = debit_dialog(training);
            assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
            let remaining = s.remaining();
            cfg.stud_training.buy_outfield_count = 42;
            s.finish_stud_debit(delivery);
            s.fast_forward_clock(Duration::from_secs(25));
            let now = Instant::now();
            s.on_pause_changed(true, now - Duration::from_secs(24));
            s.on_pause_changed(false, now);
            assert!(s.wants_fresh_ocr());
            o.evidence_stale = true;
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(180));
            assert!(s.resume_review);
            o.evidence_stale = false;
            o.probes.stud_transaction_focus = None;
            assert!(!s.step(&o, &cfg).is_confirm());
            assert!(!s.should_stop() && !s.resume_review);
            assert_eq!(s.remaining(), remaining);
            o.probes.stud_transaction_focus = Some(true);
            if delivery == BlockedBeforePress {
                // Pause invalidates the unsubmitted selection even after a
                // definite pre-press rejection. Re-enter a verified selection
                // before riskier confirmation; the retry bound still applies.
                assert!(!s.step(&o, &cfg).is_confirm());
                assert!(s.transaction_sent_at.is_none());
                for _ in 0..2 {
                    s.phase = if training { super::Phase::TrainSkillConfirm } else { super::Phase::BuyPayment };
                    assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
                    s.finish_stud_debit(BlockedBeforePress);
                }
                assert!(s.stop_reason().unwrap().contains("按下前"));
            } else {
                s.finish_stud_debit(BlockedBeforePress); // stale callback
                assert_eq!(s.step(&o, &cfg), BotAction::Wait(500));
                assert_eq!(s.stud_progress().unwrap().trained, 0);
                assert!(s.transaction_sent_at.is_some());
                s.fast_forward_clock(Duration::from_secs(13));
                assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
                assert!(s.stop_reason().unwrap().contains("未确认结果"));
            }
            s.reset();
            s.ensure_cfg(&cfg);
            assert_eq!(s.remaining().1, 42);
        }
    }
}

#[test]
fn release_replay_stud_closing_an_overlay_is_bounded_and_idempotent() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let mut s = StudScenario::train();
    s.phase = super::Phase::TrainSkillResult;
    s.transaction_sent_at = Some(std::time::Instant::now());
    let first = skill_card("压迫").with_additional_words(stock_frame("3").words);
    assert!(s.step(&first, &cfg).is_confirm());
    let mut second = skill_card("假摔").with_additional_words(stock_frame("3").words);
    second.evidence_stale = true;
    assert_eq!(s.step(&second, &cfg), BotAction::Wait(350));
    second.evidence_stale = false;
    for card in [second, skill_card("假摔").with_additional_words(stock_frame("2").words)] {
        assert_eq!(s.step(&card, &cfg), BotAction::Wait(300));
        assert_eq!(s.step(&card, &cfg), BotAction::Wait(180));
        assert!(s.step(&card, &cfg).is_confirm());
    }
    assert_eq!(s.step(&first, &cfg), BotAction::Wait(300));
    assert_eq!(s.step(&first, &cfg), BotAction::Nothing);
    assert!(s.stop_reason().unwrap().contains("仍未关闭"));
    assert_eq!(s.stud_progress().unwrap().close_attempts, 3);
    assert_eq!(s.skill_results.len(), 1);
    assert_eq!(s.skill_results["压迫"], 1);
    assert_eq!(s.stud_progress().unwrap().trained, 1);
}

#[test]
fn release_replay_stud_missing_ok_review_only_for_weak_green_panel() {
    use super::recover_skill_ok;
    let mut o = skill_card("假摔");
    assert!(recover_skill_ok(&o, |_| panic!("already legible")).is_none());
    o.replace_words(vec![o.words[0].clone()]);
    assert!(!super::expected_skill_ok(&o));
    let ok = recover_skill_ok(&o, |_| Some(w("OK"))).unwrap();
    assert!(super::expected_skill_ok(&o.with_additional_words([ok])));
    assert!(recover_skill_ok(&o, |_| Some(w("否"))).is_none());
    assert!(recover_skill_ok(&o, |_| Some(Word {score: 0.8, ..w("OK")})).is_none());
    for conflict in ["取消", "付款确认", "覆盖", "获得", "连接失败"] {
        assert!(recover_skill_ok(&o.with_additional_words([w(conflict)]), |_| panic!("conflict")).is_none());
    }
    o.evidence_stale = true;
    assert!(recover_skill_ok(&o, |_| panic!("stale")).is_none());
    o.evidence_stale = false;
    o.probes.stud_skill_panel = false;
    assert!(recover_skill_ok(&o, |_| panic!("missing panel")).is_none());
}

#[test]
fn release_replay_stud_training_post_acquire_weak_corner_preserves_cooldown() {
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let mut o = detail_frame(true);
    o.words.truncate(4);
    let mut next = w("下一步"); next.x=0.87; next.y=0.92; next.w=0.07;
    let mut words=o.words.clone(); words.push(next); o.replace_words(words);
    o.probes.corner_loading_spinner = true;
    for (training,strong) in [(true,false),(true,true),(false,false),(false,true),(true,false)] {
        let mut s = if training { StudScenario::train() } else { StudScenario::buy() };
        s.ensure_cfg(&cfg);
        assert_eq!(super::classify_stud(&o), super::StudScreen::PostAcquireDetail);
        assert!(super::verified_post_acquire_footer(&o));
        o.probes.corner_loading_verified = strong;
        let mut engine = crate::engine::BotEngine::new(cfg.clone());
        engine.register(Box::new(s));
        let a = engine.tick(&o);
        if strong { assert!(matches!(a.inner(), BotAction::Wait(_)), "{a:?}"); }
        else {
            assert!(a.is_confirm(), "{a:?}");
            if training {
                for weak in [false,true,false,true] {
                    o.probes.corner_loading_spinner=weak;
                    assert!(!engine.tick(&o).is_confirm(),"same page must retain the original cooldown");
                }
            }
        }
        o.probes.corner_loading_spinner=true;
    }
}

#[test]
fn release_replay_stud_loading_over_receipt_does_not_credit_pending_purchase() {
    use crate::BotAction;
    let mut cfg = v2_core::AppConfig::default();
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 1;
    let mut s = StudScenario::buy();
    s.ensure_cfg(&cfg);
    s.buying_gk = false;
    s.phase = super::Phase::BuyAcquired;
    let mut o = detail_frame(true);
    o.probes.corner_loading_spinner = true;
    o.probes.corner_loading_verified = true;
    s.transaction_sent_at = Some(std::time::Instant::now());
    for _ in 0..5 {
        assert_eq!(s.step(&o, &cfg),BotAction::Wait(500));
        assert_eq!(s.outfield_left,1);
        assert!(s.transaction_sent_at.is_some());
    }
    o.probes.corner_loading_verified = false;
    assert_eq!(s.step(&o, &cfg),BotAction::Wait(300));
    assert_eq!(s.outfield_left,0);
    assert!(s.transaction_sent_at.is_none());
    o.probes.corner_loading_verified = true;
    assert!(!s.step(&o, &cfg).is_confirm());
    o.probes.corner_loading_verified = false;
    assert!(s.step(&o, &cfg).is_confirm());
    assert_eq!(s.outfield_left,0);
}

#[test]
fn release_replay_stud_low_resolution_footer_is_navigation_only() {
    let mut o = detail_frame(true);
    let mut words=o.words[..2].to_vec();
    let mut next=w("下一步"); next.x=0.87; next.y=0.92; next.w=0.07;
    words.push(next); for w in &mut words {w.score=0.99;}
    o.replace_words(words);
    o.probes.corner_loading_spinner=true;
    assert!(!super::verified_post_acquire_footer(&o));
    assert_eq!(super::classify_stud(&o),super::StudScreen::PostAcquireDetail);
    let engine=|training:bool| {
        let mut e=crate::engine::BotEngine::new(v2_core::AppConfig::default());
        e.register(Box::new(if training { StudScenario::train() } else { StudScenario::buy() }));
        e
    };
    let mut e=engine(true);
    assert!(e.tick(&o).is_confirm());
    assert!(!e.tick(&o).is_confirm());
    for w in ["购买","取消","付款确认","返回"] {
        let mut e=engine(true);
        let wrong=o.with_additional_words([crate::Word {text:w.into(),x:0.05,y:0.91,w:0.08,h:0.03,score:0.99}]);
        assert!(!e.tick(&wrong).is_confirm(),"{w}");
    }
    o.probes.corner_loading_verified=true;
    assert!(!engine(true).tick(&o).is_confirm());
    o.probes.corner_loading_verified=false;
    let cfg=v2_core::AppConfig::default();
    let mut buy=StudScenario::buy(); buy.ensure_cfg(&cfg);
    buy.phase=super::Phase::BuyAcquired;
    buy.transaction_sent_at=Some(std::time::Instant::now());
    assert!(!buy.step(&o,&cfg).is_confirm());
    assert!(buy.transaction_sent_at.is_some());
}

#[test]
fn release_replay_stud_wrong_position_and_sort_focus_never_authorize_payment() {
    use super::{Phase, StudScreen};
    use crate::BotAction;
    use crate::probes::compute_screen_probes;
    use v2_vision::{load_image_bgra, Frame};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/EfootballBot.Tests/TestData/stud");
    let (bgra,w,h) = load_image_bgra(&root.join("stud_07_sort.png")).unwrap();
    let frame = Frame { bgra, w, h, stride:w*4,dbg:String::new() };
    let mut sort = obs(&["排序","价格","取消"]);
    sort.words[0] = Word { text:"排序".into(), x:0.545,y:0.085,w:0.064,h:0.055,score:0.98 };
    sort.words[1] = Word { text:"价格".into(), x:0.55,y:0.405,w:0.03,h:0.025,score:0.98 };
    sort.probes = compute_screen_probes(&frame,&sort.words);
    assert!(sort.probes.stud_sort_price_focused);
    let mut s=StudScenario::buy();
    s.phase=Phase::BuySortConfirm;
    sort.probes.swap.sort_arrow_up=None;
    assert!(!s.buy_sort_confirm(StudScreen::SortPopup,&sort).is_confirm());
    sort.probes.swap.sort_arrow_up=Some(false);
    assert_eq!(s.buy_sort_confirm(StudScreen::SortPopup,&sort),BotAction::PressY);
    assert_eq!(s.buy_sort_confirm(StudScreen::SortPopup,&sort),BotAction::PressY);
    assert!(!s.buy_sort_confirm(StudScreen::SortPopup,&sort).is_confirm());
    let mut s=StudScenario::buy();
    sort.probes.swap.sort_arrow_up=Some(true);
    sort.probes.stud_sort_price_focused=false;
    assert_eq!(s.buy_sort_confirm(StudScreen::SortPopup,&sort),BotAction::DpadDown.with_wait(350));
    sort.probes.stud_sort_price_focused=true;
    assert!(s.buy_sort_confirm(StudScreen::SortPopup,&sort).is_confirm());
    s.phase=Phase::BuyDetail;
    s.buying_gk=false;
    assert_eq!(s.buy_detail(StudScreen::ContractDetail,&contract_detail(true)),BotAction::Back.with_wait(600));
    assert_eq!(s.wrong_candidates,1);
    s.phase=Phase::BuyDetail;
    let mut unclear=contract_detail(false); unclear.words.pop();
    assert!(!s.buy_detail(StudScreen::ContractDetail,&unclear).is_confirm());
    let mut ambiguous=contract_detail(false); ambiguous.words.push(contract_detail(true).words.pop().unwrap());
    assert!(!s.buy_detail(StudScreen::ContractDetail,&ambiguous).is_confirm());
    assert!(s.buy_detail(StudScreen::ContractDetail,&contract_detail(false)).is_confirm());

    // Real OCR for both formal tiers, on checked-in public screenshots.
    // A precise digit/crop/position guard must work with actual OCR boxes
    // rather than only hand-authored ideal labels.
    use v2_core::config::OcrModelTier;
    use v2_vision::{Ep, Vision, VisionOptions};
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = repo.join("src/EfootballBot/models");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg=v2_core::AppConfig { ocr_tier:tier, ..Default::default() };
        let mut vision=Vision::from_models_dir(&models,Ep::Cpu,VisionOptions { tier, ..Default::default() }).unwrap();
        for sample in ["stud_07_sort.png","stud_08_contract_detail.png","stud_09_payment.png"] {
            let mut engine=crate::engine::BotEngine::new(cfg.clone());
            engine.register(Box::new(StudScenario::buy()));
            let (bgra,w,h)=load_image_bgra(&root.join(sample)).unwrap();
            let frame=Frame { bgra,w,h,stride:w*4,dbg:String::new() };
            let observed=engine.observe(&frame,&mut vision).unwrap();
            if sample.contains("sort") {
                assert!(observed.probes.stud_sort_price_focused,"{tier:?} {sample}: {:?}",observed.words);
                assert_eq!(observed.probes.swap.sort_arrow_up,Some(true),"{tier:?} {sample}");
            } else if sample.contains("detail") {
                assert_eq!(super::contract_player_is_gk(&observed),Some(true),"{tier:?} {sample}: {:?}",observed.words);
            } else {
                assert_eq!(observed.probes.stud_transaction_focus,Some(false),"{tier:?} {sample}");
                assert_eq!(observed.probes.stud_amount_review,Some("0"),"{tier:?} {sample}");
            }
        }
    }
}

#[test]
fn release_replay_stud_journal_blocks_prior_pending_and_restores_confirmed_quota() {
    use super::{journal, Phase, StudScreen};
    use crate::{BotAction, scenario::StudDelivery};
    use std::sync::Arc;
    let dir = std::env::temp_dir().join(format!("efb-stud-durable-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let mut cfg = v2_core::AppConfig { dry_run: false, ..Default::default() };
    cfg.stud_training.buy_goalkeeper_count=0;
    cfg.stud_training.buy_outfield_count=2;
    let mut s=StudScenario::buy();
    s.configure_stud_guard(dir.clone(),Arc::new(||Some(1)));
    s.ensure_cfg(&cfg);
    s.initialize_guard(&cfg).unwrap();
    s.phase=Phase::BuyPayment;
    let mut payment=Observation { words:transaction_words(false), ..Default::default() };
    payment.probes.has_pixels=true;
    payment.probes.stud_transaction_focus=Some(true);
    assert_eq!(s.buy_payment(StudScreen::PaymentConfirm,&payment),BotAction::Wait(350));
    assert!(journal::guard_summary(&dir,1).unwrap().is_none());
    payment.probes.stud_amount_review=Some("nonzero");
    assert_eq!(s.buy_payment(StudScreen::PaymentConfirm,&payment),BotAction::Wait(350));
    payment.probes.stud_amount_review=Some("0");
    assert_eq!(s.buy_payment(StudScreen::PaymentConfirm,&payment),BotAction::Confirm);
    assert_eq!(journal::guard_summary(&dir,1).unwrap().unwrap().pending,Some("buy_outfield"));
    // A known pre-press rejection is safe to retry and never burns the quota.
    s.finish_stud_debit(StudDelivery::BlockedBeforePress);
    assert_eq!(journal::guard_summary(&dir,1).unwrap().unwrap().pending,None);
    assert_eq!(s.outfield_left,2);
    assert_eq!(s.buy_payment(StudScreen::PaymentConfirm,&payment),BotAction::Confirm);
    s.finish_stud_debit(StudDelivery::ProxyRead);
    // Simulate process death; a fresh instance must not approve old payment.
    let mut reopened=StudScenario::buy();
    reopened.configure_stud_guard(dir.clone(),Arc::new(||Some(1)));
    assert_eq!(reopened.step(&payment,&cfg),BotAction::Nothing);
    assert!(reopened.should_stop());
    assert_eq!(journal::guard_summary(&dir,1).unwrap().unwrap().outfield_left,2);
    journal::reconcile_guard(&dir,1,true).unwrap();
    assert!(journal::reconcile_guard(&dir,1,true).is_err());
    reopened.reset();
    reopened.ensure_cfg(&cfg);
    reopened.initialize_guard(&cfg).unwrap();
    assert_eq!(reopened.outfield_left,1);
    // Replaying a verified old receipt while navigating does not count again.
    let mut receipt=obs(&["获得","OK","在我的球队球员查看新球员"]);
    receipt.probes.has_pixels=true;
    assert!(reopened.step(&receipt,&cfg).is_confirm());
    assert_eq!(reopened.outfield_left,1);
    reopened.phase=Phase::BuyPayment;
    assert_eq!(reopened.buy_payment(StudScreen::PaymentConfirm,&payment),BotAction::Confirm);
    reopened.finish_stud_debit(StudDelivery::ProxyRead);
    assert_eq!(reopened.buy_acquired(StudScreen::AcquiredPopup,&receipt),BotAction::Confirm);
    assert_eq!(journal::guard_summary(&dir,1).unwrap().unwrap().outfield_left,0);
    assert_eq!(reopened.buy_finish(),BotAction::Nothing);
    let completed = journal::guard_summary(&dir,1).unwrap().unwrap();
    assert!(completed.completed && completed.pending.is_none());
    reopened.reset();
    reopened.ensure_cfg(&cfg);
    reopened.initialize_guard(&cfg).unwrap();
    assert_eq!(reopened.outfield_left,0);
    assert!(reopened.goal_completed() && reopened.should_stop());
    journal::discard_reconciled_guard(&dir,1).unwrap(); // explicitly start a new batch
    reopened.reset();
    reopened.ensure_cfg(&cfg);
    reopened.initialize_guard(&cfg).unwrap();
    assert_eq!(reopened.outfield_left,2);
    assert!(!reopened.goal_completed());
    std::fs::remove_dir(dir.join("stud-journal")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn release_replay_stud_journal_unwritable_or_unknown_account_blocks_confirmation() {
    use super::Phase;
    use crate::BotAction;
    use std::sync::Arc;
    let dir=std::env::temp_dir().join(format!("efb-stud-bad-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::write(&dir,b"not-directory").unwrap();
    let mut cfg = v2_core::AppConfig { dry_run: false, ..Default::default() };
    cfg.stud_training.buy_goalkeeper_count=0;
    cfg.stud_training.buy_outfield_count=1;
    let mut s=StudScenario::buy();
    s.configure_stud_guard(dir.clone(),Arc::new(||Some(1)));
    s.ensure_cfg(&cfg);
    let mut payment=Observation{words:transaction_words(false),..Default::default()};
    payment.probes.has_pixels=true;
    payment.probes.stud_transaction_focus=Some(true);
    payment.probes.stud_amount_review=Some("0");
    // Existing record path cannot be read; no side-effecting action even on
    // a fully recognized payment dialog.
    s.phase=Phase::BuyPayment;
    assert_eq!(s.step(&payment,&cfg),BotAction::Nothing);
    assert!(s.should_stop());
    let mut s=StudScenario::buy();
    s.configure_stud_guard(dir.clone(),Arc::new(||None));
    s.ensure_cfg(&cfg);
    s.phase=Phase::BuyPayment;
    assert_eq!(s.step(&payment,&cfg),BotAction::Nothing);
    assert!(s.should_stop());
    std::fs::remove_file(dir).unwrap();
}


#[test]
fn release_replay_stud_partial_list_exhaustion_retains_confirmed_quota() {
    use super::{journal, StudScreen};
    use std::sync::Arc;
    for chained in [false, true] {
        let dir = std::env::temp_dir().join(format!("efb-offline-audit-{}-{}-{}", std::process::id(),chained,std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut cfg = v2_core::AppConfig { dry_run: false, ..Default::default() };
        cfg.stud_training.buy_outfield_count=2;
        cfg.stud_training.buy_goalkeeper_count=0;
        cfg.stud_training.skill_card_all=false;
        cfg.stud_training.skill_card_count=5;
        let start=|| {
            let mut s=if chained {StudScenario::buy_and_train()} else {StudScenario::train()};
            s.configure_stud_guard(dir.clone(),Arc::new(||Some(1)));
            s.ensure_cfg(&cfg);
            s.initialize_guard(&cfg).unwrap();
            s
        };
        let mut s=start();
        s.training=true;
        s.outfield_left=0;
        s.list_count_exact=true;
        s.list_player_count=2;
        for _ in 0..2 {
            s.skill_completed=true;
            s.persist_guard(None).unwrap();
            let entry=journal::guard_summary(&dir,1).unwrap().unwrap();
            println!("chain={chained}: saved trained={}, remaining={}",entry.trained,entry.train_remaining);
            s.train_skill_back_list(StudScreen::SquadList,&obs(&[]));
        }
        let exists=journal::guard_summary(&dir,1).unwrap().is_some();
        let r=start();
        println!("goal={} stop={} ledger_exists={} reopened train={} trained={} remaining={} outfield_left={}",s.goal_completed(),s.should_stop(),exists,r.training,r.trained_runs,r.train_remaining,r.outfield_left);
        assert!(!s.goal_completed() && s.should_stop());
        assert!(exists && r.train_remaining==3 && r.trained_runs==2 && r.training && r.outfield_left==0);
        assert!(!journal::guard_summary(&dir,1).unwrap().unwrap().completed);
        journal::clear(&dir,1).unwrap();
        std::fs::remove_dir(dir.join("stud-journal")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}

#[test]
fn release_replay_stud_pause_invalidates_pre_submit_player_identity() {
    use super::{journal, StudScreen};
    use std::{sync::Arc,time::{Duration,Instant}};
    let dir = std::env::temp_dir().join(format!("efb-offline-pause-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let mut cfg = v2_core::AppConfig { dry_run: false, ..Default::default() };
    cfg.stud_training.buy_outfield_count=0;
    cfg.stud_training.buy_goalkeeper_count=1;
    let mut s=StudScenario::buy();
    s.configure_stud_guard(dir.clone(),Arc::new(||Some(1)));
    s.ensure_cfg(&cfg);
    s.initialize_guard(&cfg).unwrap();
    s.buying_gk=true;
    s.phase=super::Phase::BuyDetail;
    assert!(s.buy_detail(StudScreen::ContractDetail,&contract_detail(true)).is_confirm());
    let now=Instant::now();
    s.on_pause_changed(true, now - Duration::from_secs(24));
    s.on_pause_changed(false, now);
    let mut d=debit_dialog(false);
    d.probes.stud_amount_review=Some("0");
    let action=s.step(&d,&cfg);
    println!("fresh 0 GP payment only after pause: action={action:?}, journal={:?}",journal::guard_summary(&dir,1));
    assert!(!action.is_confirm());
    assert!(journal::guard_summary(&dir,1).unwrap().is_none());
    // Fresh verified category and stage are needed to authorize payment again.
    s.phase=super::Phase::BuyDetail;
    assert!(s.buy_detail(StudScreen::ContractDetail,&contract_detail(true)).is_confirm());
    assert!(s.step(&d,&cfg).is_confirm());
    assert_eq!(journal::guard_summary(&dir,1).unwrap().unwrap().pending,Some("buy_gk"));
    journal::clear(&dir,1).unwrap();
    std::fs::remove_dir(dir.join("stud-journal")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}


#[test]
fn release_replay_stud_completion_survives_queue_handoff_crash() {
    use super::{journal,StudScreen};
    use std::sync::Arc;
    let dir=std::env::temp_dir().join(format!("efb-audit-queue-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let mut cfg=v2_core::AppConfig { dry_run:false, ..Default::default() };
    cfg.stud_training.skill_card_all=false;
    cfg.stud_training.skill_card_count=1;
    let start=|| {
        let mut s=StudScenario::train();
        s.configure_stud_guard(dir.clone(),Arc::new(||Some(1)));
        s.ensure_cfg(&cfg);
        s.initialize_guard(&cfg).unwrap();
        s
    };
    let mut s=start();
    s.skill_completed=true;
    s.persist_guard(None).unwrap();
    assert_eq!(journal::guard_summary(&dir,1).unwrap().unwrap().train_remaining,0);
    s.train_skill_back_list(StudScreen::SquadList,&obs(&[]));
    assert!(s.goal_completed());
    let mut engine=crate::engine::BotEngine::new(cfg.clone());
    engine.register(Box::new(s));
    engine.set_queue_chain(vec!["intlweekly".into()]);
    let out=engine.poll_side_channels();
    let ledger=journal::guard_summary(&dir,1).unwrap();
    println!("queue: ledger={ledger:?}, delivered_completion={:?}, stop_requested={}, returning_to_menu={}",out.queue_task_completed,out.stop_requested,out.logs.iter().any(|l|l.contains("任务接力")));
    assert!(ledger.as_ref().is_some_and(|r| r.completed && r.train_remaining == 0 && r.pending.is_none()));
    assert!(out.queue_task_completed.is_none() && !out.stop_requested);
    drop(engine);
    let reopened=start();
    println!("if old queue reopens workshop: trained={} remaining={}",reopened.trained_runs,reopened.train_remaining);
    assert_eq!(reopened.train_remaining,0);
    assert_eq!(reopened.trained_runs,1);
    assert!(reopened.goal_completed() && reopened.should_stop());
    journal::discard_reconciled_guard(&dir,1).unwrap();
    let new=start();
    assert_eq!(new.train_remaining,1);
    assert_eq!(new.trained_runs,0);
    assert!(!new.goal_completed());
    std::fs::remove_dir(dir.join("stud-journal")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}


#[test]
fn release_replay_stud_first_frame_config_must_match_reviewed_start() {
    use super::Phase;
    use crate::BotAction;
    let cfg = v2_core::AppConfig::default();
    let mut s = StudScenario::buy();
    let review = (cfg.stud_training.buy_goalkeeper_count, cfg.stud_training.buy_outfield_count,
        cfg.stud_training.train_goalkeepers, cfg.stud_training.skill_card_count,
        cfg.stud_training.skill_card_all);
    s.bind_stud_start_config(review);
    s.reset();
    let mut changed = cfg.clone();
    changed.stud_training.buy_outfield_count = review.1 + 1;
    s.phase = Phase::BuyPayment;
    assert_eq!(s.step(&debit_dialog(false),&changed),BotAction::Nothing);
    assert!(s.should_stop());
    assert!(s.stop_reason().unwrap().contains("配置在启动审核后发生变化"));
}

#[test]
fn release_replay_stud_paused_single_step_never_consumes_and_resume_reselects() {
    use super::Phase;
    let cfg = v2_core::AppConfig::default();
    let now = std::time::Instant::now();
    for training in [false,true] {
        let mut s = if training { StudScenario::train() } else { StudScenario::buy() };
        s.phase = if training { Phase::TrainSkillConfirm } else { Phase::BuyPayment };
        let dialog = debit_dialog(training);
        s.on_pause_changed(true,now);
        assert!(!s.step(&dialog,&cfg).is_confirm());
        assert!(!s.stud_debit_requested());
        s.on_pause_changed(false,now);
        assert!(!s.step(&dialog,&cfg).is_confirm());
        assert!(s.transaction_sent_at.is_none());
    }
}


#[test]
fn release_replay_stud_account_change_after_initialization_stops_before_navigation() {
    use crate::BotAction;
    use std::sync::{Arc,atomic::{AtomicU32,Ordering}};
    let dir=std::env::temp_dir().join(format!("efb-stud-account-binding-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let mut cfg = v2_core::AppConfig { dry_run:false, ..Default::default() };
    cfg.stud_training.buy_outfield_count=1;
    let current = Arc::new(AtomicU32::new(1));
    let reader=Arc::clone(&current);
    let mut s = StudScenario::buy();
    s.configure_stud_guard(dir.clone(),Arc::new(move||Some(reader.load(Ordering::SeqCst))));
    let list=obs(&["普通球员","排序","筛选"]);
    assert!(!s.step(&list,&cfg).is_confirm());
    assert!(!s.should_stop());
    current.store(2,Ordering::SeqCst);
    assert_eq!(s.step(&list,&cfg),BotAction::Nothing);
    assert!(s.should_stop());
    assert!(s.stop_reason().unwrap().contains("账号已发生变化"));
    assert!(super::journal::guard_summary(&dir,2).unwrap().is_none());
}

#[test]
fn stud_step_guide_enforces_verified_other_module_guards() {
    let mut s = StudScenario::buy();
    let cfg = v2_core::AppConfig::default();
    let w_at = |text: &str, x: f32, y: f32| crate::Word {
        text: text.into(), x, y, w: 0.06, h: 0.035, score: 0.98,
    };
    // Raw unguarded keywords without visible 返回 must NOT trigger Back in StudScenario::step.
    for raw in [
        vec![w_at("挑战清单", 0.10, 0.10)],
        vec![w_at("对阵AI", 0.30, 0.12), w_at("对阵玩家", 0.60, 0.12)],
        vec![w_at("活动列表", 0.10, 0.10)],
        vec![w_at("天梯", 0.10, 0.10)],
    ] {
        let mut frame = Observation::default();
        frame.probes.has_pixels = true;
        frame.replace_words(raw);
        assert!(!s.step(&frame, &cfg).is_back(), "raw keyword must not bypass verified_other_module_back");
    }
    // Valid other-module page with bottom-left 返回 works, while stale/loading/modal/sensitive block it.
    let mut valid = Observation::default();
    valid.probes.has_pixels = true;
    valid.replace_words(vec![
        w_at("对阵AI类别", 0.18, 0.65),
        w_at("对阵玩家类别", 0.62, 0.65),
        w_at("返回", 0.08, 0.92),
    ]);
    for variant in 0..4 {
        let mut blocked = valid.clone();
        match variant {
            0 => blocked.evidence_stale = true,
            1 => {
                blocked.probes.corner_loading_spinner = true;
                blocked.probes.corner_loading_verified = true;
            }
            2 => blocked.probes.dialog_panel_on_black = true,
            3 => blocked.words.push(w_at("购买", 0.45, 0.50)),
            _ => unreachable!(),
        }
        let mut guard_s = StudScenario::buy();
        assert!(!guard_s.step(&blocked, &cfg).is_back(), "blocked variant {variant}");
    }
    let mut ok_s = StudScenario::buy();
    assert!(ok_s.step(&valid, &cfg).is_back());
}

#[test]
fn stud_main_menu_banner_down_probes_are_bounded_and_cold_unknown_waits() {
    use crate::BotAction;
    let mut s = StudScenario::buy();
    let cfg = v2_core::AppConfig::default();
    let mut frame = submenu("游戏主菜单", &[
        ("比赛", 0.147, 0.82), ("我的球队", 0.323, 0.82), ("合约", 0.50, 0.82),
    ]);
    frame.probes.has_pixels = true;
    // Cold start with neither top nor bottom focus waits and never presses Down or Confirm.
    assert_eq!(s.step(&frame, &cfg), BotAction::Wait(350));
    assert_eq!(s.main_menu_down_probes, 0);
    // Top tab verified -> DpadDown and arms bounded probes.
    frame.probes.stud_top_focus_verified = true;
    assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown.with_wait(350));
    assert_eq!(s.main_menu_down_probes, 3);
    // Intermediate banner (neither top nor bottom focus) settles 1 frame before each bounded Down (max 3).
    frame.probes.stud_top_focus_verified = false;
    for _ in 0..3 {
        assert_eq!(s.step(&frame, &cfg), BotAction::Wait(350));
        assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown.with_wait(350));
    }
    assert_eq!(s.step(&frame, &cfg), BotAction::Wait(350));
    assert_eq!(s.step(&frame, &cfg), BotAction::Wait(350));
    // Returning to the top tab after ambiguous frames is not progress.
    frame.probes.stud_top_focus_verified = true;
    assert_eq!(s.step(&frame, &cfg), BotAction::Wait(350));
    // A genuinely new navigation session may traverse the banner and land on the target.
    s.reset();
    assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown.with_wait(350));
    frame.probes.stud_top_focus_verified = false;
    assert_eq!(s.step(&frame, &cfg), BotAction::Wait(350));
    assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown.with_wait(350));
    frame.probes.stud_main_focus_x = Some(0.50);
    assert_eq!(s.step(&frame, &cfg), BotAction::Confirm.with_wait(1800));
    assert_eq!(s.main_menu_down_probes, 0);
}

#[test]
fn stud_submenu_unknown_focused_card_steps_toward_visible_target_without_confirming() {
    use crate::BotAction;
    // Unknown seasonal card focused at x=0.2 while 普通球员 is unambiguously visible at x=0.8.
    let rows = [("节日特辑", 0.08, 0.72), ("组合包", 0.42, 0.72), ("普通球员", 0.80, 0.35)];
    let left_unknown = focused_submenu("合约", &rows, 0.2, 0.522);
    assert_eq!(
        StudScenario::enter_submenu_tile(super::StudScreen::ContractHome, &left_unknown, "普通球员"),
        BotAction::DpadRight.with_wait(350)
    );
    // Even if focused card outline is near x=0.8, if its focused label doesn't match target
    // (e.g., typo/misread), NEVER confirm.
    let near_typo = focused_submenu("合约", &[("节日特辑", 0.69, 0.35), ("普通球", 0.69, 0.79)], 0.8, 0.344);
    assert_eq!(
        StudScenario::enter_submenu_tile(super::StudScreen::ContractHome, &near_typo, "普通球员"),
        BotAction::Wait(350)
    );
    // Target absent -> Wait(350), and buy_go_normal populates an actionable review_reason.
    let missing_target = focused_submenu("合约", &[("节日特辑", 0.08, 0.72)], 0.2, 0.522);
    let mut s = StudScenario::buy();
    s.phase = super::Phase::BuyGoNormal;
    assert_eq!(s.buy_go_normal(super::StudScreen::ContractHome, &missing_target), BotAction::Wait(350));
    assert_eq!(s.review_reason, Some("子菜单焦点卡片标题未命中目标列表"));
    let mut no_outline = missing_target;
    no_outline.probes.stud_submenu_focus_x = None;
    assert_eq!(s.buy_go_normal(super::StudScreen::ContractHome, &no_outline), BotAction::Wait(350));
    assert_eq!(s.review_reason, Some("子菜单未核实当前卡片焦点边框"));
}
#[test]
fn release_replay_stud_same_top_focus_never_refills_down_budget() {
    use crate::BotAction;
    let mut s = StudScenario::buy();
    let cfg = v2_core::AppConfig::default();
    let mut top = submenu("游戏主菜单", &[
        ("比赛", 0.147, 0.82), ("我的球队", 0.323, 0.82), ("合约", 0.50, 0.82),
    ]);
    top.probes.has_pixels = true;
    top.probes.stud_top_focus_verified = true;
    let mut banner = top.clone();
    banner.probes.stud_top_focus_verified = false;
    let mut unknown = banner.clone();
    unknown.replace_words(Vec::new());
    let mut stale = top.clone();
    stale.evidence_stale = true;
    let down = BotAction::DpadDown.with_wait(350);
    let mut sent = 0;
    for frame in [&top, &top, &top, &stale, &unknown, &top, &banner,
        &top, &banner, &top, &unknown, &top, &top, &banner, &top] {
        let a = s.step(frame, &cfg);
        assert!(!a.is_confirm(), "no confirmed bottom focus: {a:?}");
        sent += usize::from(a == down);
    }
    assert_eq!(sent, 4, "one initial Down plus at most three retries across repeated/lost focus");
    for _ in 0..3 {
        assert_eq!(s.step(&top, &cfg), BotAction::Wait(350));
    }
    // A dialog/navigation clear or simultaneous conflicting outlines is not progress.
    s.clear_dialog_navigation();
    let mut conflict = top.clone();
    conflict.probes.stud_main_focus_x = Some(0.50);
    assert_eq!(s.step(&conflict, &cfg), BotAction::Wait(350));
    assert_eq!(s.step(&top, &cfg), BotAction::Wait(350));
    // Proven bottom focus is real progress, not a momentary lost label.
    let mut bottom = banner;
    bottom.probes.stud_main_focus_x = Some(0.50);
    assert_eq!(s.step(&bottom, &cfg), BotAction::Confirm.with_wait(1800));
    assert_eq!(s.step(&top, &cfg), down);
}

#[test]
fn release_replay_stud_pause_resume_rearms_top_focus_budget() {
    use crate::BotAction;
    let mut s = StudScenario::buy();
    let cfg = v2_core::AppConfig::default();
    let mut top = submenu("游戏主菜单", &[
        ("比赛", 0.147, 0.82), ("我的球队", 0.323, 0.82), ("合约", 0.50, 0.82),
    ]);
    top.probes.has_pixels = true;
    top.probes.stud_top_focus_verified = true;
    let down = BotAction::DpadDown.with_wait(350);
    let mut sent = 0;
    for _ in 0..10 {
        sent += usize::from(s.step(&top, &cfg) == down);
    }
    assert_eq!(sent, 4);
    assert_eq!(s.step(&top, &cfg), BotAction::Wait(350));
    // Explicit pause/resume lets a human reposition focus; budget must re-arm once.
    let t0 = std::time::Instant::now();
    s.on_pause_changed(true, t0);
    s.on_pause_changed(false, t0 + std::time::Duration::from_secs(2));
    let mut rearmed_sent = 0;
    for _ in 0..10 {
        rearmed_sent += usize::from(s.step(&top, &cfg) == down);
    }
    assert_eq!(rearmed_sent, 4);
    assert_eq!(s.step(&top, &cfg), BotAction::Wait(350));
}

#[test]
fn release_replay_stud_navigation_blocks_purchase_overlay_without_buttons() {
    use crate::BotAction;
    use std::path::Path;
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let img_path = repo.join("tests/EfootballBot.Tests/TestData/stud/stud_01_main_menu.png");
    let models = repo.join("src/EfootballBot/models");
    let (bgra, w, h) = load_image_bgra(&img_path).unwrap();
    let frame = Frame { bgra, w, h, stride: w * 4, dbg: "stud_01_main_menu.png".into() };
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = v2_core::AppConfig { ocr_tier: tier, dry_run: true, ..Default::default() };
        let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
        let mut engine = crate::engine::BotEngine::new(cfg.clone());
        let base_obs = engine.observe(&frame, &mut vision).unwrap();
        // Clean real main menu frame keeps normal navigation confirmation speed.
        let mut clean_s = StudScenario::buy();
        let clean_act = clean_s.step(&base_obs, &cfg);
        assert_eq!(clean_act, BotAction::Confirm.with_wait(1800), "{tier:?} clean main menu: {clean_act:?}");
        // Synthetic purchase overlay without recognized buttons must never confirm or move.
        let mut overlay = base_obs.clone();
        let mut words = overlay.words.clone();
        words.push(crate::Word { text: "是否购买".into(), x: 0.42, y: 0.36, w: 0.16, h: 0.05, score: 0.99 });
        words.push(crate::Word { text: "100 GP".into(), x: 0.44, y: 0.48, w: 0.12, h: 0.04, score: 0.99 });
        overlay.replace_words(words);
        overlay.popup_buttons.clear();
        let mut blocked_s = StudScenario::buy();
        let blocked_act = blocked_s.step(&overlay, &cfg);
        assert_eq!(blocked_act, BotAction::Wait(350), "{tier:?} purchase overlay: {blocked_act:?}");
    }
}

#[test]
fn stud_wgc_titlebar_coordinates_match_client_focus_end_to_end() {
    use crate::BotAction;
    let pad_titlebar = |f: &v2_vision::Frame, bar: u32| -> v2_vision::Frame {
        let h = f.h + bar;
        let mut bgra = vec![20u8; (f.w * h * 4) as usize];
        bgra[(bar * f.stride) as usize..].copy_from_slice(&f.bgra);
        v2_vision::Frame { bgra, w: f.w, h, stride: f.stride, dbg: format!("{}+bar{bar}", f.dbg) }
    };
    let shift_word = |text: &str, cx_val: f32, cy_val: f32, bar: f32, client_h: f32| -> crate::Word {
        let total_h = client_h + bar;
        let h = 0.03 * client_h / total_h;
        let cy_frame = (bar + cy_val * client_h) / total_h;
        crate::Word { text: text.into(), x: cx_val - 0.04, y: cy_frame - h * 0.5, w: 0.08, h, score: 0.98 }
    };
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (bgra_m, wm, hm) = v2_vision::load_image_bgra(
        &repo.join("tests/EfootballBot.Tests/TestData/stud/stud_01_main_menu.png")
    ).unwrap();
    let raw_m = v2_vision::Frame { bgra: bgra_m, w: wm, h: hm, stride: wm * 4, dbg: "main".into() };
    let (bgra_c, wc, hc) = v2_vision::load_image_bgra(
        &repo.join("tests/EfootballBot.Tests/TestData/stud/stud_04_contract_normal.png")
    ).unwrap();
    let raw_c = v2_vision::Frame { bgra: bgra_c, w: wc, h: hc, stride: wc * 4, dbg: "contract".into() };

    let clone_frame = |f: &v2_vision::Frame| v2_vision::Frame {
        bgra: f.bgra.clone(), w: f.w, h: f.h, stride: f.stride, dbg: f.dbg.clone(),
    };
    for bar in [0u32, 39u32] {
        let fm = if bar == 0 { clone_frame(&raw_m) } else { pad_titlebar(&raw_m, bar) };
        let mw = vec![
            shift_word("游戏主菜单", 0.28, 0.08, bar as f32, hm as f32),
            shift_word("比赛", 0.147, 0.82, bar as f32, hm as f32),
            shift_word("我的球队", 0.323, 0.82, bar as f32, hm as f32),
            shift_word("合约", 0.50, 0.82, bar as f32, hm as f32),
        ];
        let mut om = crate::Observation::default();
        om.replace_words(mw);
        om.probes = crate::probes::compute_screen_probes(&fm, &om.words);
        assert_eq!(StudScenario::stud_main_menu_action(&om, "合约"), BotAction::Confirm.with_wait(1800), "bar={bar}");

        let fc = if bar == 0 { clone_frame(&raw_c) } else { pad_titlebar(&raw_c, bar) };
        // Boundary heading at client y=0.15 -> full-frame y=0.194 (> 0.17) when bar=39.
        let cw = vec![
            shift_word("合约", 0.10, 0.15, bar as f32, hc as f32),
            shift_word("普通球员", 0.80, 0.34, bar as f32, hc as f32),
        ];
        let mut oc = crate::Observation::default();
        oc.replace_words(cw);
        oc.probes = crate::probes::compute_screen_probes(&fc, &oc.words);
        assert_eq!(super::classify_stud(&oc), super::StudScreen::ContractHome, "bar={bar}");
        assert_eq!(StudScenario::enter_submenu_tile(super::StudScreen::ContractHome, &oc, "普通球员"),
            BotAction::Confirm.with_wait(1600), "bar={bar}");
    }
}

#[test]
fn release_replay_stud_dual_focus_conflict_waits_without_spending_budget() {
    use crate::BotAction;
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (mut bgra, w, h) = v2_vision::load_image_bgra(
        &repo.join("tests/EfootballBot.Tests/TestData/stud/stud_02_main_menu_myteam.png")
    ).unwrap();
    let stride = w * 4;
    // Draw a crisp bright bottom tile outline (with dark exterior backing so it beats real tile art)
    // onto the real top-tab-focused screenshot.
    let (l, r) = ((w as f32 * (0.50 - 0.086)).round() as usize, (w as f32 * (0.50 + 0.086)).round() as usize);
    let (t, b) = ((h as f32 * 0.592).round() as usize, (h as f32 * 0.808).round() as usize);
    for y in t.saturating_sub(6)..=(b + 6).min(h as usize - 1) {
        for x in l.saturating_sub(6)..=(r + 6).min(w as usize - 1) {
            let on_inner = (x == l || x == r || x == l + 1 || x == r - 1) && y >= t && y <= b
                || (y == t || y == b || y == t + 1 || y == b - 1) && x >= l && x <= r;
            let on_outer = (x < l || x > r) && y >= t.saturating_sub(6) && y <= b + 6
                || (y < t || y > b) && x >= l.saturating_sub(6) && x <= r + 6;
            if on_inner {
                let i = y * stride as usize + x * 4;
                bgra[i..i + 3].fill(220);
            } else if on_outer {
                let i = y * stride as usize + x * 4;
                bgra[i..i + 3].fill(15);
            }
        }
    }
    let frame = v2_vision::Frame { bgra, w, h, stride, dbg: "dual_focus".into() };
    let mut obs = Observation::default();
    obs.replace_words(vec![
        Word { text: "游戏主菜单".into(), x: 0.26, y: 0.068, w: 0.04, h: 0.024, score: 0.95 },
        Word { text: "比赛".into(), x: 0.127, y: 0.808, w: 0.04, h: 0.024, score: 0.95 },
        Word { text: "我的球队".into(), x: 0.303, y: 0.808, w: 0.04, h: 0.024, score: 0.95 },
        Word { text: "合约".into(), x: 0.48, y: 0.808, w: 0.04, h: 0.024, score: 0.95 },
    ]);
    obs.probes = crate::probes::compute_screen_probes(&frame, &obs.words);
    assert!(obs.probes.stud_focus_conflict, "dual outline must expose stud_focus_conflict");
    assert_eq!(obs.probes.stud_main_focus_x, None);
    assert!(!obs.probes.stud_top_focus_verified);

    let mut s = StudScenario::buy();
    let cfg = v2_core::AppConfig::default();
    let mut top = obs.clone();
    top.probes.stud_focus_conflict = false;
    top.probes.stud_top_focus_verified = true;
    // Arm budget with 1 initial DpadDown (3 probes remain).
    assert_eq!(s.step(&top, &cfg), BotAction::DpadDown.with_wait(350));
    assert_eq!(s.main_menu_down_probes, 3);
    // Repeated dual-focus conflict frames must Wait without emitting DpadDown or draining budget.
    for _ in 0..4 {
        assert_eq!(s.step(&obs, &cfg), BotAction::Wait(350));
        assert_eq!(s.main_menu_down_probes, 3);
    }
}

#[test]
fn buy_skips_sort_when_top_two_cards_are_verified_zero_gp() {
    use super::{Phase, StudScenario, StudScreen};
    use crate::{BotAction, Word};
    let make = |extra: Vec<Word>| {
        let mut list = obs(&[]);
        list.probes.has_pixels = true;
        list.words = vec![
            Word { text: "普通球员".into(), x: 0.14, y: 0.08, w: 0.08, h: 0.04, score: 0.95 },
            Word { text: "排序".into(), x: 0.30, y: 0.93, w: 0.04, h: 0.03, score: 0.95 },
            Word { text: "筛选".into(), x: 0.56, y: 0.93, w: 0.04, h: 0.03, score: 0.95 },
            Word { text: "G 0".into(), x: 0.77, y: 0.25, w: 0.04, h: 0.03, score: 0.95 },
            Word { text: "0".into(), x: 0.78, y: 0.43, w: 0.02, h: 0.03, score: 0.95 },
        ];
        list.words.extend(extra);
        list
    };
    let by_name = make(vec![
        Word { text: "Gedeon Verlaine".into(), x: 0.26, y: 0.24, w: 0.14, h: 0.03, score: 0.95 },
        Word { text: "Raquel Lombardi".into(), x: 0.26, y: 0.41, w: 0.14, h: 0.03, score: 0.95 },
    ]);
    let by_badge = make(vec![
        Word { text: "55 GK".into(), x: 0.15, y: 0.24, w: 0.05, h: 0.03, score: 0.92 },
        Word { text: "56 SS".into(), x: 0.15, y: 0.41, w: 0.05, h: 0.03, score: 0.92 },
    ]);
    for list in [by_name, by_badge] {
        assert!(super::contract_list_already_free_sorted(&list));
        let mut s = StudScenario::buy();
        s.gk_left = 1;
        s.phase = Phase::BuySortOpen;
        assert_eq!(s.buy_sort_open(StudScreen::ContractPlayerList, &list), BotAction::DpadUp);
        assert!(s.sort_skipped);
        assert_eq!(s.phase, Phase::BuyDetail);
    }
}

#[test]
fn buy_does_not_skip_sort_on_paid_split_stale_or_single_zero_list() {
    use super::{Phase, StudScenario, StudScreen};
    use crate::{BotAction, Word};
    let w = |text: &str, x: f32, y: f32, score: f32| Word {
        text: text.into(),
        x,
        y,
        w: 0.03,
        h: 0.03,
        score,
    };
    let make = |prices: Vec<Word>, cards: Vec<Word>| {
        let mut o = obs(&[]);
        o.probes.has_pixels = true;
        o.words = vec![
            w("普通球员", 0.14, 0.08, 0.95),
            w("排序", 0.30, 0.93, 0.95),
            w("筛选", 0.56, 0.93, 0.95),
        ];
        o.words.extend(prices);
        o.words.extend(cards);
        o
    };
    let ok_cards = || {
        vec![
            w("Gedeon Verlaine", 0.26, 0.24, 0.95),
            w("Raquel Lombardi", 0.26, 0.41, 0.95),
        ]
    };
    let mut stale = make(vec![w("0", 0.77, 0.25, 0.95), w("0", 0.77, 0.43, 0.95)], ok_cards());
    stale.evidence_stale = true;

    for candidate in [
        make(vec![w("10,000", 0.77, 0.25, 0.95), w("0", 0.77, 0.43, 0.95)], ok_cards()),
        make(vec![w("10", 0.76, 0.25, 0.95), w("000", 0.80, 0.25, 0.95), w("0", 0.77, 0.43, 0.95)], ok_cards()),
        make(vec![w("0", 0.77, 0.25, 0.95)], ok_cards()),
        make(vec![w("0", 0.77, 0.25, 0.95), w("0", 0.77, 0.43, 0.50)], ok_cards()),
        // Two 0 GP rows without card identity features must still sort.
        make(vec![w("0", 0.77, 0.25, 0.95), w("0", 0.77, 0.43, 0.95)], vec![]),
        // Filtered/wrong-order 0 GP rows (Row 1 DMF or Row 2 GK) must still sort.
        make(
            vec![w("0", 0.77, 0.25, 0.95), w("0", 0.77, 0.43, 0.95)],
            vec![w("58 DMF", 0.15, 0.24, 0.95), w("56 SS", 0.15, 0.41, 0.95)],
        ),
        make(
            vec![w("0", 0.77, 0.25, 0.95), w("0", 0.77, 0.43, 0.95)],
            vec![w("55 GK", 0.15, 0.24, 0.95), w("56 GK", 0.15, 0.41, 0.95)],
        ),
        stale,
    ] {
        assert!(!super::contract_list_already_free_sorted(&candidate));
        let mut s = StudScenario::buy();
        s.gk_left = 1;
        s.phase = Phase::BuySortOpen;
        assert_eq!(s.buy_sort_open(StudScreen::ContractPlayerList, &candidate), BotAction::PressX);
        assert!(!s.sort_skipped);
        assert!(s.force_sort);
        assert_eq!(s.phase, Phase::BuySortNavigate);
    }
}

#[test]
fn buy_falls_back_to_forced_sort_when_skipped_sort_picks_wrong_position() {
    use super::{Phase, StudScenario, StudScreen};
    use crate::{BotAction, Word};
    let mut s = StudScenario::buy();
    s.gk_left = 1;
    s.buying_gk = true;
    s.sort_skipped = true;
    s.phase = Phase::BuyDetail;

    let mut wrong_detail = obs(&[]);
    wrong_detail.probes.has_pixels = true;
    wrong_detail.words = vec![
        Word { text: "商品详情".into(), x: 0.14, y: 0.08, w: 0.08, h: 0.04, score: 0.95 },
        Word { text: "签下".into(), x: 0.85, y: 0.92, w: 0.05, h: 0.03, score: 0.95 },
        Word { text: "SS".into(), x: 0.32, y: 0.21, w: 0.03, h: 0.03, score: 0.95 },
    ];
    let back = s.buy_detail(StudScreen::ContractDetail, &wrong_detail);
    assert_eq!(back, BotAction::Back.with_wait(600));
    assert!(!s.sort_skipped);
    assert!(s.force_sort);
    assert_eq!(s.phase, Phase::BuySortOpen);

    let mut list = obs(&[]);
    list.probes.has_pixels = true;
    list.words = vec![
        Word { text: "普通球员".into(), x: 0.14, y: 0.08, w: 0.08, h: 0.04, score: 0.95 },
        Word { text: "排序".into(), x: 0.30, y: 0.93, w: 0.04, h: 0.03, score: 0.95 },
        Word { text: "筛选".into(), x: 0.56, y: 0.93, w: 0.04, h: 0.03, score: 0.95 },
        Word { text: "0".into(), x: 0.77, y: 0.25, w: 0.02, h: 0.03, score: 0.95 },
        Word { text: "0".into(), x: 0.77, y: 0.43, w: 0.02, h: 0.03, score: 0.95 },
        Word { text: "Gedeon Verlaine".into(), x: 0.26, y: 0.24, w: 0.14, h: 0.03, score: 0.95 },
        Word { text: "Raquel Lombardi".into(), x: 0.26, y: 0.41, w: 0.14, h: 0.03, score: 0.95 },
    ];
    assert!(super::contract_list_already_free_sorted(&list));
    assert_eq!(s.buy_sort_open(StudScreen::ContractPlayerList, &list), BotAction::PressX);
    assert_eq!(s.phase, Phase::BuySortNavigate);
}

#[test]
fn train_filter_jumps_directly_to_visible_target_row_without_queuing_confirm() {
    use super::{Phase, StudScenario, StudScreen};
    use crate::{BotAction, Word};
    let w = |text: &str, y: f32| Word {
        text: text.into(),
        x: 0.24,
        y: y - 0.015,
        w: 0.10,
        h: 0.03,
        score: 0.95,
    };
    let mut filter = obs(&[]);
    filter.probes.has_pixels = true;
    filter.words = vec![
        w("俱乐部球队", 0.214),
        w("类别", 0.281),
        w("国家/地区", 0.348),
        w("最佳位置", 0.415),
        w("卡牌类型", 0.482),
        w("加成类型", 0.548),
        w("实时更新评价", 0.615),
        w("球员技巧", 0.682),
        w("比赛风格", 0.748),
        w("培育", 0.815),
        Word { text: "完成".into(), x: 0.47, y: 0.90, w: 0.06, h: 0.03, score: 0.95 },
    ];

    // From 最佳位置 (0.415) -> 培育 (0.815): 6 rows down, no Confirm queued.
    filter.probes.stud_filter_focus_y = Some(0.415);
    assert_eq!(super::filter_focus_plan(&filter, "培育"), Some((BotAction::DpadDown, 6)));
    let mut s = StudScenario::train();
    s.phase = Phase::TrainFilterTraining;
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::DpadDown);
    for _ in 0..5 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    }
    assert_eq!(s.seq.next(), None);

    // From 俱乐部球队 (0.214) -> 最佳位置 (0.415): 3 rows down, no Confirm queued.
    filter.probes.stud_filter_focus_y = Some(0.214);
    assert_eq!(super::filter_focus_plan(&filter, "最佳位置"), Some((BotAction::DpadDown, 3)));
    s.phase = Phase::TrainFilterPosition;
    assert_eq!(s.train_filter_position(StudScreen::Filter, &filter), BotAction::DpadDown);
    for _ in 0..2 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    }
    assert_eq!(s.seq.next(), None);
}

#[test]
fn train_filter_confirms_only_when_focus_matches_target_and_steps_once_for_done() {
    use crate::{BotAction, Word};
    let w = |text: &str, y: f32| Word {
        text: text.into(),
        x: 0.24,
        y: y - 0.015,
        w: 0.10,
        h: 0.03,
        score: 0.95,
    };
    let mut filter = obs(&[]);
    filter.probes.has_pixels = true;
    filter.words = vec![
        w("最佳位置", 0.415),
        w("培育", 0.815),
        Word { text: "完成".into(), x: 0.47, y: 0.915, w: 0.06, h: 0.03, score: 0.95 },
    ];

    filter.probes.stud_filter_focus_y = Some(0.415);
    assert_eq!(super::filter_focus_plan(&filter, "最佳位置"), Some((BotAction::Confirm, 1)));
    assert_eq!(super::filter_focus_plan(&filter, "完成"), Some((BotAction::DpadDown, 1)));

    filter.probes.stud_filter_focus_y = Some(0.93);
    assert_eq!(super::filter_focus_plan(&filter, "培育"), Some((BotAction::DpadUp, 1)));
    assert_eq!(super::filter_focus_plan(&filter, "完成"), Some((BotAction::Confirm, 1)));
}

#[test]
fn train_filter_top_row_to_position_recovers_if_game_drops_key() {
    use super::{Phase, StudScenario, StudScreen};
    use crate::{BotAction, Word};
    let w = |text: &str, y: f32| Word {
        text: text.into(),
        x: 0.24,
        y: y - 0.015,
        w: 0.10,
        h: 0.03,
        score: 0.95,
    };
    let mut filter = obs(&[]);
    filter.probes.has_pixels = true;
    filter.words = vec![
        w("俱乐部球队", 0.214),
        w("类别", 0.281),
        w("国家/地区", 0.348),
        w("最佳位置", 0.415),
        w("卡牌类型", 0.482),
        w("加成类型", 0.548),
        w("实时更新评价", 0.615),
        w("球员技巧", 0.682),
        w("比赛风格", 0.748),
        w("培育", 0.815),
        Word { text: "完成".into(), x: 0.47, y: 0.90, w: 0.06, h: 0.03, score: 0.95 },
    ];

    // Starting at top row 俱乐部球队 (0.214) -> 最佳位置 (0.415): 3 downs, no Confirm queued.
    filter.probes.stud_filter_focus_y = Some(0.214);
    let mut s = StudScenario::train();
    s.phase = Phase::TrainFilterPosition;
    assert_eq!(s.train_filter_position(StudScreen::Filter, &filter), BotAction::DpadDown);
    assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    assert_eq!(s.seq.next(), None);

    // Dropped keypress simulation: landed 1 row short on 国家/地区 (0.348).
    filter.probes.stud_filter_focus_y = Some(0.348);
    assert_eq!(s.train_filter_position(StudScreen::Filter, &filter), BotAction::DpadDown);
    assert_eq!(s.seq.next(), None);

    // Next fresh frame landed on 最佳位置 (0.415): now Confirm.
    filter.probes.stud_filter_focus_y = Some(0.415);
    assert_eq!(s.train_filter_position(StudScreen::Filter, &filter), BotAction::Confirm);
    assert_eq!(s.seq.next(), None);

    // Overshoot recovery: start from 最佳位置 (0.415) -> 培育 (0.815), drain 6 downs.
    s.phase = Phase::TrainFilterTraining;
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::DpadDown);
    for _ in 0..5 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    }
    assert_eq!(s.seq.next(), None);

    // Simulated overshoot below 培育 (0.882 -> 1 row below 0.815): must step Up 1, not Confirm.
    filter.probes.stud_filter_focus_y = Some(0.882);
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::DpadUp);
    assert_eq!(s.seq.next(), None);

    // Corrected frame on 培育 (0.815): Confirm.
    filter.probes.stud_filter_focus_y = Some(0.815);
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::Confirm);
    assert_eq!(s.seq.next(), None);
}

#[test]
fn train_filter_and_free_list_work_with_windowed_titlebar_offset() {
    use crate::{BotAction, Word};
    let title_h = 31.0_f32;
    let client_h = 720.0_f32;
    let frame_h = client_h + title_h;
    let y_off = title_h / frame_h;
    let y_scale = client_h / frame_h;
    let fy = |client_y: f32| y_off + client_y * y_scale;
    let w = |text: &str, client_cy: f32| Word {
        text: text.into(),
        x: 0.24,
        y: fy(client_cy) - 0.015,
        w: 0.10,
        h: 0.03,
        score: 0.95,
    };

    let mut filter = obs(&[]);
    filter.probes.has_pixels = true;
    filter.probes.client_y_offset = y_off;
    filter.probes.client_y_scale = y_scale;
    filter.words = vec![
        w("俱乐部球队", 0.214),
        w("类别", 0.281),
        w("国家/地区", 0.348),
        w("最佳位置", 0.415),
        w("卡牌类型", 0.482),
        w("加成类型", 0.548),
        w("实时更新评价", 0.615),
        w("球员技巧", 0.682),
        w("比赛风格", 0.748),
        w("培育", 0.815),
        Word { text: "完成".into(), x: 0.47, y: fy(0.915) - 0.015, w: 0.06, h: 0.03, score: 0.95 },
    ];

    filter.probes.stud_filter_focus_y = Some(fy(0.214));
    assert_eq!(super::filter_focus_plan(&filter, "最佳位置"), Some((BotAction::DpadDown, 3)));
    filter.probes.stud_filter_focus_y = Some(fy(0.415));
    assert_eq!(super::filter_focus_plan(&filter, "培育"), Some((BotAction::DpadDown, 6)));
    assert_eq!(super::filter_focus_plan(&filter, "最佳位置"), Some((BotAction::Confirm, 1)));
    filter.probes.stud_filter_focus_y = Some(fy(0.93));
    assert_eq!(super::filter_focus_plan(&filter, "培育"), Some((BotAction::DpadUp, 1)));
    assert_eq!(super::filter_focus_plan(&filter, "完成"), Some((BotAction::Confirm, 1)));

    let mut list = obs(&[]);
    list.probes.has_pixels = true;
    list.probes.client_y_offset = y_off;
    list.probes.client_y_scale = y_scale;
    list.words = vec![
        Word { text: "普通球员".into(), x: 0.14, y: fy(0.08), w: 0.08, h: 0.04, score: 0.95 },
        Word { text: "排序".into(), x: 0.30, y: fy(0.93), w: 0.04, h: 0.03, score: 0.95 },
        Word { text: "筛选".into(), x: 0.56, y: fy(0.93), w: 0.04, h: 0.03, score: 0.95 },
        Word { text: "0".into(), x: 0.77, y: fy(0.25), w: 0.02, h: 0.03, score: 0.95 },
        Word { text: "0".into(), x: 0.77, y: fy(0.43), w: 0.02, h: 0.03, score: 0.95 },
        Word { text: "Gedeon Verlaine".into(), x: 0.26, y: fy(0.24), w: 0.14, h: 0.03, score: 0.95 },
        Word { text: "Raquel Lombardi".into(), x: 0.26, y: fy(0.41), w: 0.14, h: 0.03, score: 0.95 },
    ];
    assert!(super::contract_list_already_free_sorted(&list));

    list.words[4].text = "100".into();
    assert!(!super::contract_list_already_free_sorted(&list));
}

#[test]
fn train_filter_jumps_to_offscreen_or_missed_bottom_rows_using_canonical_anchors() {
    use super::{Phase, StudScenario, StudScreen};
    use crate::{BotAction, Word};
    let w = |text: &str, y: f32| Word {
        text: text.into(),
        x: 0.24,
        y: y - 0.015,
        w: 0.10,
        h: 0.03,
        score: 0.95,
    };

    // Case 1: Only rows 0..=8 visible (培育 and 球员评价 off-screen/missed).
    let mut filter = obs(&[]);
    filter.probes.has_pixels = true;
    filter.words = vec![
        w("俱乐部球队", 0.214),
        w("类别", 0.281),
        w("国家/地区", 0.348),
        w("最佳位置", 0.415),
        w("卡牌类型", 0.482),
        w("加成类型", 0.548),
        w("实时更新评价", 0.615),
        w("球员技巧", 0.682),
        w("比赛风格", 0.748),
        Word { text: "完成".into(), x: 0.47, y: 0.90, w: 0.06, h: 0.03, score: 0.95 },
    ];
    filter.probes.stud_filter_focus_y = Some(0.415);
    assert_eq!(super::filter_focus_plan(&filter, "培育"), Some((BotAction::DpadDown, 6)));
    assert_eq!(super::filter_focus_plan(&filter, "球员评价"), Some((BotAction::DpadDown, 7)));

    let mut s = StudScenario::train();
    s.phase = Phase::TrainFilterTraining;
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::DpadDown);
    for _ in 0..5 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    }
    assert_eq!(s.seq.next(), None);

    s.phase = Phase::TrainFilterRating;
    assert_eq!(s.train_filter_rating(StudScreen::Filter, &filter), BotAction::DpadDown);
    for _ in 0..6 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    }
    assert_eq!(s.seq.next(), None);

    // Case 2: Top row 俱乐部球队 (0) -> bottom rows (9, 10).
    filter.probes.stud_filter_focus_y = Some(0.214);
    assert_eq!(super::filter_focus_plan(&filter, "培育"), Some((BotAction::DpadDown, 9)));
    assert_eq!(super::filter_focus_plan(&filter, "球员评价"), Some((BotAction::DpadDown, 10)));

    // Case 3: Highlighted row OCR missed, inferred from >= 2 canonical neighbors.
    filter.words.retain(|word| word.text != "最佳位置");
    filter.probes.stud_filter_focus_y = Some(0.415);
    assert_eq!(super::filter_focus_plan(&filter, "培育"), Some((BotAction::DpadDown, 6)));
    assert_eq!(super::filter_focus_plan(&filter, "球员评价"), Some((BotAction::DpadDown, 7)));

    // Case 4: Safety — single neighbor only -> None; cur_idx == target_idx without target OCR -> None.
    let mut single = obs(&[]);
    single.probes.has_pixels = true;
    single.probes.stud_filter_focus_y = Some(0.415);
    single.words = vec![w("俱乐部球队", 0.214)];
    assert_eq!(super::filter_focus_plan(&single, "培育"), None);

    let mut target_missing = obs(&[]);
    target_missing.probes.has_pixels = true;
    target_missing.probes.stud_filter_focus_y = Some(0.815);
    target_missing.words = vec![w("球员技巧", 0.682), w("比赛风格", 0.748)];
    assert_eq!(super::filter_focus_plan(&target_missing, "培育"), None);
}

#[test]
fn stud_filter_focus_probe_survives_long_position_value_text_and_rejects_unselected_row() {
    use crate::Word;
    use v2_vision::Frame;

    let (w, h) = (1280usize, 720usize);
    let mut bgra = vec![0u8; w * h * 4];
    for px in bgra.as_chunks_mut::<4>().0 {
        px[0] = 45;
        px[1] = 40;
        px[2] = 40;
        px[3] = 255;
    }

    // Highlighted white row around y = 0.415 (0.3875..0.4425).
    let y0 = (0.3875 * h as f32) as usize;
    let y1 = (0.4425 * h as f32) as usize;
    for y in y0..y1 {
        for x in (0.20 * w as f32) as usize..(0.80 * w as f32) as usize {
            let i = (y * w + x) * 4;
            bgra[i] = 250;
            bgra[i + 1] = 250;
            bgra[i + 2] = 250;
        }
    }
    // Simulated dense dark text strokes ("CB/LB/RB/DMF/CMF/LMF/RMF/AMF/L.")
    // covering x = 0.46..0.76 including x = 0.58 and x = 0.62.
    let ty0 = (0.402 * h as f32) as usize;
    let ty1 = (0.428 * h as f32) as usize;
    for y in ty0..ty1 {
        for x in (0.46 * w as f32) as usize..(0.76 * w as f32) as usize {
            if (x - (0.46 * w as f32) as usize) % 6 < 3 {
                let i = (y * w + x) * 4;
                bgra[i] = 30;
                bgra[i + 1] = 30;
                bgra[i + 2] = 30;
            }
        }
    }
    // Explicitly black out x = 0.58 and x = 0.62 across the row height so the old
    // 4-point `.all()` probe would have failed completely.
    for y in y0..y1 {
        for xf in [0.58_f32, 0.62_f32] {
            let cx = (xf * w as f32) as usize;
            for dx in 0..4usize {
                let i = (y * w + (cx + dx)) * 4;
                bgra[i] = 30;
                bgra[i + 1] = 30;
                bgra[i + 2] = 30;
            }
        }
    }

    // Unselected dark row at y = 0.281 with light-gray value text across x = 0.46..0.76.
    let uy0 = (0.268 * h as f32) as usize;
    let uy1 = (0.294 * h as f32) as usize;
    for y in uy0..uy1 {
        for x in (0.46 * w as f32) as usize..(0.76 * w as f32) as usize {
            if (x - (0.46 * w as f32) as usize) % 5 < 3 {
                let i = (y * w + x) * 4;
                bgra[i] = 200;
                bgra[i + 1] = 200;
                bgra[i + 2] = 200;
            }
        }
    }

    let frame = Frame { bgra, w: w as u32, h: h as u32, stride: (w * 4) as u32, dbg: String::new() };
    let words = vec![Word {
        text: "筛选".into(),
        x: 0.22,
        y: 0.08,
        w: 0.08,
        h: 0.05,
        score: 0.99,
    }];
    let probes = crate::probes::compute_screen_probes(&frame, &words);
    let fy = probes.stud_filter_focus_y.expect("should detect white row despite long value text");
    assert!((fy - 0.415).abs() < 0.015, "unexpected focus y: {fy}");
}

#[test]
fn train_filter_waits_for_post_back_fade_in_before_blind_fallback_and_classifies_position_over_scrolled_bg() {
    use super::{Phase, StudScenario, StudScreen};
    use crate::{BotAction, Word};
    let w = |text: &str, y: f32| Word {
        text: text.into(),
        x: 0.24,
        y: y - 0.015,
        w: 0.10,
        h: 0.03,
        score: 0.95,
    };

    let mut filter = obs(&[]);
    filter.probes.has_pixels = true;
    filter.words = vec![
        w("俱乐部球队", 0.214),
        w("类别", 0.281),
        w("国家/地区", 0.348),
        w("最佳位置", 0.415),
        w("卡牌类型", 0.482),
        w("加成类型", 0.548),
        w("实时更新评价", 0.615),
        w("球员技巧", 0.682),
        w("比赛风格", 0.748),
        w("培育", 0.815),
        Word { text: "完成".into(), x: 0.47, y: 0.90, w: 0.06, h: 0.03, score: 0.95 },
    ];
    filter.probes.stud_filter_focus_y = None;

    // 2 fade-in frames return Wait(180); frame 3 arrives with focus on 最佳位置 -> jumps Down x6 (never Up x9).
    let mut s = StudScenario::train();
    s.phase = Phase::TrainFilterTraining;
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::Wait(180));
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::Wait(180));
    filter.probes.stud_filter_focus_y = Some(0.415);
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::DpadDown);
    for _ in 0..5 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    }
    assert_eq!(s.seq.next(), None);
    assert_eq!(s.filter_plan_misses, 0);

    // 4 consecutive missing frames wait; frame 5 falls back safely to Up x9 -> Down x9 -> Confirm.
    filter.probes.stud_filter_focus_y = None;
    for _ in 0..4 {
        assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::Wait(180));
    }
    assert_eq!(s.train_filter_training(StudScreen::Filter, &filter), BotAction::DpadUp);
    for _ in 0..8 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadUp));
    }
    for _ in 0..9 {
        assert_eq!(s.seq.next(), Some(BotAction::DpadDown));
    }
    assert_eq!(s.seq.next(), Some(BotAction::Confirm));
    assert_eq!(s.seq.next(), None);

    // PositionFilter opened over scrolled-down Filter background containing 球员评价 (no 完成).
    let mut pos_over_bg = obs(&[]);
    pos_over_bg.words = vec![
        Word { text: "最佳位置".into(), x: 0.36, y: 0.12, w: 0.10, h: 0.04, score: 0.98 },
        Word { text: "搜索将基于任一选定的筛选条件".into(), x: 0.36, y: 0.20, w: 0.22, h: 0.03, score: 0.95 },
        Word { text: "球员评价".into(), x: 0.21, y: 0.80, w: 0.08, h: 0.03, score: 0.90 },
    ];
    assert_eq!(super::classify_stud(&pos_over_bg), StudScreen::PositionFilter);

    // RatingFilter opened over dimmed Filter background containing 最佳位置 (no 完成).
    let mut rating_over_bg = obs(&[]);
    rating_over_bg.words = vec![
        Word { text: "球员评价".into(), x: 0.36, y: 0.12, w: 0.10, h: 0.04, score: 0.98 },
        Word { text: "搜索将基于任一选定的筛选条件".into(), x: 0.36, y: 0.20, w: 0.22, h: 0.03, score: 0.95 },
        Word { text: "最佳位置".into(), x: 0.21, y: 0.36, w: 0.08, h: 0.03, score: 0.90 },
    ];
    assert_eq!(super::classify_stud(&rating_over_bg), StudScreen::RatingFilter);
}

#[test]
#[ignore = "requires local OCR models and optional EFB_STUD_FREE_LIST / EFB_STUD_FILTER_* images"]
fn actual_free_list_and_filter_multi_resolution_both_tiers() {
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

    fn resize_bgra(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
        if sw == dw && sh == dh {
            return src.to_vec();
        }
        let mut dst = vec![0u8; (dw * dh * 4) as usize];
        let x_ratio = (sw.saturating_sub(1)) as f32 / (dw.saturating_sub(1).max(1)) as f32;
        let y_ratio = (sh.saturating_sub(1)) as f32 / (dh.saturating_sub(1).max(1)) as f32;
        for y in 0..dh {
            let sy = y as f32 * y_ratio;
            let y0 = sy.floor() as u32;
            let y1 = (y0 + 1).min(sh - 1);
            let fy = sy - y0 as f32;
            for x in 0..dw {
                let sx = x as f32 * x_ratio;
                let x0 = sx.floor() as u32;
                let x1 = (x0 + 1).min(sw - 1);
                let fx = sx - x0 as f32;
                let i00 = ((y0 * sw + x0) * 4) as usize;
                let i10 = ((y0 * sw + x1) * 4) as usize;
                let i01 = ((y1 * sw + x0) * 4) as usize;
                let i11 = ((y1 * sw + x1) * 4) as usize;
                let di = ((y * dw + x) * 4) as usize;
                for c in 0..4 {
                    let top = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                    let bot = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                    dst[di + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        dst
    }

    fn pad_titlebar_bgra(src: &[u8], w: u32, h: u32, title_h: u32) -> Vec<u8> {
        let mut dst = vec![0u8; (w * (h + title_h) * 4) as usize];
        for px in dst[..(w * title_h * 4) as usize].as_chunks_mut::<4>().0 {
            px[0] = 240;
            px[1] = 240;
            px[2] = 240;
            px[3] = 255;
        }
        let dst_start = (w * title_h * 4) as usize;
        dst[dst_start..].copy_from_slice(src);
        dst
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let model = root.join("src/EfootballBot/models");
    let free_list = std::env::var("EFB_STUD_FREE_LIST").ok().filter(|s| !s.is_empty());
    let filter_imgs = [
        ("POS", std::env::var("EFB_STUD_FILTER_POS").ok().filter(|s| !s.is_empty())),
        ("TRAIN", std::env::var("EFB_STUD_FILTER_TRAIN").ok().filter(|s| !s.is_empty())),
        ("RATING", std::env::var("EFB_STUD_FILTER_RATING").ok().filter(|s| !s.is_empty())),
    ];

    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        for det_limit in [0u32, 640u32] {
            let mut vision = Vision::from_models_dir(
                &model,
                Ep::Cpu,
                VisionOptions {
                    tier,
                    det_limit,
                    ..Default::default()
                },
            )
            .unwrap();

            if let Some(ref path) = free_list {
                let (raw, sw, sh) = load_image_bgra(std::path::Path::new(path)).unwrap();
                for (dw, dh) in [(1280, 720), (1600, 900), (1920, 1080), (2560, 1440)] {
                    let bgra = resize_bgra(&raw, sw, sh, dw, dh);
                    let frame = Frame { bgra, w: dw, h: dh, stride: dw * 4, dbg: String::new() };
                    let cfg = v2_core::AppConfig {
                        ocr_tier: tier,
                        ..Default::default()
                    };
                    let mut e = crate::engine::BotEngine::new(cfg);
                    e.register(Box::new(StudScenario::buy()));
                    let observed = e.observe(&frame, &mut vision).unwrap();
                    let screen = super::classify_stud(&observed);
                    let skip = super::contract_list_already_free_sorted(&observed);
                    println!(
                        "FREE_LIST tier={tier:?} det={det_limit} res={dw}x{dh} screen={screen:?} skip={skip}"
                    );
                    if !skip {
                        let band: Vec<_> = observed
                            .words
                            .iter()
                            .filter(|w| {
                                let y = observed.probes.client_y(crate::scenarios::cy(w));
                                (0.18..=0.55).contains(&y)
                            })
                            .map(|w| {
                                format!(
                                    "{:?}@({:.3},{:.3},{:.2})",
                                    w.text,
                                    crate::scenarios::cx(w),
                                    observed.probes.client_y(crate::scenarios::cy(w)),
                                    w.score
                                )
                            })
                            .collect();
                        println!("  WORDS_Y18_55={}", band.join(" | "));
                    }
                }
            }

            if det_limit == 0 {
                for (dw, dh) in [(1280, 720), (1920, 1080), (2560, 1440)] {
                    for (tag, img_opt) in &filter_imgs {
                        let Some(path) = img_opt else { continue; };
                        let (raw, sw, sh) = load_image_bgra(std::path::Path::new(path)).unwrap();
                        let bgra = resize_bgra(&raw, sw, sh, dw, dh);
                        let frame = Frame { bgra, w: dw, h: dh, stride: dw * 4, dbg: String::new() };
                        let cfg = v2_core::AppConfig {
                            ocr_tier: tier,
                            ..Default::default()
                        };
                        let mut e = crate::engine::BotEngine::new(cfg);
                        e.register(Box::new(StudScenario::train()));
                        let observed = e.observe(&frame, &mut vision).unwrap();
                        let screen = super::classify_stud(&observed);
                        let focus = observed.probes.stud_filter_focus_y;
                        let p_pos = super::filter_focus_plan(&observed, "最佳位置");
                        let p_train = super::filter_focus_plan(&observed, "培育");
                        let p_rating = super::filter_focus_plan(&observed, "球员评价");
                        let p_done = super::filter_focus_plan(&observed, "完成");
                        println!(
                            "FILTER_{tag} tier={tier:?} res={dw}x{dh} screen={screen:?} focus={focus:?} pos={p_pos:?} train={p_train:?} rating={p_rating:?} done={p_done:?}"
                        );
                        if *tag == "POS" {
                            assert_eq!(
                                p_rating,
                                Some((crate::BotAction::DpadDown, 7)),
                                "FILTER_POS {tier:?} {dw}x{dh} should jump 7 rows to 球员评价, got {p_rating:?}"
                            );
                        }
                    }
                }

                // Windowed titlebar simulation: 31px white titlebar above 1280x720 client area (1280x751).
                if let Some(ref path) = free_list {
                    let (raw, sw, sh) = load_image_bgra(std::path::Path::new(path)).unwrap();
                    let client = resize_bgra(&raw, sw, sh, 1280, 720);
                    let bgra = pad_titlebar_bgra(&client, 1280, 720, 31);
                    let frame = Frame { bgra, w: 1280, h: 751, stride: 1280 * 4, dbg: String::new() };
                    let cfg = v2_core::AppConfig {
                        ocr_tier: tier,
                        ..Default::default()
                    };
                    let mut e = crate::engine::BotEngine::new(cfg);
                    e.register(Box::new(StudScenario::buy()));
                    let observed = e.observe(&frame, &mut vision).unwrap();
                    let screen = super::classify_stud(&observed);
                    let skip = super::contract_list_already_free_sorted(&observed);
                    println!(
                        "FREE_LIST tier={tier:?} det=0 res=1280x751_titlebar screen={screen:?} skip={skip} off={:.4} scale={:.4} dialog={} loading={}",
                        observed.probes.client_y_offset,
                        observed.probes.client_y_scale,
                        observed.probes.dialog_panel_on_black,
                        observed.probes.corner_loading_verified,
                    );
                    if !skip {
                        let band: Vec<_> = observed
                            .words
                            .iter()
                            .filter(|w| {
                                let y = observed.probes.client_y(crate::scenarios::cy(w));
                                (0.18..=0.55).contains(&y)
                            })
                            .map(|w| {
                                format!(
                                    "{:?}@({:.3},{:.3},{:.2})",
                                    w.text,
                                    crate::scenarios::cx(w),
                                    observed.probes.client_y(crate::scenarios::cy(w)),
                                    w.score
                                )
                            })
                            .collect();
                        println!("  WORDS_Y18_55={}", band.join(" | "));
                    }
                    assert_eq!(
                        screen,
                        super::StudScreen::ContractPlayerList,
                        "FREE_LIST 1280x751_titlebar misclassified for {tier:?}: screen={screen:?}"
                    );
                }

                for (tag, img_opt) in &filter_imgs {
                    let Some(path) = img_opt else { continue; };
                    let (raw, sw, sh) = load_image_bgra(std::path::Path::new(path)).unwrap();
                    let client = resize_bgra(&raw, sw, sh, 1280, 720);
                    let bgra = pad_titlebar_bgra(&client, 1280, 720, 31);
                    let frame = Frame { bgra, w: 1280, h: 751, stride: 1280 * 4, dbg: String::new() };
                    let cfg = v2_core::AppConfig {
                        ocr_tier: tier,
                        ..Default::default()
                    };
                    let mut e = crate::engine::BotEngine::new(cfg);
                    e.register(Box::new(StudScenario::train()));
                    let observed = e.observe(&frame, &mut vision).unwrap();
                    let screen = super::classify_stud(&observed);
                    let focus = observed.probes.stud_filter_focus_y;
                    let p_pos = super::filter_focus_plan(&observed, "最佳位置");
                    let p_train = super::filter_focus_plan(&observed, "培育");
                    let p_rating = super::filter_focus_plan(&observed, "球员评价");
                    let p_done = super::filter_focus_plan(&observed, "完成");
                    println!(
                        "FILTER_{tag} tier={tier:?} res=1280x751_titlebar screen={screen:?} focus={focus:?} pos={p_pos:?} train={p_train:?} rating={p_rating:?} done={p_done:?}"
                    );
                    assert!(
                        screen == super::StudScreen::Filter && focus.is_some(),
                        "FILTER_{tag} 1280x751_titlebar failed for {tier:?}: screen={screen:?} focus={focus:?}"
                    );
                    if *tag == "POS" {
                        assert_eq!(
                            p_rating,
                            Some((crate::BotAction::DpadDown, 7)),
                            "FILTER_POS {tier:?} 1280x751_titlebar should jump 7 rows to 球员评价, got {p_rating:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn insufficient_skill_cards_clears_reconciled_guard_without_touching_pending() {
    use super::{journal, TrainingEnd};
    use std::sync::Arc;
    let dir = std::env::temp_dir().join(format!(
        "efb-stud-insufficient-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut cfg = v2_core::AppConfig { dry_run: false, ..Default::default() };
    cfg.stud_training.skill_card_all = true;
    cfg.stud_training.skill_card_count = 0;

    let make = || {
        let mut s = StudScenario::train();
        s.configure_stud_guard(dir.clone(), Arc::new(|| Some(1)));
        s.ensure_cfg(&cfg);
        s.initialize_guard(&cfg).unwrap();
        s
    };

    // Case 1: Reconciled ledger (pending: None) is cleared on InsufficientSkillCards.
    let mut s = make();
    s.persist_guard(None).unwrap();
    assert!(journal::guard_summary(&dir, 1).unwrap().is_some());
    s.finish_training(TrainingEnd::InsufficientSkillCards);
    assert!(s.should_stop());
    assert!(!s.goal_completed());
    assert!(s.stop_reason().unwrap().contains("技能卡数量不足"));
    assert!(journal::guard_summary(&dir, 1).unwrap().is_none());

    // Case 2: Pending debit on disk must never be discarded; abort safely instead.
    let mut cfg_pending = cfg;
    cfg_pending.stud_training.skill_card_all = false;
    cfg_pending.stud_training.skill_card_count = 1;
    let mut s2 = StudScenario::train();
    s2.configure_stud_guard(dir.clone(), Arc::new(|| Some(1)));
    s2.ensure_cfg(&cfg_pending);
    s2.initialize_guard(&cfg_pending).unwrap();
    s2.persist_guard(Some(journal::Pending::Train)).unwrap();
    assert_eq!(journal::guard_summary(&dir, 1).unwrap().unwrap().pending, Some("train"));
    s2.finish_training(TrainingEnd::InsufficientSkillCards);
    assert!(s2.should_stop());
    assert!(!s2.goal_completed());
    assert_eq!(journal::guard_summary(&dir, 1).unwrap().unwrap().pending, Some("train"));

    let _ = std::fs::remove_dir_all(&dir);
}
