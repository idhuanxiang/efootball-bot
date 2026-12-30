//! 统一公共弹窗安全分类（v3.6.4）。
//!
//! 将原先散落在 `decision.rs`、`dialog_review.rs`、`popup_brain.rs` 的敏感词判断收敛到此处：
//! - 严禁使用「含某安全词就豁免整张弹窗」的子串豁免（例如 `"重置兑换积分"`、
//!   `"兑换积分后删除记录"` 必须被拦截）。
//! - 结构化安全例外（如积分到账、难度选择、游戏画面设置、已批准的道具覆盖）由调用方显式判定，
//!   不靠文本子串绕过。

use crate::match_brain::{is_difficulty_choice, is_game_settings_dialog};
use crate::ocr_norm::normalize_text;
use crate::popup_brain::PopupBrain;
use crate::Observation;

/// 通用弹窗安全分类结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopupSafety {
    /// 未命中敏感操作词，允许按既有规则处理。
    Safe,
    /// 命中敏感操作（破坏性操作 / 消耗货币 / 退出比赛等），禁止通用确认路径按 A。
    SensitiveBlocked(&'static str),
    /// 由专属业务流程结构化接管的页面/弹窗（非通用提示）。
    ScenarioOwned(&'static str),
}

/// 始终禁止通用弹窗自动确认的敏感词（归一化去空白后匹配）。
const ALWAYS_BLOCKED: &[&str] = &[
    "解约",
    "出售",
    "删除",
    "重置",
    "退出比赛",
    "离开比赛",
    "放弃",
    "支付",
    "付款",
    "使用金币",
    "花费",
    "消耗GP",
    "使用GP",
    "消耗",
    "购买",
    "选择要使用的物品",
];

fn in_modal_band(x: f32, y: f32, w: f32, h: f32) -> bool {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    (0.18..=0.82).contains(&cx) && (0.15..=0.80).contains(&cy)
}

fn compact_upper(text: &str) -> String {
    normalize_text(text)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase()
}

fn modal_tokens(obs: &Observation) -> (Vec<String>, String) {
    let merged = obs.merged_words();
    let iter = obs
        .words
        .iter()
        .chain(merged.iter())
        .filter(|w| in_modal_band(w.x, w.y, w.w, w.h));

    // 先收集居中区域规范化词条，既查单词也查拼接文本（覆盖被拆框的“消耗”+“GP”/“是否”+“支付”+“金币”）。
    let mut tokens: Vec<String> = Vec::new();
    let mut joined = String::new();
    for w in iter {
        let t = compact_upper(&w.text);
        if !t.is_empty() {
            joined.push_str(&t);
            tokens.push(t);
        }
    }
    (tokens, joined)
}

/// 识别「上一场比赛被放弃 / 无法返回比赛。你败北了。」这一类仅含单个 OK 的纯告知弹窗。
/// 只要出现取消按钮、非确认按钮或其他敏感词，一律不视为安全告知。
pub(crate) fn is_previous_match_abandoned_notice(obs: &Observation) -> bool {
    if obs.popup_buttons.iter().any(|b| !b.is_confirm) {
        return false;
    }
    let (tokens, joined) = modal_tokens(obs);
    if tokens.is_empty() {
        return false;
    }
    let matches_notice = joined.contains("上一场比赛被放弃")
        || (joined.contains("无法返回比赛") && joined.contains("败北"));
    if !matches_notice || joined.contains("取消") {
        return false;
    }
    for &needle in ALWAYS_BLOCKED {
        if needle == "放弃" {
            continue;
        }
        if joined.contains(&needle.to_ascii_uppercase()) {
            return false;
        }
    }
    !tokens.iter().any(|t| t.contains("兑换") && t != "兑换积分")
}

/// 始终禁止通用弹窗自动确认的敏感英文词（按 ASCII 词边界匹配，避免误伤 `Replay`/`Display` 等词）。
const ALWAYS_BLOCKED_EN: &[&str] = &[
    "buy",
    "purchase",
    "pay",
    "payment",
    "spend",
    "cost",
    "coin",
    "coins",
    "cancel",
    "delete",
    "remove",
    "reset",
    "release",
    "sell",
    "abandon",
    "forfeit",
    "quit",
    "exit",
    "sign",
    "exchange",
    "redeem",
    "discard",
    "overwrite",
];

fn contains_ascii_word(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    for i in 0..=(h.len() - n.len()) {
        if h[i..i + n.len()].eq_ignore_ascii_case(n) {
            let left_ok = i == 0 || !h[i - 1].is_ascii_alphanumeric();
            let right_ok = i + n.len() == h.len() || !h[i + n.len()].is_ascii_alphanumeric();
            if left_ok && right_ok {
                return true;
            }
        }
    }
    false
}

/// 检查给定 OCR 词集中是否包含英文敏感词（按词边界匹配，覆盖 `Buy now`、`Pay 100 GP`、`Exit match` 等短语）。
pub(crate) fn has_sensitive_english_words<'a>(
    words: impl Iterator<Item = &'a crate::Word>,
) -> Option<&'static str> {
    for w in words {
        let t: String = w.text.chars().map(crate::ocr_norm::normalize_char).collect();
        if t.is_empty() {
            continue;
        }
        for &needle in ALWAYS_BLOCKED_EN {
            if contains_ascii_word(&t, needle) {
                return Some(needle);
            }
        }
    }
    None
}

/// 检查整帧 OCR 是否包含英文敏感词。
pub(crate) fn has_sensitive_english(obs: &Observation) -> Option<&'static str> {
    let merged = obs.merged_words();
    has_sensitive_english_words(obs.words.iter().chain(merged.iter()))
}

/// 检查居中弹窗区域是否包含英文敏感词。
pub(crate) fn has_sensitive_english_in_modal(obs: &Observation) -> Option<&'static str> {
    let merged = obs.merged_words();
    has_sensitive_english_words(
        obs.words
            .iter()
            .chain(merged.iter())
            .filter(|w| in_modal_band(w.x, w.y, w.w, w.h)),
    )
}

/// A menu may remain visible beneath a prompt with no labelled buttons.
/// Keep this separate from the dedicated verified transaction handler.
pub(crate) fn navigation_spend_prompt(obs: &Observation) -> bool {
    let (_, text) = modal_tokens(obs);
    // The ordinary player tile advertises “签下你最喜欢的球员”.
    // A central confirmation question or currency + intent is a prompt.
    let currency = text.contains("GP") || text.contains("金币");
    let question = text.contains("是否") || text.contains("确认");
    (text.contains("签下") && (currency || question))
        || (currency && (question || text.contains("使用")))
        || text.contains("是否购")
}

/// 判断居中弹窗区域是否命中敏感词。
/// 返回命中的词条用于诊断记录。
pub(crate) fn sensitive_reason(obs: &Observation) -> Option<&'static str> {
    let (tokens, joined) = modal_tokens(obs);
    if tokens.is_empty() {
        return None;
    }

    let abandoned_notice = is_previous_match_abandoned_notice(obs);
    for &needle in ALWAYS_BLOCKED {
        if needle == "放弃" && abandoned_notice {
            continue;
        }
        let n = needle.to_ascii_uppercase();
        if joined.contains(&n) {
            return Some(needle);
        }
    }
    if let Some(en) = has_sensitive_english_in_modal(obs) {
        if !(abandoned_notice && en == "abandon") {
            return Some(en);
        }
    }

    // “兑换”单独处理：只有词条本身恰为“兑换积分”（我的联赛主页入口）时允许；
    // 任意包含其他字样（如“兑换球员”“重置兑换积分”“兑换积分后删除记录”）一律拦截。
    for t in &tokens {
        if t.contains("兑换") && t != "兑换积分" {
            return Some("兑换");
        }
    }
    None
}

/// 对通用/兜底确认路径做统一安全分类。
pub(crate) fn classify_generic_popup(obs: &Observation) -> PopupSafety {
    if is_difficulty_choice(obs) {
        return PopupSafety::ScenarioOwned("difficulty_choice");
    }
    if is_game_settings_dialog(obs) {
        return PopupSafety::ScenarioOwned("game_settings_dialog");
    }
    if PopupBrain::is_league_points_award(obs) {
        return PopupSafety::ScenarioOwned("league_points_award");
    }
    if PopupBrain::is_replace_dialog(obs) {
        return PopupSafety::ScenarioOwned("replace_dialog");
    }
    if crate::match_brain::is_login_reward_overlay(obs) {
        let (_, joined) = modal_tokens(obs);
        if !obs.popup_buttons.iter().any(|b| !b.is_confirm)
            && !joined.contains("取消")
            && sensitive_reason(obs).is_none()
        {
            return PopupSafety::ScenarioOwned("login_reward_overlay");
        }
    }
    if let Some(reason) = sensitive_reason(obs) {
        return PopupSafety::SensitiveBlocked(reason);
    }
    PopupSafety::Safe
}

/// 是否为敏感弹窗（便捷布尔封装）。
pub(crate) fn is_sensitive_generic_popup(obs: &Observation) -> bool {
    matches!(classify_generic_popup(obs), PopupSafety::SensitiveBlocked(_))
}

/// Shared FullTime confirmation veto across all match scenarios and generic
/// fallback paths. Blocks blind Confirm when verified loading, a non-confirm
/// popup button, cancel wording, or foreground sensitive wording is present,
/// while allowing clean FullTime settlement frames to advance even if OCR
/// drops the footer "下一步" text.
pub(crate) fn fulltime_confirm_blocked(obs: &Observation) -> bool {
    obs.probes.corner_loading_verified
        || obs.popup_buttons.iter().any(|b| !b.is_confirm)
        || crate::match_brain::has_cancel_words(obs)
        || sensitive_reason(obs).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn centered(text: &str) -> Observation {
        Observation {
            words: vec![Word {
                text: text.to_string(),
                x: 0.35,
                y: 0.38,
                w: 0.30,
                h: 0.05,
                score: 0.99,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn blocks_all_four_codex_offline_phrases_even_when_mixed_with_safe_words() {
        for phrase in [
            "消耗 GP",
            "是否支付金币",
            "重置兑换积分",
            "兑换积分后删除记录",
        ] {
            let obs = centered(phrase);
            assert!(
                matches!(classify_generic_popup(&obs), PopupSafety::SensitiveBlocked(_)),
                "expected SensitiveBlocked for {phrase:?}, got {:?}",
                classify_generic_popup(&obs)
            );
        }
    }

    #[test]
    fn allows_plain_exchange_points_entry_and_ignores_edge_noise() {
        let entry = centered("兑换积分");
        assert_eq!(classify_generic_popup(&entry), PopupSafety::Safe);

        let edge = Observation {
            words: vec![Word {
                text: "是否支付金币".into(),
                x: 0.01,
                y: 0.01,
                w: 0.08,
                h: 0.03,
                score: 0.99,
            }],
            ..Default::default()
        };
        assert_eq!(classify_generic_popup(&edge), PopupSafety::Safe);
    }

    #[test]
    fn blocks_split_box_spend_and_gold_tokens() {
        let obs = Observation {
            words: vec![
                Word { text: "消耗".into(), x: 0.36, y: 0.40, w: 0.08, h: 0.04, score: 0.98 },
                Word { text: "GP".into(), x: 0.46, y: 0.40, w: 0.06, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        assert!(matches!(
            classify_generic_popup(&obs),
            PopupSafety::SensitiveBlocked(_)
        ));
    }

    #[test]
    fn allows_previous_match_abandoned_single_ok_notice() {
        let obs = Observation {
            words: vec![
                Word { text: "上一场比赛被放弃".into(), x: 0.36, y: 0.37, w: 0.28, h: 0.06, score: 0.99 },
                Word { text: "无法返回比赛。你败北了。".into(), x: 0.39, y: 0.49, w: 0.22, h: 0.03, score: 0.99 },
                Word { text: "OK".into(), x: 0.47, y: 0.59, w: 0.06, h: 0.04, score: 0.99 },
            ],
            popup_buttons: vec![crate::popup_brain::PopupButton {
                label: "ok".into(),
                is_confirm: true,
                center_x: 0.50,
                center_y: 0.61,
                w: 0.06,
                h: 0.04,
                luma: 235,
                accent: 0.85,
            }],
            ..Default::default()
        };
        assert!(is_previous_match_abandoned_notice(&obs));
        assert_eq!(classify_generic_popup(&obs), PopupSafety::Safe);
    }

    #[test]
    fn still_blocks_active_forfeit_and_abandoned_with_cancel_or_spend() {
        let active_forfeit = centered("是否放弃比赛");
        assert_eq!(
            classify_generic_popup(&active_forfeit),
            PopupSafety::SensitiveBlocked("放弃")
        );

        let with_cancel = Observation {
            words: vec![
                Word { text: "上一场比赛被放弃".into(), x: 0.36, y: 0.37, w: 0.28, h: 0.06, score: 0.99 },
                Word { text: "取消".into(), x: 0.32, y: 0.59, w: 0.08, h: 0.04, score: 0.99 },
            ],
            popup_buttons: vec![
                crate::popup_brain::PopupButton {
                    label: "取消".into(),
                    is_confirm: false,
                    center_x: 0.36,
                    center_y: 0.61,
                    w: 0.08,
                    h: 0.04,
                    luma: 230,
                    accent: 0.1,
                },
                crate::popup_brain::PopupButton {
                    label: "ok".into(),
                    is_confirm: true,
                    center_x: 0.62,
                    center_y: 0.61,
                    w: 0.06,
                    h: 0.04,
                    luma: 235,
                    accent: 0.85,
                },
            ],
            ..Default::default()
        };
        assert!(!is_previous_match_abandoned_notice(&with_cancel));
        assert_eq!(
            classify_generic_popup(&with_cancel),
            PopupSafety::SensitiveBlocked("放弃")
        );

        let with_spend = Observation {
            words: vec![
                Word { text: "上一场比赛被放弃".into(), x: 0.36, y: 0.37, w: 0.28, h: 0.06, score: 0.99 },
                Word { text: "支付金币".into(), x: 0.40, y: 0.49, w: 0.20, h: 0.04, score: 0.99 },
            ],
            ..Default::default()
        };
        assert!(!is_previous_match_abandoned_notice(&with_spend));
        assert!(matches!(
            classify_generic_popup(&with_spend),
            PopupSafety::SensitiveBlocked(_)
        ));
    }

    #[test]
    fn allows_login_reward_overlay_with_coins_and_inbox_coin_receipt() {
        let login_reward = Observation {
            words: vec![
                Word { text: "游戏主菜单".into(), x: 0.08, y: 0.08, w: 0.12, h: 0.04, score: 0.99 },
                Word { text: "商店".into(), x: 0.40, y: 0.08, w: 0.06, h: 0.04, score: 0.99 },
                Word { text: "学院".into(), x: 0.60, y: 0.08, w: 0.06, h: 0.04, score: 0.99 },
                Word { text: "登录奖励".into(), x: 0.42, y: 0.28, w: 0.16, h: 0.05, score: 0.99 },
                Word { text: "50 金币".into(), x: 0.44, y: 0.50, w: 0.12, h: 0.04, score: 0.99 },
            ],
            ..Default::default()
        };
        assert_eq!(
            classify_generic_popup(&login_reward),
            PopupSafety::ScenarioOwned("login_reward_overlay")
        );

        let inbox_receipt = Observation {
            words: vec![
                Word { text: "奖励已发送至收件箱。".into(), x: 0.40, y: 0.34, w: 0.20, h: 0.04, score: 0.99 },
                Word { text: "50 金币".into(), x: 0.44, y: 0.48, w: 0.12, h: 0.04, score: 0.99 },
                Word { text: "OK".into(), x: 0.47, y: 0.62, w: 0.06, h: 0.04, score: 0.99 },
            ],
            popup_buttons: vec![crate::popup_brain::PopupButton {
                label: "ok".into(),
                is_confirm: true,
                center_x: 0.50,
                center_y: 0.64,
                w: 0.06,
                h: 0.04,
                luma: 235,
                accent: 0.85,
            }],
            ..Default::default()
        };
        assert_eq!(classify_generic_popup(&inbox_receipt), PopupSafety::Safe);

        let special_login = Observation {
            words: vec![
                Word { text: "特别登录活动".into(), x: 0.40, y: 0.34, w: 0.20, h: 0.04, score: 0.99 },
                Word { text: "50 金币".into(), x: 0.44, y: 0.48, w: 0.12, h: 0.04, score: 0.99 },
                Word { text: "OK".into(), x: 0.47, y: 0.62, w: 0.06, h: 0.04, score: 0.99 },
            ],
            popup_buttons: vec![crate::popup_brain::PopupButton {
                label: "ok".into(),
                is_confirm: true,
                center_x: 0.50,
                center_y: 0.64,
                w: 0.06,
                h: 0.04,
                luma: 235,
                accent: 0.85,
            }],
            ..Default::default()
        };
        assert_eq!(classify_generic_popup(&special_login), PopupSafety::Safe);
    }

    #[test]
    fn still_blocks_coin_spend_even_if_mixed_with_reward_words() {
        let login_spend = Observation {
            words: vec![
                Word { text: "登录奖励".into(), x: 0.42, y: 0.28, w: 0.16, h: 0.05, score: 0.99 },
                Word { text: "支付50金币".into(), x: 0.40, y: 0.48, w: 0.20, h: 0.04, score: 0.99 },
            ],
            ..Default::default()
        };
        assert!(matches!(
            classify_generic_popup(&login_spend),
            PopupSafety::SensitiveBlocked(_)
        ));

        let inbox_spend = Observation {
            words: vec![
                Word { text: "奖励已发送至收件箱。".into(), x: 0.40, y: 0.34, w: 0.20, h: 0.04, score: 0.99 },
                Word { text: "是否消耗50金币".into(), x: 0.38, y: 0.48, w: 0.24, h: 0.04, score: 0.99 },
            ],
            ..Default::default()
        };
        assert!(matches!(
            classify_generic_popup(&inbox_spend),
            PopupSafety::SensitiveBlocked(_)
        ));

        let use_coin = centered("是否使用金币续约");
        assert!(matches!(
            classify_generic_popup(&use_coin),
            PopupSafety::SensitiveBlocked(_)
        ));
    }

    #[test]
    fn blocks_english_sensitive_phrases_with_word_boundaries() {
        for phrase in [
            "Buy now",
            "Purchase now",
            "Pay 100 GP",
            "Cancel order",
            "Exit match",
            "Delete save",
            "Quit game",
        ] {
            let obs = centered(phrase);
            assert!(
                matches!(classify_generic_popup(&obs), PopupSafety::SensitiveBlocked(_)),
                "expected SensitiveBlocked for {phrase:?}, got {:?}",
                classify_generic_popup(&obs)
            );
            assert!(has_sensitive_english(&obs).is_some(), "expected hit for {phrase:?}");
        }
        for safe in ["Replay", "Display settings", "Next", "Continue", "OK"] {
            let obs = centered(safe);
            assert_eq!(
                classify_generic_popup(&obs),
                PopupSafety::Safe,
                "expected Safe for {safe:?}"
            );
            assert!(has_sensitive_english(&obs).is_none(), "unexpected hit for {safe:?}");
        }
    }
}
