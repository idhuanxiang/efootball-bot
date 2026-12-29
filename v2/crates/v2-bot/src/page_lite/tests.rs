use super::*;
use crate::Word;
fn obs(xs: &[(&str, f32)]) -> Observation {
    Observation {
        words: xs
            .iter()
            .map(|&(text, y)| Word {
                text: text.into(),
                x: 0.1,
                y,
                w: 0.10,
                h: 0.02,
                score: 0.9,
            })
            .collect(),
        ..Default::default()
    }
}
#[test]
fn runtime_recovers_a_split_hub_heading_but_preserves_protected_states() {
    use crate::scenarios::{classify_menu, MenuScreen};
    let mut frame = obs(&[
        ("比", 0.1),
        ("赛", 0.1),
        ("我的联赛", 0.4),
        ("活动", 0.50),
        ("好友比赛", 0.60),
    ]);
    frame.words[0].w = 0.035;
    frame.words[1].x = 0.14;
    frame.probes.has_pixels = true;
    frame.words[2].x = 0.18;
    frame.words[3].x = 0.47;
    assert_eq!(
        refine_my_league_navigation(&frame, MenuScreen::Unknown),
        MenuScreen::Unknown
    );
    frame.focused_hub_slot = Some(0);
    assert_eq!(classify_menu(&frame), MenuScreen::Unknown);
    assert_eq!(
        refine_my_league_navigation(&frame, MenuScreen::Unknown),
        MenuScreen::MatchHub
    );
    for protected in [
        MenuScreen::HasConfirm,
        MenuScreen::PaymentConfirm,
        MenuScreen::PurchaseDialog,
        MenuScreen::FullTime,
        MenuScreen::PointsPage,
        MenuScreen::DifficultyPage,
        MenuScreen::InMatch,
    ] {
        assert_eq!(refine_my_league_navigation(&frame, protected), protected);
    }
    let mut collapsed = frame.clone();
    collapsed.words[3].x = 0.19;
    assert_eq!(
        refine_my_league_navigation(&collapsed, MenuScreen::Unknown),
        MenuScreen::Unknown
    );
    frame.hub_focus_needs_retry = true;
    assert_eq!(
        refine_my_league_navigation(&frame, MenuScreen::Unknown),
        MenuScreen::Unknown
    );
    frame.hub_focus_needs_retry = false;
    frame.evidence_stale = true;
    assert_eq!(
        refine_my_league_navigation(&frame, MenuScreen::Unknown),
        MenuScreen::Unknown
    );
    frame.evidence_stale = false;
    frame.probes.dialog_panel_on_black = true;
    assert_eq!(
        refine_my_league_navigation(&frame, MenuScreen::Unknown),
        MenuScreen::Unknown
    );
}

#[test]
fn runtime_never_promotes_points_or_results_to_actions() {
    use crate::scenarios::MenuScreen;
    for mut frame in [
        obs(&[
            ("我的联赛积分", 0.14),
            ("租借球员", 0.40),
            ("我的联赛物品", 0.45),
        ]),
        obs(&[("全场结束", 0.11), ("下一步", 0.80)]),
    ] {
        frame.probes.has_pixels = true;
        assert_ne!(classify(&frame).page, Page::Unknown);
        assert_eq!(
            refine_my_league_navigation(&frame, MenuScreen::Unknown),
            MenuScreen::Unknown
        );
    }
}

#[test]
fn clear_winner_beats_a_high_near_tie() {
    assert_eq!(choose([91, 90, 25, 10]).page, Page::Unknown);
    assert_eq!(choose([88, 55, 25, 10]).page, Page::Hub);
}
#[test]
fn collision_and_true_points_are_distinct() {
    let home = obs(&[
        ("前往比赛", 0.22),
        ("赛程表", 0.40),
        ("兑换积分", 0.55),
        ("使用租借球员赢得1场比赛", 0.45),
        ("我的联赛积分", 0.6),
    ]);
    assert_eq!(classify(&home).page, Page::Home);
    let pts = obs(&[
        ("我的联赛积分", 0.14),
        ("租借球员", 0.4),
        ("我的联赛物品", 0.45),
    ]);
    assert_eq!(classify(&pts).page, Page::Points);
}
#[test]
fn generic_other_mode_and_player_attributes_are_not_match_pages() {
    let other_mode = obs(&[("前往比赛", 0.22), ("排名", 0.2), ("比赛记录", 0.34)]);
    let player_details = obs(&[("射门", 0.41), ("传球", 0.50), ("下一步", 0.80)]);
    assert_eq!(classify(&other_mode).page, Page::Unknown);
    assert_eq!(classify(&player_details).page, Page::Unknown);
}

#[test]
fn transition_frame_does_not_reuse_prior_page_or_force_a_guess() {
    let hub = obs(&[
        ("比赛", 0.1),
        ("我的联赛", 0.4),
        ("活动", 0.45),
        ("好友比赛", 0.46),
    ]);
    let mut transition = obs(&[("兑换积分", 0.30), ("租借", 0.52)]);
    transition.evidence_stale = true;
    let home = obs(&[
        ("前往比赛", 0.22),
        ("赛程表", 0.41),
        ("比赛记录", 0.30),
        ("兑换积分", 0.55),
    ]);
    assert_eq!(
        [
            classify(&hub).page,
            classify(&transition).page,
            classify(&home).page
        ],
        [Page::Hub, Page::Unknown, Page::Home]
    );
}
#[test]
fn score_not_required_and_popup_never_inherits_background() {
    assert_eq!(
        classify(&obs(&[("全场结束", 0.15), ("下一步", 0.80)])).page,
        Page::Result
    );
    assert_eq!(
        classify(&obs(&[
            ("前往比赛", 0.25),
            ("赛程表", 0.41),
            ("物品已过期", 0.56),
            ("OK", 0.70)
        ]))
        .page,
        Page::Unknown
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OfflinePage {
    Hub,
    Home,
    Points,
    Result,
    ItemList,
    Difficulty,
    Unknown,
}

impl OfflinePage {
    fn idx(self) -> usize {
        match self {
            Self::Hub => 0,
            Self::Home => 1,
            Self::Points => 2,
            Self::Result => 3,
            Self::ItemList => 4,
            Self::Difficulty => 5,
            Self::Unknown => 6,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RejectReason {
    None,
    StaleEvidence,
    BlackFrame,
    NoWords,
    PopupWord,
    DialogPanel,
    UnlabelledPopup,
    LowScore,
    LowMargin,
    EvidenceConflict,
}

#[derive(Clone, Copy, Debug)]
struct DiagnosticVote {
    top: OfflinePage,
    top_score: u8,
    runner_up: OfflinePage,
    runner_up_score: u8,
    margin: u8,
    reject_reason: RejectReason,
    final_menu: crate::scenarios::MenuScreen,
}

// Keep diagnostic-only normalization and row counting out of live navigation.
struct OfflineRows {
    item_list_top: bool,
    item_list_footer: bool,
    item_list_rows: u8,
    difficulty_top: bool,
    difficulty_rows: u8,
}

fn offline_rows(o: &Observation) -> OfflineRows {
    let mut item_list_top = false;
    let mut item_list_footer_back = false;
    let mut item_list_footer_detail = false;
    let mut item_row_ys: [f32; 6] = [0.0; 6];
    let mut item_list_rows: u8 = 0;
    let mut difficulty_top = false;
    let mut difficulty_rows: u8 = 0;

    for w in &o.words {
        let cx = w.x + w.w * 0.5;
        let cy = w.y + w.h * 0.5;
        if (0.05..0.24).contains(&cy)
            && (0.12..0.42).contains(&cx)
            && w.text.contains("我的联赛物品")
        {
            item_list_top = true;
        }
        if (0.85..0.98).contains(&cy) {
            if (0.05..0.22).contains(&cx) && w.text.contains("返回") {
                item_list_footer_back = true;
            }
            if (0.53..0.77).contains(&cx) && w.text.contains("商品详情") {
                item_list_footer_detail = true;
            }
        }
        if (0.19..0.48).contains(&cx) && (0.17..0.84).contains(&cy) {
            let norm = crate::ocr_norm::normalize_text(&w.text);
            if ["有效场数", "状态", "经验值", "教练强化", "教练加成"]
                .iter()
                .any(|p| norm.starts_with(p))
                && !item_row_ys[..item_list_rows as usize]
                    .iter()
                    .any(|&py| (cy - py).abs() <= 0.08)
                && (item_list_rows as usize) < item_row_ys.len()
            {
                item_row_ys[item_list_rows as usize] = cy;
                item_list_rows += 1;
            }
        }
        if cy < 0.18 && w.text.contains("选择赛事等级") {
            difficulty_top = true;
        }
        if (0.20..0.82).contains(&cy)
            && ["新手", "业余", "普通", "职业", "专家", "超级巨星", "传奇"]
                .iter()
                .any(|d| w.text.contains(d))
        {
            difficulty_rows = difficulty_rows.saturating_add(1);
        }
    }
    OfflineRows {
        item_list_top,
        item_list_footer: item_list_footer_back && item_list_footer_detail,
        item_list_rows,
        difficulty_top,
        difficulty_rows,
    }
}

fn classify_offline(o: &Observation) -> DiagnosticVote {
    let final_menu = crate::scenarios::classify_menu(o);
    let ev = extract_evidence(o);
    let rows = offline_rows(o);
    if o.evidence_stale {
        return DiagnosticVote {
            top: OfflinePage::Unknown,
            top_score: 0,
            runner_up: OfflinePage::Unknown,
            runner_up_score: 0,
            margin: 0,
            reject_reason: RejectReason::StaleEvidence,
            final_menu,
        };
    }
    if o.mostly_black {
        return DiagnosticVote {
            top: OfflinePage::Unknown,
            top_score: 0,
            runner_up: OfflinePage::Unknown,
            runner_up_score: 0,
            margin: 0,
            reject_reason: RejectReason::BlackFrame,
            final_menu,
        };
    }
    if o.words.is_empty() {
        return DiagnosticVote {
            top: OfflinePage::Unknown,
            top_score: 0,
            runner_up: OfflinePage::Unknown,
            runner_up_score: 0,
            margin: 0,
            reject_reason: RejectReason::NoWords,
            final_menu,
        };
    }
    if ev.veto_popup_word
        || ev.any(&["使用物品", "消耗我的联赛积分", "覆盖目前的物品", "要覆盖"])
    {
        return DiagnosticVote {
            top: OfflinePage::Unknown,
            top_score: 0,
            runner_up: OfflinePage::Unknown,
            runner_up_score: 0,
            margin: 0,
            reject_reason: RejectReason::PopupWord,
            final_menu,
        };
    }
    if o.probes.dialog_panel_on_black && ev.dialog_popup_word {
        return DiagnosticVote {
            top: OfflinePage::Unknown,
            top_score: 0,
            runner_up: OfflinePage::Unknown,
            runner_up_score: 0,
            margin: 0,
            reject_reason: RejectReason::DialogPanel,
            final_menu,
        };
    }
    if o.probes.unlabelled_popup_button || ev.popup_button_mid {
        return DiagnosticVote {
            top: OfflinePage::Unknown,
            top_score: 0,
            runner_up: OfflinePage::Unknown,
            runner_up_score: 0,
            margin: 0,
            reject_reason: RejectReason::UnlabelledPopup,
            final_menu,
        };
    }

    // Core 4 scores stay identical to runtime `classify()`.
    let core = score_core_four(o, &ev);

    // Offline-only candidates (never merged into core 4 runtime ranking).
    let mut item_list: u8 = 0;
    if !o.probes.pitch_like && !ev.any(&["前往比赛", "下个赛季"]) && rows.item_list_top {
        item_list = 48
            + if rows.item_list_footer { 18 } else { 0 }
            + if rows.item_list_rows >= 2 { 18 } else if rows.item_list_rows == 1 { 8 } else { 0 }
            + if o.probes.league_item_focus.is_some() { 14 } else { 0 };
    }
    let mut difficulty: u8 = 0;
    if !o.probes.pitch_like && rows.difficulty_top {
        difficulty = 54
            + if rows.difficulty_rows >= 2 { 24 } else if rows.difficulty_rows == 1 { 12 } else { 0 }
            + if o.probes.league_difficulty.rows != 0 || o.probes.league_difficulty.focus.is_some() {
                18
            } else {
                0
            };
    }

    let candidates = [
        (OfflinePage::Hub, core[0]),
        (OfflinePage::Home, core[1]),
        (OfflinePage::Points, core[2]),
        (OfflinePage::Result, core[3]),
        (OfflinePage::ItemList, item_list.min(100)),
        (OfflinePage::Difficulty, difficulty.min(100)),
    ];
    let mut sorted = candidates;
    sorted.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let (top_page, top_score) = sorted[0];
    let (runner_up, runner_up_score) = sorted[1];
    let margin = top_score.saturating_sub(runner_up_score);

    // Evidence conflict check: e.g. both core Home/Points and ItemList/Difficulty high.
    let (page, reject_reason) = if top_score < MIN_SCORE {
        (OfflinePage::Unknown, RejectReason::LowScore)
    } else if margin < MIN_MARGIN {
        let reason = if top_score >= MIN_SCORE && runner_up_score >= MIN_SCORE {
            RejectReason::EvidenceConflict
        } else {
            RejectReason::LowMargin
        };
        (OfflinePage::Unknown, reason)
    } else {
        (top_page, RejectReason::None)
    };

    DiagnosticVote {
        top: page,
        top_score,
        runner_up,
        runner_up_score,
        margin,
        reject_reason,
        final_menu,
    }
}

#[test]
fn offline_diagnostics_cover_item_list_difficulty_and_rejections() {
    let mut item = obs(&[
        ("我的联赛物品", 0.09),
        ("返回", 0.91),
        ("商品详情", 0.91),
        ("状态:普通+", 0.24),
        ("经验值:4x", 0.72),
    ]);
    item.words[0].x = 0.16;
    item.words[1].x = 0.09;
    item.words[2].x = 0.62;
    item.words[3].x = 0.25;
    item.words[4].x = 0.25;
    item.probes.has_pixels = true;
    item.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
    let vote = classify_offline(&item);
    assert_eq!(vote.top, OfflinePage::ItemList);
    assert_eq!(vote.runner_up_score, 0);
    assert_ne!(vote.runner_up, OfflinePage::ItemList);
    assert_eq!(vote.final_menu, crate::scenarios::MenuScreen::ItemList);
    assert_eq!(vote.reject_reason, RejectReason::None);
    // Core 4-class runtime classifier must NOT pick up offline ItemList candidate.
    assert_eq!(classify(&item).page, Page::Unknown);

    // Insufficient points must reject.
    let mut no_pts = item.clone();
    let mut words = no_pts.words.clone();
    words.push(Word {
        text: "积分不足".into(),
        x: 0.45,
        y: 0.45,
        w: 0.12,
        h: 0.03,
        score: 0.95,
    });
    no_pts.replace_words(words);
    assert_eq!(classify_offline(&no_pts).reject_reason, RejectReason::PopupWord);

    // Difficulty candidate.
    let mut diff = obs(&[
        ("选择赛事等级", 0.09),
        ("新手", 0.28),
        ("业余", 0.36),
        ("传奇", 0.64),
    ]);
    diff.probes.has_pixels = true;
    diff.probes.league_difficulty.rows = 0b1000011;
    let dv = classify_offline(&diff);
    assert_eq!(dv.top, OfflinePage::Difficulty);
    assert_eq!(dv.reject_reason, RejectReason::None);
}

#[test]
fn offline_page_lite_metrics_tiny_and_small() {
    use std::path::Path;
    use std::time::Instant;
    use v2_core::{config::OcrModelTier, AppConfig};
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

    let ort = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/onnxruntime.dll");
    if std::env::var_os("ORT_DYLIB_PATH").is_none() && ort.is_file() {
        std::env::set_var("ORT_DYLIB_PATH", ort);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let fixtures = root.join("tests/EfootballBot.Tests/TestData");
    let models = root.join("src/EfootballBot/models");

    // Same real TestData manifest sequences (Tuning + Acceptance).
    let samples: &[(&str, &str, usize, OfflinePage)] = &[
        ("matchhub_user_1.png", "tune_hub", 0, OfflinePage::Hub),
        ("matchhub_focus_friends.png", "tune_hub", 1, OfflinePage::Hub),
        ("user_focus_go.png", "tune_league_home", 0, OfflinePage::Home),
        ("user_focus_points.png", "tune_league_home", 1, OfflinePage::Home),
        ("user_focus_schedule.png", "tune_league_home", 2, OfflinePage::Home),
        ("purchase_flow_5.png", "tune_points", 0, OfflinePage::Points),
        ("purchase_flow_6.png", "tune_item_list", 0, OfflinePage::ItemList),
        ("item_scan_miss_20261123.jpg", "tune_item_list", 1, OfflinePage::ItemList),
        ("difficulty_2.png", "tune_difficulty", 0, OfflinePage::Difficulty),
        ("difficulty_3.png", "tune_difficulty", 1, OfflinePage::Difficulty),
        ("fulltime_user_1.png", "tune_result", 0, OfflinePage::Result),
        ("keymatch_dialog.png", "tune_protected_popup", 0, OfflinePage::Unknown),
        ("intlboot/payment_confirm.png", "tune_protected_popup", 1, OfflinePage::Unknown),
        ("matchhub_user_2.png", "acc_hub", 0, OfflinePage::Hub),
        ("matchhub_after_category_exit.png", "acc_hub", 1, OfflinePage::Hub),
        ("user_focus_season.png", "acc_league_home", 0, OfflinePage::Home),
        ("next_season.png", "acc_league_home", 1, OfflinePage::Home),
        ("purchase_flow_3.png", "acc_league_home", 2, OfflinePage::Home),
        ("item_scan_4x_visible_focus_other.jpg", "acc_item_list", 0, OfflinePage::ItemList),
        ("purchase_flow_8.png", "acc_protected_popup", 0, OfflinePage::Unknown),
        ("difficulty_4.png", "acc_difficulty", 0, OfflinePage::Difficulty),
        ("difficulty_live_20261020.png", "acc_difficulty", 1, OfflinePage::Difficulty),
        ("difficulty_new_ui.png", "acc_difficulty", 2, OfflinePage::Difficulty),
        ("keymatch_cancel_focused.png", "acc_protected_popup", 1, OfflinePage::Unknown),
        ("weekly/weekly_match_history.png", "acc_protected_other", 0, OfflinePage::Unknown),
        ("match_start_page.png", "acc_protected_other", 1, OfflinePage::Unknown),
        ("inmatch_user_1.png", "acc_protected_other", 2, OfflinePage::Unknown),
        ("myleague_items_user_1.png", "acc_protected_other", 3, OfflinePage::Unknown),
    ];

    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            &models,
            Ep::Cpu,
            VisionOptions {
                tier,
                ..Default::default()
            },
        )
        .expect("load vision");

        let mut matrix = [[0usize; 7]; 7];
        let mut counts = [0usize; 7];
        let mut misclass = [0usize; 7];
        let mut rejected = [0usize; 7];
        let mut seq_first_ok: std::collections::BTreeMap<&str, Option<usize>> =
            std::collections::BTreeMap::new();
        let mut cls_us = Vec::with_capacity(samples.len());
        let mut ocr_ms_total = 0u128;

        for &(src, seq, fidx, exp) in samples {
            seq_first_ok.entry(seq).or_insert(None);
            let (bgra, w, h) = load_image_bgra(&fixtures.join(src)).expect("load fixture");
            let frame = Frame {
                bgra,
                w,
                h,
                stride: w * 4,
                dbg: String::new(),
            };
            let t_ocr = Instant::now();
            let obs = crate::engine::BotEngine::new(AppConfig::default())
                .observe(&frame, &mut vision)
                .expect("observe");
            ocr_ms_total += t_ocr.elapsed().as_millis();

            let t_cls = Instant::now();
            let vote = classify_offline(&obs);
            cls_us.push(t_cls.elapsed().as_micros());

            counts[exp.idx()] += 1;
            matrix[exp.idx()][vote.top.idx()] += 1;
            if vote.top == exp {
                if let Some(slot) = seq_first_ok.get_mut(seq) {
                    if slot.is_none() {
                        *slot = Some(fidx);
                    }
                }
            } else if vote.top == OfflinePage::Unknown {
                rejected[exp.idx()] += 1;
            } else {
                misclass[exp.idx()] += 1;
            }

            // Protected frames must never be misclassified into Hub/Home/Points/Result/ItemList/Difficulty.
            if exp == OfflinePage::Unknown {
                assert_eq!(
                    vote.top,
                    OfflinePage::Unknown,
                    "{tier:?} {src} protected frame misclassified as {:?} (score={} margin={})",
                    vote.top,
                    vote.top_score,
                    vote.margin
                );
            }
        }

        cls_us.sort_unstable();
        let p50 = cls_us[cls_us.len() / 2];
        let p95 = cls_us[(cls_us.len() * 95) / 100];
        let names = ["Hub", "Home", "Points", "Result", "ItemList", "Difficulty", "Protected/Other"];
        println!(
            "[OfflinePageLite {tier:?}] p50={}us p95={}us avg_ocr={}ms",
            p50,
            p95,
            ocr_ms_total / samples.len() as u128
        );
        for (i, name) in names.iter().enumerate() {
            println!(
                "  class={name} count={} misclass={} rejected={} row={:?}",
                counts[i], misclass[i], rejected[i], matrix[i]
            );
        }
        println!("  seq_first_correct={seq_first_ok:?}");
        // Zero misclassifications into wrong active class on protected frames.
        assert_eq!(misclass[OfflinePage::Unknown.idx()], 0);
    }
}

#[test]
fn multi_signal_fusion_vetoes_and_stabilizer() {
    let mut home = obs(&[
        ("前往比赛", 0.22),
        ("赛程表", 0.40),
        ("兑换积分", 0.55),
    ]);
    let base_score = classify(&home).score;
    home.probes.league_go_match_focused = true;
    let boosted_score = classify(&home).score;
    assert!(boosted_score >= base_score.saturating_add(10).min(100));

    // New safety vetoes.
    let mut inbox = home.clone();
    inbox.probes.activity_inbox_overlay = true;
    assert_eq!(classify_detailed(&inbox).veto, VetoReason::InboxOverlay);
    assert_eq!(classify(&inbox).page, Page::Unknown);

    let mut unlabelled = home.clone();
    unlabelled.probes.unlabelled_popup_button = true;
    assert_eq!(classify_detailed(&unlabelled).veto, VetoReason::UnlabelledPopup);
    assert_eq!(classify(&unlabelled).page, Page::Unknown);

    let mut spinner = obs(&[("加载中", 0.50)]);
    spinner.probes.corner_loading_spinner = true;
    assert_eq!(classify_detailed(&spinner).veto, VetoReason::LoadingSpinner);
    assert_eq!(classify(&spinner).page, Page::Unknown);

    // Result fusion boost with blue advance + bottom-right btn_confirm detect.
    let mut res = obs(&[("全场结束", 0.15), ("下一步", 0.80)]);
    let res_base = classify(&res).score;
    res.probes.blue_advance_button = true;
    res.detects.push(v2_vision::Detect {
        c: 2,
        s: 0.80,
        x: 0.80,
        y: 0.90,
        w: 0.16,
        h: 0.06,
    });
    assert!(classify(&res).score >= res_base.saturating_add(12).min(100));

    res.footer_caption = Some("跳过");
    assert_eq!(classify(&res).score, res_base);
    res.detects[0].c = crate::match_brain::CLASS_SKIP_PROMPT;
    assert_eq!(classify(&res).score, res_base);
    res.footer_caption = Some("下一步");
    assert!(classify(&res).score >= res_base.saturating_add(12).min(100));

    // Pre-match roster layout vetoes Hub.
    let mut hub = obs(&[
        ("比赛", 0.1),
        ("我的联赛", 0.4),
        ("活动", 0.5),
        ("好友比赛", 0.6),
    ]);
    assert_eq!(classify(&hub).page, Page::Hub);
    hub.probes.pre_match_roster_layout = true;
    assert_eq!(classify(&hub).page, Page::Unknown);

    // PageStabilizer: ignore single-frame flicker, commit on 2nd frame, clear immediately on veto.
    let mut stab = PageStabilizer::new(2);
    let ok_home = classify_detailed(&home);
    assert_eq!(ok_home.vote.page, Page::Home);
    assert_eq!(stab.observe(ok_home), Page::Unknown);
    assert_eq!(stab.observe(ok_home), Page::Home);
    assert_eq!(stab.observe(classify_detailed(&inbox)), Page::Unknown);
    assert_eq!(stab.stable(), Page::Unknown);
}

#[test]
fn release_replay_loading_evidence_rich_background_cannot_override_real_loader() {
    let mut home=obs(&[("前往比赛",0.22),("赛程表",0.40),("兑换积分",0.55),("积分",0.68)]);
    home.probes.league_go_match_focused=true;
    let real=classify_detailed(&home);
    assert_eq!(real.vote.page,Page::Home);
    let mut stable=PageStabilizer::new(2);
    stable.observe(real);
    assert_eq!(stable.observe(real),Page::Home);
    home.probes.corner_loading_spinner=true;
    let weak=classify_detailed(&home);
    assert_eq!(weak.veto,VetoReason::None);
    assert_eq!(stable.observe(weak),Page::Home);
    home.probes.corner_loading_verified=true;
    assert_eq!(classify_detailed(&home).veto,VetoReason::LoadingSpinner);
    assert_eq!(stable.observe(classify_detailed(&home)),Page::Unknown);
    home.probes.corner_loading_verified=false;
    assert_eq!(stable.observe(classify_detailed(&home)),Page::Unknown);
    assert_eq!(stable.observe(classify_detailed(&home)),Page::Home);
}
