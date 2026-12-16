use crate::Word;

fn in_band(w: &Word, x: (f32, f32), y: (f32, f32)) -> bool {
    let cx = w.x + w.w * 0.5;
    let cy = w.y + w.h * 0.5;
    (x.0..x.1).contains(&cx) && (y.0..y.1).contains(&cy)
}

// Repair only the action label, before both pixel probes and menu classifiers.
// Never add these aliases to the global lexicon.
pub(super) fn repair_menu_labels(words: &mut [Word], repairs: &mut Vec<(&'static str, &'static str)>) {
    for i in 0..words.len() {
        let w = &words[i];
        let (source, label) = match w.text.trim() {
            "前往比臺" | "前往比賽" if in_band(w, (0.06, 0.26), (0.18, 0.32))
                && words.iter().any(|v| in_band(v, (0.0, 0.32), (0.32, 0.57))
                    && v.text.contains("比赛历史"))
                && words.iter().any(|v| in_band(v, (0.60, 1.0), (0.35, 0.80))
                    && v.text.contains("主要奖励"))
                && words.iter().any(|v| v.y > 0.82 && v.text.contains("活动设置"))
                => (if w.text.trim() == "前往比臺" { "前往比臺" } else { "前往比賽" }, "前往比赛"),
            "洋情" if in_band(w, (0.08, 0.45), (0.64, 0.95))
                && words.iter().any(|v| v.text.trim() == "进入"
                    && (v.x - w.x).abs() < 0.05 && (0.04..0.18).contains(&(w.y - v.y)))
                && words.iter().any(|v| v.x > 0.70 && v.y < 0.18 && v.text.contains("关闭"))
                && words.iter().any(|v| v.x < 0.45 && v.y < 0.30 && v.text.contains("结束倒数"))
                => ("洋情", "详情"),
            "取洲" if in_band(w, (0.40, 0.60), (0.60, 0.74))
                && spend_prompt(words) && dialog_price(words).is_some()
                => ("取洲", "取消"),
            _ => continue,
        };
        if repairs.len() < 8 {
            repairs.push((source, label));
        }
        words[i].text = label.to_owned();
    }
}

pub(super) fn spend_prompt(words: &[Word]) -> bool {
    words.iter().any(|w| in_band(w, (0.38, 0.62), (0.24, 0.41))
        && w.text.trim() == "使用物品")
        && words.iter().any(|w| in_band(w, (0.32, 0.68), (0.41, 0.51))
            && w.text.contains("消耗我的联") && w.text.contains("积分"))
}

pub(super) fn dialog_price(words: &[Word]) -> Option<u32> {
    // Exclude the balance, underlying item rows and ambiguous multiple amounts.
    let mut prices = words.iter().filter(|w| in_band(w, (0.42, 0.58), (0.51, 0.60)))
        .filter_map(|w| {
            let s = w.text.trim().trim_start_matches(['M', 'm']).trim();
            let n = if let Some((left, right)) = s.split_once([',', '，']) {
                if !(1..=3).contains(&left.len()) || right.len() != 3
                    || !left.bytes().chain(right.bytes()).all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                left.parse::<u32>().ok()? * 1000 + right.parse::<u32>().ok()?
            } else {
                if !s.bytes().all(|b| b.is_ascii_digit()) { return None; }
                s.parse::<u32>().ok()?
            };
            (n >= 100).then_some(n)
        });
    let price = prices.next()?;
    prices.next().is_none().then_some(price)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::BotEngine, match_brain::{MatchBrain, PageKind}, Observation};
    use crate::scenarios::{classify_menu, MenuScreen};
    use v2_core::AppConfig;

    fn word(text: &str, x: f32, y: f32) -> Word {
        Word { text: text.into(), x, y, w: 0.06, h: 0.03, score: 0.92 }
    }

    #[test]
    fn repairs_are_local_to_the_two_weekly_layouts() {
        let mut home = vec![word("前往比臺", 0.10, 0.22), word("比赛历史", 0.05, 0.36),
            word("离获得主要奖励还差", 0.67, 0.58)];
        repair_menu_labels(&mut home, &mut Vec::new());
        assert_eq!(home[0].text, "前往比臺");
        home.push(word("活动设置", 0.27, 0.92));
        repair_menu_labels(&mut home, &mut Vec::new());
        assert_eq!(home[0].text, "前往比赛");
        let mut intro = vec![word("进入", 0.24, 0.73), word("洋情", 0.68, 0.83),
            word("关闭", 0.88, 0.06), word("结束倒数", 0.05, 0.16)];
        repair_menu_labels(&mut intro, &mut Vec::new());
        assert_eq!(intro[1].text, "洋情");
        intro[1].x = 0.24;
        repair_menu_labels(&mut intro, &mut Vec::new());
        assert_eq!(intro[1].text, "详情");
    }

    #[test]
    fn price_must_be_unique_and_inside_the_prompt() {
        let mut words = vec![word("使用物品", 0.44, 0.31), word("消耗我的联真积分以使用物品", 0.40, 0.43),
            word("取洲", 0.48, 0.63), word("9,000", 0.73, 0.74)];
        repair_menu_labels(&mut words, &mut Vec::new());
        assert_eq!(words[2].text, "取洲");
        words.push(word("90,00", 0.48, 0.53));
        assert_eq!(dialog_price(&words), None);
        words.pop();
        words.push(word("9,000", 0.48, 0.53));
        assert_eq!(dialog_price(&words), Some(9000));
        words.push(word("6,000", 0.43, 0.53));
        assert_eq!(dialog_price(&words), None);
        words.pop();
        repair_menu_labels(&mut words, &mut Vec::new());
        assert_eq!(words[2].text, "取消");
        let obs = Observation { words, ..Observation::default() };
        assert_eq!(MatchBrain::new().classify(&obs), PageKind::PurchaseDialog);
        assert_eq!(classify_menu(&obs), MenuScreen::PurchaseDialog);
        let mut engine = BotEngine::new(AppConfig::default());
        assert!(engine.tick(&obs).is_back());
    }

    #[test]
    fn success_message_is_not_a_debit() {
        let words = vec![word("使用物品", 0.44, 0.36), word("下场开始5场比赛内获得四倍经验值", 0.39, 0.48),
            word("OK", 0.48, 0.58), word("9,000", 0.76, 0.75)];
        assert!(!spend_prompt(&words));
        assert_eq!(dialog_price(&words), None);
    }
}
