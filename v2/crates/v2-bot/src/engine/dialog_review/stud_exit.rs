//! Read-only recognition of workshop pages when switching to a match module.
//! No transaction or receipt belongs to the shared navigation layer.
use crate::{Observation, popup_brain::PopupBrain};
use crate::scenarios::stud::{self, StudScreen};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::engine) enum StudExit {
    Back(&'static str),
    Wait,
}

pub(in crate::engine) fn verified_stud_exit(obs: &Observation) -> Option<StudExit> {
    use StudScreen::*;
    let screen = stud::classify_training_stud(obs);
    let raw = stud::classify_stud(obs);
    let local = |label: &str, x: std::ops::Range<f32>, y: std::ops::Range<f32>| {
        crate::perception::find_local_label(&obs.words, label, |w| {
            x.contains(&crate::scenarios::cx(w)) && y.contains(&crate::scenarios::cy(w))
        }).is_some()
    };
    let back = local("返回", 0.0..0.27, 0.85..1.0);
    let side_cancel = local("取消", 0.52..0.68, 0.85..1.0);
    let filter_return = local("返回", 0.35..0.49, 0.85..1.0);
    let filter_title = |label| local(label, 0.34..0.55, 0.04..0.18);
    let filter_cancel = local("取消", 0.85..0.99, 0.0..0.15);
    let done = local("完成", 0.35..0.65, 0.85..1.0);
    let close = local("关闭", 0.85..0.99, 0.0..0.15);
    let heading = |label| local(label, 0.0..0.30, 0.0..0.20);
    let side = |label| local(label, 0.50..0.99, 0.0..0.35);

    // A distinct modal covering the material chooser remains owned by the
    // existing dialog/transaction arbiter, not by the background exit rule.
    if obs.contains_joined("选择要使用的物品")
        && obs.popup_buttons.iter().any(|b| b.is_confirm && (0.24..0.83).contains(&b.center_y)) {
        return None;
    }

    // The purchase classifier also matches unrelated generic '获得 + OK'
    // notices, so require identifying workshop evidence before claiming one.
    // Independent green skill-result panel plus its white centered receipt
    // is already measured by the pixel probe; OCR can read OK as DK at 640p.
    // Never give this workshop receipt to an unrelated task's match A fallback.
    if obs.probes.stud_skill_panel
        // The training-detail classifier requires both player-actions and
        // display-toggle labels. A blue forward footer without a back-only
        // footer contradicts an ordinary training detail (acquired receipt
        // whose tiny Next text was lost). Wait; do not classify it as settled.
        || (raw == TrainingPlayerDetail && obs.probes.blue_advance_button
            && !obs.probes.back_only_footer)
        || matches!(raw, PostAcquireDetail | SkillConfirm | SkillResult)
        || (raw == AcquiredPopup && obs.contains_joined("我的球队")
            && obs.contains_any(&["查看新球员", "查看签约球员"]))
        || (raw == PaymentConfirm && (obs.contains_joined("商品详情")
            || obs.contains_joined("签下") || obs.probes.stud_transaction_focus.is_some()))
        || (screen == SkillItemSelect && obs.contains_joined("技巧训练")
            && obs.contains_any(&["无法执行动作", "物品不足"]))
    {
        return Some(StudExit::Wait);
    }
    if screen == Unknown || screen == MainMenu || screen == PaymentConfirm || screen == AcquiredPopup {
        return None;
    }
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
        return Some(StudExit::Wait);
    }
    // The chooser's only authorized action is the explicitly visible cancel.
    // Its heading, both choices and cancel must all belong to the foreground.
    if screen == SkillItemSelect {
        if obs.contains_joined("技巧训练")
            && !obs.probes.unlabelled_popup_button
            && !obs.contains_any(&["购买", "付款", "执行训练课", "删除", "消耗", "确认", "确定", "放弃"])
            && local("选择要使用的物品", 0.30..0.70, 0.17..0.36)
            && local("选择", 0.25..0.47, 0.42..0.66)
            && local("随机", 0.52..0.74, 0.42..0.66)
            && local("取消", 0.40..0.60, 0.58..0.85)
            && PopupBrain::button_candidates(obs).iter().all(|b| !b.is_confirm
                && b.label == "取消" && (0.40..0.60).contains(&b.center_x)
                && (0.58..0.85).contains(&b.center_y))
        {
            return Some(StudExit::Back("技巧训练物品选择"));
        }
        return obs.contains_joined("技巧训练").then_some(StudExit::Wait);
    }
    // Do not interpret the dimmed background as an ordinary menu while a
    // distinct foreground confirmation is present. Footer controls are OK.
    if obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || obs.popup_buttons.iter().any(|b| b.is_confirm && (0.24..0.83).contains(&b.center_y))
        || obs.contains_any(&["付款确认", "执行训练课", "是否确认", "是否购买", "确定要", "是否要", "确认购买", "确认删除"])
    {
        return Some(StudExit::Wait);
    }

    // For side menus, words such as '取消' and '解约' are options rather than
    // transaction dialogs. Require the foreground menu's own identity and
    // its return control, never issue A or directional inputs.
    let result = match screen {
        ContractHome if heading("合约") && back => Some("工坊合约主页"),
        MyTeamHome if heading("我的球队") && back => Some("工坊球队主页"),
        ContractPlayerList if heading("普通球员") && back => Some("工坊普通球员名单"),
        SortPopup if side("排序") && side_cancel && obs.contains_joined("价格") => Some("工坊排序菜单"),
        ContractDetail if local("商品详情", 0.22..0.50, 0.85..1.0)
            && local("签下", 0.78..0.99, 0.85..1.0) && back
            && obs.contains_any(&["能力点", "卡牌类型", "进攻技能", "防守技能"]) => Some("工坊商品详情"),
        SquadList if back && stud::owns_training_menu(obs) => Some("工坊球员名单"),
        ActionMenu if stud::owns_training_menu(obs) && side_cancel => Some("工坊动作菜单"),
        Filter if done && filter_cancel && stud::owns_training_menu(obs) => Some("工坊筛选"),
        PositionFilter if filter_return && filter_title("最佳位置") => Some("工坊位置筛选"),
        TrainingFilter if filter_return && filter_title("培育") => Some("工坊培育筛选"),
        RatingFilter if filter_return && filter_title("球员评价") => Some("工坊评价筛选"),
        TrainingPlayerDetail if stud::owns_training_menu(obs) => Some("工坊球员详情"),
        PlayerActions if stud::owns_training_menu(obs) && side_cancel => Some("工坊球员动作"),
        SkillTraining if heading("技巧训练") && (back || close) => Some("工坊技巧训练"),
        _ => None,
    };
    if let Some(menu) = result { return Some(StudExit::Back(menu)); }

    // An identifiable independent page with an unread return control is
    // not permission to fall through to generic A. Do not stretch this to
    // shared player/lineup/filter screens used by other modules.
    let identity_without_exit = match screen {
        ContractHome => heading("合约") && obs.contains_any(&["特殊球员名单", "可自定义物品"]),
        ContractPlayerList => heading("普通球员") && obs.contains_joined("排序") && obs.contains_joined("筛选"),
        SortPopup => side("排序") && heading("普通球员") && obs.contains_joined("价格"),
        ContractDetail => local("商品详情", 0.22..0.50, 0.85..1.0)
            && local("签下", 0.78..0.99, 0.85..1.0)
            && obs.contains_any(&["能力点", "卡牌类型", "进攻技能", "防守技能"]),
        SkillTraining => heading("技巧训练") && obs.contains_joined("附加技巧") && obs.contains_joined("技巧列表"),
        _ => false,
    };
    identity_without_exit.then_some(StudExit::Wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(words: &[(&str, f32, f32)]) -> Observation {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.replace_words(words.iter().map(|(s, x, y)| crate::Word {
            text: (*s).to_owned(), x: *x, y: *y, w: 0.05, h: 0.035, score: 0.98,
        }).collect());
        obs
    }

    #[test]
    fn workshop_exit_requires_foreground_return_control() {
        let sort = [("排序", 0.54, 0.09), ("价格", 0.55, 0.40),
            ("普通球员", 0.14, 0.09), ("取消", 0.57, 0.92)];
        assert_eq!(verified_stud_exit(&frame(&sort)), Some(StudExit::Back("工坊排序菜单")));
        let mut wrong = sort;
        wrong[3].1 = 0.09; // dimmed background is not foreground B.
        assert_eq!(verified_stud_exit(&frame(&wrong)), Some(StudExit::Wait));
        let mut stale = frame(&sort);
        stale.evidence_stale = true;
        assert_eq!(verified_stud_exit(&stale), Some(StudExit::Wait));

        let skill = frame(&[("技巧训练", 0.08, 0.09), ("附加技巧", 0.50, 0.19),
            ("技巧列表", 0.42, 0.92), ("关闭", 0.89, 0.06)]);
        assert_eq!(verified_stud_exit(&skill), Some(StudExit::Back("工坊技巧训练")));
        let mut covered = skill.clone();
        covered.probes.dialog_panel_on_black = true;
        assert_eq!(verified_stud_exit(&covered), Some(StudExit::Wait));
    }

    #[test]
    fn independent_workshop_identity_without_return_waits_but_shared_filters_do_not_claim() {
        let detail = frame(&[("商品详情",0.28,0.92),("签下",0.88,0.92),
            ("卡牌类型",0.05,0.4),("能力点",0.51,0.24)]);
        assert_eq!(verified_stud_exit(&detail), Some(StudExit::Wait));
        let shared_filter=frame(&[("球员",0.08,0.09),("球员评价",0.37,0.09),
            ("筛选",0.22,0.09)]);
        assert_eq!(verified_stud_exit(&shared_filter),None);
        let skill=frame(&[("技巧训练",0.08,0.09),("附加技巧",0.52,0.19),("技巧列表",0.42,0.92)]);
        assert_eq!(verified_stud_exit(&skill),Some(StudExit::Wait));
    }

    #[test]
    fn workshop_exit_never_completes_transaction_or_claims_generic_receipt() {
        for words in [
            vec![("付款确认", 0.43, 0.33), ("使用GP签下这名球员", 0.41, 0.44), ("取消", 0.47, 0.65)],
            vec![("获得", 0.43, 0.38), ("我的球队", 0.42, 0.49), ("查看新球员", 0.54, 0.49), ("OK", 0.48, 0.60)],
            vec![("技巧训练", 0.08, 0.09), ("执行训练课", 0.43, 0.33), ("取消", 0.47, 0.65)],
            vec![("技巧训练", 0.08, 0.09), ("习得", 0.43, 0.45), ("OK", 0.47, 0.79)],
        ] {
            assert_eq!(verified_stud_exit(&frame(&words)), Some(StudExit::Wait));
        }
        let generic = frame(&[("获得", 0.43, 0.36), ("OK", 0.48, 0.65)]);
        assert_eq!(verified_stud_exit(&generic), None);
    }
}
