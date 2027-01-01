//! Safe reverse navigation: a workshop task may leave a recognized match menu
//! only through a visible return control. Never accept an isolated menu word.
use crate::{Observation, screen_predicates, scenarios::{self, MenuScreen}};
use crate::scenarios::ai_ladder::{classify_ai_ladder, AlScreen};
use crate::scenarios::weekly::{classify_weekly, WkScreen};

/// Reuse weekly's real EventsList classification: the focused card's
/// Continue footer is navigation, not an ordinary confirmation dialog.
/// Back is independent of which card/tab is selected.
pub(crate) fn verified_weekly_events_back(obs: &Observation) -> bool {
    use crate::probes::WeeklyListFocus;
    let visible_back = crate::perception::find_local_label(&obs.words, "返回", |w| {
        (0.0..0.27).contains(&scenarios::cx(w)) && (0.84..1.0).contains(&scenarios::cy(w))
            && w.score.is_finite() && w.score >= 0.70
    }).is_some();
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button || obs.probes.loading_veto(true)
        || obs.probes.blue_advance_button || obs.probes.pitch_like || !visible_back
        || obs.contains_any(&["购买", "付款", "支付", "消耗", "删除", "解约", "确认", "取消",
            "退出比赛", "离开比赛", "重新开始", "放弃", "执行训练课", "选择要使用的物品", "下一步"])
        || classify_weekly(obs) != WkScreen::EventsList
    { return false; }
    // The real Players list advertises "SIGN 1 RANDOM PLAYER!" inside
    // its left reward card. That precise, located banner is not a prompt.
    // Do not exempt any other sign/transaction text or any actual modal.
    let mut local=obs.clone();
    if obs.probes.weekly_list_focus != WeeklyListFocus::Unknown
        && obs.probes.back_only_footer && obs.popup_buttons.is_empty()
    {
        local.replace_words(obs.words.iter().filter(|w| {
            let text=w.text.split_whitespace().collect::<Vec<_>>().join(" ");
            !((0.08..0.35).contains(&scenarios::cx(w))
                && (0.48..0.75).contains(&scenarios::cy(w))
                && text.trim_end_matches('!').trim_end().eq_ignore_ascii_case("SIGN 1 RANDOM PLAYER"))
        }).cloned().collect());
    }
    if crate::engine::popup_safety::sensitive_reason(&local).is_some() { return false; }
    // Same card-footer geometry as the weekly classifier. Do not exempt a
    // center dialog, an unlabelled sibling, or a non-card button.
    obs.popup_buttons.iter().all(|b| {
        obs.probes.weekly_list_focus != WeeklyListFocus::Unknown
            && matches!(b.label.as_str(), "继续" | "进入") && b.is_confirm
            && (0.76..=0.87).contains(&b.center_y)
            && [0.20_f32,0.50,0.80].into_iter().any(|c| (b.center_x-c).abs()<=0.10)
    })
}

pub(crate) fn verified_other_module_back(obs: &Observation) -> Option<&'static str> {
    if verified_weekly_events_back(obs) { return Some("每周活动列表"); }
    let at = |label: &str, x: std::ops::Range<f32>, y: std::ops::Range<f32>| {
        crate::perception::find_local_label(&obs.words, label, |w| {
            x.contains(&scenarios::cx(w)) && y.contains(&scenarios::cy(w))
                && w.score.is_finite() && w.score >= 0.70
        }).is_some()
    };
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button || obs.probes.loading_veto(true)
        || obs.probes.blue_advance_button || obs.probes.pitch_like
        || !at("返回", 0.0..0.27, 0.84..1.0)
        || obs.contains_any(&["购买", "付款", "支付", "消耗", "删除", "解约", "确认", "取消",
            "退出比赛", "离开比赛", "重新开始", "放弃", "执行训练课", "选择要使用的物品", "下一步"])
        || obs.popup_buttons.iter().any(|b| !matches!(b.label.as_str(), "进入" | "前往比赛" | "比赛计划"))
    {
        return None;
    }
    let league_home = screen_predicates::looks_like_league_home(obs)
        && at("前往比赛",0.02..0.43,0.08..0.44)
        && at("赛程表",0.02..0.34,0.20..0.70);
    // The league home has a fixed exchange-points navigation tile. Tiny
    // sometimes joins its icon OCR to the label, which the generic modal
    // guard rightly treats as suspicious elsewhere. Exempt precisely the
    // located, exact tile word only on the independently verified home.
    let local = if league_home {
        screen_predicates::without_league_home_exchange_tile(obs)
    } else {
        obs.clone()
    };
    let hub = crate::hub_tiles::is_real_match_hub(obs, scenarios::classify_menu(obs) == MenuScreen::MatchHub);
    if crate::engine::popup_safety::sensitive_reason(&local).is_some()
        && !(hub && crate::engine::verified_hub_promo_back(obs))
    {
        return None;
    }
    if hub {
        return Some("比赛入口");
    }
    match classify_ai_ladder(obs) {
        AlScreen::CategorySelect if obs.contains_any(&["对阵AI类别", "AI类别"])
            && obs.contains_any(&["对阵玩家类别", "玩家类别"]) => return Some("联赛类别选择"),
        AlScreen::DivisionHome if at("前往比赛",0.02..0.43,0.08..0.44)
            && obs.contains_any(&["组别分布", "当前积分", "当前实力评分", "比赛场次", "胜率", "比赛历史"])
            => return Some("排位组别主页"),
        _ => {}
    }
    match classify_weekly(obs) {
        WkScreen::EventIntro => return Some("每周活动介绍"),
        WkScreen::EventHome if at("前往比赛",0.02..0.43,0.08..0.44) => return Some("每周活动主页"),
        WkScreen::ChallengeList if at("挑战清单",0.0..0.35,0.0..0.22) => return Some("挑战清单"),
        WkScreen::TeamEffortHome => return Some("阵容挑战主页"),
        WkScreen::MatchHistory if at("比赛历史",0.0..0.35,0.0..0.22) => return Some("比赛历史"),
        _ => {}
    }
    if screen_predicates::verified_league_overview_back(obs) {
        return Some("我的联赛赛季总览");
    }
    if league_home {
        return Some("我的联赛主页");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn frame(items: &[(&str,f32,f32)]) -> Observation {
        let mut obs=Observation::default();
        obs.probes.has_pixels=true;
        obs.replace_words(items.iter().map(|(label,x,y)|Word {
            text: (*label).into(), x:*x,y:*y,w:0.06,h:0.035,score:0.98,
        }).collect());
        obs
    }

    #[test]
    fn stud_reverse_navigation_requires_independent_module_layout_and_visible_back() {
        let old_false_positive=frame(&[("比赛计划",0.55,0.92),("返回",0.08,0.92)]);
        assert!(verified_other_module_back(&old_false_positive).is_none());
        let category=frame(&[("对阵AI类别",0.18,0.65),("对阵玩家类别",0.62,0.65),("返回",0.08,0.92)]);
        assert_eq!(verified_other_module_back(&category),Some("联赛类别选择"));
        let mut stale=category.clone(); stale.evidence_stale=true;
        assert!(verified_other_module_back(&stale).is_none());
        let missing_return=frame(&[("对阵AI类别",0.18,0.65),("对阵玩家类别",0.62,0.65)]);
        assert!(verified_other_module_back(&missing_return).is_none());
        let mut pitch=category.clone(); pitch.probes.pitch_like=true;
        assert!(verified_other_module_back(&pitch).is_none());
        let mut receipt=category.clone(); receipt.probes.blue_advance_button=true;
        assert!(verified_other_module_back(&receipt).is_none());
        // The located home tile is not a modal or a purchase grant; changing
        // it to an exchange action or adding another one must remain blocked.
        let home=[("前往比赛",0.10,0.23),("赛程表",0.08,0.36),
            ("赛事信息",0.08,0.72),("兑换积分",0.39,0.36),("返回",0.08,0.92)];
        assert_eq!(verified_other_module_back(&frame(&home)),Some("我的联赛主页"));
        let mut transaction=home;
        transaction[3].0="兑换球员";
        assert!(verified_other_module_back(&frame(&transaction)).is_none());
    }

    #[test]
    fn stud_weekly_card_continue_is_navigation_not_popup() {
        use crate::{engine::BotEngine, probes::WeeklyListFocus};
        use crate::popup_brain::PopupButton;
        use super::super::StudScenario;
        use v2_core::AppConfig;
        // Real 22:08:10 OCR: card Continue is not a foreground popup.
        let mut obs=frame(&[
            ("对阵AI",0.36,0.065),("对阵玩家",0.60,0.065),
            ("巡回活动",0.08,0.21),("挑战活动（主题）",0.38,0.22),
            ("奖励",0.08,0.64),("奖励",0.38,0.64),("奖励",0.68,0.64),
            ("继续",0.17,0.79),("继续",0.47,0.79),("继续",0.77,0.79),
            ("返回",0.08,0.92),
        ]);
        obs.probes.weekly_list_focus=WeeklyListFocus::AiCard;
        obs.popup_buttons=vec![PopupButton {
            label:"继续".into(), is_confirm:true, center_x:0.20, center_y:0.81,
            w:0.24,h:0.05,luma:240,accent:0.0,
        }];
        assert_eq!(classify_weekly(&obs),WkScreen::EventsList);
        for (id,scenario) in [
            ("intlstudbuy",StudScenario::buy()),("intlstudtrain",StudScenario::train()),
            ("intlstud",StudScenario::buy_and_train()),
        ] {
            let mut e=BotEngine::new(AppConfig {dry_run:true,..Default::default()});
            e.register(Box::new(scenario));
            assert!(e.set_active(id));
            let action=e.tick(&obs);
            assert!(action.is_back(),"{id}: expected Back, got {action:?}");
        }
        assert_eq!(verified_other_module_back(&obs),Some("每周活动列表"));
        let mut modal=obs.clone();
        modal.popup_buttons[0].center_y=0.50;
        modal.replace_words([modal.words.clone(),frame(&[("确认",0.48,0.50)]).words].concat());
        assert!(verified_other_module_back(&modal).is_none());
        let mut loading=obs.clone(); loading.probes.corner_loading_verified=true;
        assert!(verified_other_module_back(&loading).is_none());
        let mut stale=obs.clone(); stale.evidence_stale=true;
        assert!(verified_other_module_back(&stale).is_none());
        let mut missing_back=obs.clone();
        missing_back.replace_words(obs.words.iter().filter(|w| w.text!="返回").cloned().collect());
        assert!(!verified_weekly_events_back(&missing_back));
        let mut unknown=obs.clone(); unknown.probes.weekly_list_focus=WeeklyListFocus::Unknown;
        assert!(!verified_weekly_events_back(&unknown));
        let mut ad=obs.clone();
        ad.popup_buttons.clear();
        ad.probes.back_only_footer=true;
        ad.replace_words([obs.words.clone(),frame(&[("SIGN 1 RANDOM PLAYER!",0.20,0.59)]).words].concat());
        assert!(verified_weekly_events_back(&ad));
        let mut real_prompt=ad.clone();
        real_prompt.replace_words([ad.words.clone(),frame(&[("Sign now",0.48,0.52)]).words].concat());
        assert!(!verified_weekly_events_back(&real_prompt));
        let mut dialog=ad.clone(); dialog.probes.dialog_panel_on_black=true;
        assert!(!verified_weekly_events_back(&dialog));
    }

    #[test]
    fn release_replay_stud_reverse_navigation_real_frames() {
        use crate::engine::BotEngine;
        use v2_core::{AppConfig,config::OcrModelTier};
        use v2_vision::{Ep,Frame,Vision,VisionOptions,load_image_bgra};
        let repo=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let root=repo.join("tests/EfootballBot.Tests/TestData");
        let models=repo.join("src/EfootballBot/models");
        for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
            let cfg=AppConfig { ocr_tier:tier, dry_run:true, ..Default::default() };
            let mut vision=Vision::from_models_dir(&models,Ep::Cpu,VisionOptions { tier,..Default::default() }).unwrap();
            for (name,allow) in [
                ("matchhub_user_1.png",true),("user_focus_go.png",true),
                ("weekly/weekly_events_list.png",true),("weekly/weekly_list_greencheck.png",true),
                ("weekly/weekly_events_list_vsplayers.png",true),("weekly/challenge_list.png",true),
                ("weekly/weekly_event_home.png",true),
                ("fulltime_user_1.png",false),("inmatch_user_1.png",false),("stud/stud_09_payment.png",false),
            ] {
                // These fixtures are independent cold starts, not successive
                // captures of one page; avoid sharing any prior OCR cache.
                let mut engine=BotEngine::new(cfg.clone());
                let (bgra,w,h)=load_image_bgra(&root.join(name)).unwrap();
                let image=Frame { bgra,w,h,stride:w*4,dbg:name.into() };
                let obs=engine.observe(&image,&mut vision).unwrap();
                let result=verified_other_module_back(&obs);
                if name.contains("weekly_events_list") || name.contains("weekly_list_greencheck") {
                    use super::super::StudScenario;
                    for (id,scenario) in [
                        ("intlstudbuy",StudScenario::buy()),("intlstudtrain",StudScenario::train()),
                        ("intlstud",StudScenario::buy_and_train()),
                    ] {
                        let mut e=BotEngine::new(cfg.clone());
                        e.register(Box::new(scenario));
                        assert!(e.set_active(id));
                        let action=e.tick(&obs);
                        assert!(action.is_back(),"{tier:?}/{name}/{id}: {action:?}; result={result:?}, weekly={:?}, sensitive={:?}, probes={:?}, buttons={:?}, words={:?}",classify_weekly(&obs),crate::engine::popup_safety::sensitive_reason(&obs),obs.probes,obs.popup_buttons,obs.words);
                    }
                }
                assert_eq!(result.is_some(),allow,"{tier:?}/{name}: {result:?}, menu={:?}, weekly={:?}, ladder={:?}, stale={}, black={}, probes={:?}, buttons={:?}, words={:?}",scenarios::classify_menu(&obs),classify_weekly(&obs),classify_ai_ladder(&obs),obs.evidence_stale,obs.mostly_black,obs.probes,obs.popup_buttons,obs.words);
            }
        }
    }
}
