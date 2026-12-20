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
    "金币",
    "消耗GP",
    "使用GP",
    "消耗",
    "购买",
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

/// 判断居中弹窗区域是否命中敏感词。
/// 返回命中的词条用于诊断记录。
pub(crate) fn sensitive_reason(obs: &Observation) -> Option<&'static str> {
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
    if tokens.is_empty() {
        return None;
    }

    for &needle in ALWAYS_BLOCKED {
        let n = needle.to_ascii_uppercase();
        if joined.contains(&n) {
            return Some(needle);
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
    if let Some(reason) = sensitive_reason(obs) {
        return PopupSafety::SensitiveBlocked(reason);
    }
    PopupSafety::Safe
}

/// 是否为敏感弹窗（便捷布尔封装）。
pub(crate) fn is_sensitive_generic_popup(obs: &Observation) -> bool {
    matches!(classify_generic_popup(obs), PopupSafety::SensitiveBlocked(_))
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
}
