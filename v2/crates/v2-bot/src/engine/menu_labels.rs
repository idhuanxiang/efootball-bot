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
        let nav = || in_band(w, (0.08, 0.46), (0.75, 0.86))
            && words.iter().any(|v| v.text == "任务" && in_band(v, (0.50, 0.63), (0.75, 0.86)))
            && words.iter().any(|v| v.text == "每日小游戏" && in_band(v, (0.63, 0.80), (0.75, 0.86)));
        let league = || words.iter().any(|v| v.text.contains("查看联赛排名")
            && in_band(v, (0.04, 0.30), (0.78, 0.87)))
            && words.iter().any(|v| v.text.contains("我的联赛积分"));
        let (source, label) = match w.text.trim() {
            "我的队" if nav() && (0.22..0.32).contains(&w.x) => ("我的队", "我的球队"),
            "我的求队" if nav() && (0.22..0.32).contains(&w.x) => ("我的求队", "我的球队"),
            "比衰" if nav() && w.x < 0.17 => ("比衰", "比赛"),
            "合約" if nav() && w.x > 0.36 => ("合約", "合约"),
            "賽事信息" if in_band(w, (0.06, 0.24), (0.70, 0.78)) && league()
                => ("賽事信息", "赛事信息"),
            "堂獲事信息" if in_band(w, (0.06, 0.24), (0.70, 0.78)) && league()
                => ("堂獲事信息", "赛事信息"),
            "前往比賽" if in_band(w, (0.06, 0.26), (0.18, 0.32)) && league()
                && words.iter().any(|v| v.text.contains("赛程表")) => ("前往比賽", "前往比赛"),
            // Preserve the observed multiplier. Require the five-game subtitle on this row.
            "经轮值:2x" if in_band(w, (0.21, 0.35), (0.18, 0.78))
                && words.iter().any(|v| v.y < 0.15 && v.text == "我的联赛物品")
                && words.iter().any(|v| (v.x-w.x).abs() < 0.035
                    && (0.02..0.075).contains(&(v.y-w.y)) && v.text == "有效场数:5场")
                && !words.iter().any(|v| matches!(v.text.trim(), "使用物品" | "付款确认" | "取消"))
                => ("经轮值:2x", "经验值:2x"),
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

// Only reread an existing weak box on a recognized layout. A crop cannot
// create a button, infer a missing row or decide which action to take.
pub(super) fn review_weak_label(
    frame: &v2_vision::Frame, words: &mut [Word], vision: &mut v2_vision::Vision,
    repairs: &mut Vec<(&'static str, &'static str)>,
) -> Option<std::time::Duration> {
    use crate::match_numbers::Region;
    let weak = |w: &Word| (0.0..0.60).contains(&w.score) && !w.text.is_empty();
    let weak_nav = |w: &Word| (0.0..0.70).contains(&w.score) && !w.text.is_empty();
    let (idx, region, expected) = if let Some(idx) = words.iter().position(|w|
        weak(w) && w.text != "返回" && in_band(w, (0.055, 0.105), (0.91, 0.96)))
        .filter(|_| words.iter().any(|w| matches!(w.text.as_str(), "锦标赛" | "自定义锦标赛") && w.y > 0.60)
            && words.iter().any(|w| w.text == "比赛" && w.y < 0.16))
    {
        (idx, Region { x0: 0.070, y0: 0.912, x1: 0.109, y1: 0.952 }, "返回")
    } else if let Some(idx) = words.iter().position(|w|
        weak_nav(w) && w.text != "前往比赛" && in_band(w, (0.06, 0.26), (0.18, 0.32)))
        .filter(|_| words.iter().any(|w| w.text.contains("赛程表") || w.text.contains("比赛历史")))
    {
        let w = &words[idx];
        (idx, Region {
            x0: (w.x - 0.015).max(0.0), y0: (w.y - 0.012).max(0.0),
            x1: (w.x + w.w + 0.015).min(1.0), y1: (w.y + w.h + 0.012).min(1.0),
        }, "前往比赛")
    } else if let Some(idx) = words.iter().position(|w|
        weak_nav(w) && w.text != "我的联赛物品" && in_band(w, (0.48, 0.86), (0.35, 0.65)))
        .filter(|_| words.iter().any(|w| w.text.contains("我的联赛积分")))
    {
        let w = &words[idx];
        (idx, Region {
            x0: (w.x - 0.015).max(0.0), y0: (w.y - 0.012).max(0.0),
            x1: (w.x + w.w + 0.015).min(1.0), y1: (w.y + w.h + 0.012).min(1.0),
        }, "我的联赛物品")
    } else {
        let idx = words.iter().position(|w| weak(w) && w.text != "传奇"
            && in_band(w, (0.25, 0.29), (0.72, 0.75)))?;
        if !words.iter().any(|w| w.text == "选择赛事等级" && w.y < 0.15)
            || !words.iter().any(|w| w.text == "顶尖球员"
                && in_band(w, (0.24, 0.32), (0.57, 0.63))) { return None; }
        (idx, Region { x0: 0.245, y0: 0.710, x1: 0.292, y1: 0.759 }, "传奇")
    };
    if words.iter().any(|w| w.text == expected || (w.y < 0.87 && matches!(w.text.trim(), "取消" | "确认" | "付款确认"))) {
        return None;
    }
    let crop = region.crop_line(frame)?;
    let start = std::time::Instant::now();
    let result = if matches!(expected, "传奇" | "前往比赛" | "我的联赛物品")
        && vision.ocr_tier() == v2_core::config::OcrModelTier::Tiny
    {
        vision.review_tiny_line(&crop)
    } else {
        let first = vision.recognize_text_line(&crop).ok().flatten();
        // Never load the secondary model just for the hub footer. Tighten
        // the vertical padding if the primary model found a weak exact match.
        if expected == "返回" && first.as_ref().is_some_and(|v| v.text.trim() == expected && v.score < 0.80) {
            let inner = Region { x0: 0.071, y0: 0.915, x1: 0.114, y1: 0.953 };
            inner.crop_line(frame).and_then(|line| vision.recognize_text_line(&line).ok().flatten())
        } else {
            first
        }
    };
    let threshold = match expected {
        "传奇" => 0.95,
        "前往比赛" | "我的联赛物品" => 0.85,
        _ => 0.80,
    };
    if let Some(read) = result.filter(|v| v.text.trim() == expected && v.score >= threshold) {
        words[idx].text = expected.to_owned();
        words[idx].score = read.score;
        if repairs.len() < 8 { repairs.push(("局部复核", expected)); }
    }
    Some(start.elapsed())
}

pub(super) fn spend_prompt(words: &[Word]) -> bool {
    words.iter().any(|w| in_band(w, (0.38, 0.62), (0.24, 0.41))
        && w.text.trim() == "使用物品")
        && words.iter().any(|w| in_band(w, (0.32, 0.68), (0.41, 0.51))
            && w.text.contains("消耗我的联") && w.text.contains("积分"))
}

pub(super) fn dialog_price(words: &[Word]) -> Option<u32> {
    dialog_price_word(words).map(|(price, _)| price)
}

fn dialog_price_word(words: &[Word]) -> Option<(u32, &Word)> {
    // Exclude the balance, underlying item rows and ambiguous multiple amounts.
    let mut prices = words.iter().filter(|w| in_band(w, (0.42, 0.58), (0.51, 0.60)))
        .filter_map(|w| {
            let trimmed = w.text.trim();
            let stripped = trimmed
                .trim_start_matches([
                    'M', 'm', 'O', 'o', '◎', '●', '○', '①', '②', '③', '④', '⑤', '⑥', '⑦', '⑧', '⑨',
                ])
                .trim();
            let s = stripped.strip_prefix("0 ").map(str::trim).unwrap_or(stripped);
            let n = if let Some((left, right)) = s.split_once([',', '，', '.']) {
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
            (n >= 100).then_some((n, w))
        });
    let price = prices.next()?;
    prices.next().is_none().then_some(price)
}

/// On a verified EXP purchase debit dialog running under Tiny OCR, re-read
/// missing or misread price / Cancel button lines using the Small line reviewer
/// so a single Tiny OCR glitch does not stall the dialog for 4 seconds and back out.
pub(super) fn review_league_debit_labels(
    frame: &v2_vision::Frame,
    words: &mut Vec<Word>,
    vision: &mut v2_vision::Vision,
    repairs: &mut Vec<(&'static str, &'static str)>,
) -> Option<std::time::Duration> {
    use crate::match_numbers::Region;
    if !spend_prompt(words) || vision.ocr_tier() != v2_core::config::OcrModelTier::Tiny {
        return None;
    }
    let mut total = std::time::Duration::ZERO;
    let mut did_reread = false;

    if dialog_price_word(words).is_none() {
        let region = words
            .iter()
            .find(|w| in_band(w, (0.42, 0.58), (0.51, 0.60)))
            .map(|w| Region {
                x0: (w.x - 0.015).max(0.0),
                y0: (w.y - 0.012).max(0.0),
                x1: (w.x + w.w + 0.015).min(1.0),
                y1: (w.y + w.h + 0.012).min(1.0),
            })
            .unwrap_or(Region { x0: 0.42, y0: 0.515, x1: 0.58, y1: 0.595 });
        if let Some(crop) = region.crop_line(frame) {
            let start = std::time::Instant::now();
            let reread = vision.review_tiny_line(&crop);
            total += start.elapsed();
            did_reread = true;
            if let Some(read) = reread.filter(|r| r.score.is_finite() && r.score >= 0.85) {
                let candidate = Word {
                    text: read.text.trim().to_owned(),
                    x: region.x0,
                    y: region.y0,
                    w: region.x1 - region.x0,
                    h: region.y1 - region.y0,
                    score: read.score,
                };
                if matches!(
                    dialog_price_word(std::slice::from_ref(&candidate)),
                    Some((3000 | 6000 | 9000, _))
                ) {
                    words.retain(|w| !in_band(w, (0.42, 0.58), (0.51, 0.60)));
                    words.push(candidate);
                    if repairs.len() < 8 {
                        repairs.push(("局部复核", "扣分金额"));
                    }
                }
            }
        }
    }

    let has_cancel = words.iter().any(|w| {
        in_band(w, (0.40, 0.60), (0.60, 0.76))
            && crate::ocr_norm::normalize_text(&w.text) == "取消"
    });
    if !has_cancel {
        let region = words
            .iter()
            .find(|w| in_band(w, (0.40, 0.60), (0.60, 0.76)))
            .map(|w| Region {
                x0: (w.x - 0.015).max(0.0),
                y0: (w.y - 0.012).max(0.0),
                x1: (w.x + w.w + 0.015).min(1.0),
                y1: (w.y + w.h + 0.012).min(1.0),
            })
            .unwrap_or(Region { x0: 0.43, y0: 0.615, x1: 0.57, y1: 0.715 });
        if let Some(crop) = region.crop_line(frame) {
            let start = std::time::Instant::now();
            let reread = vision.review_tiny_line(&crop);
            total += start.elapsed();
            did_reread = true;
            if let Some(read) = reread.filter(|r| {
                r.score.is_finite()
                    && r.score >= 0.85
                    && crate::ocr_norm::normalize_text(&r.text) == "取消"
            }) {
                words.retain(|w| !in_band(w, (0.40, 0.60), (0.60, 0.76)));
                words.push(Word {
                    text: "取消".into(),
                    x: region.x0,
                    y: region.y0,
                    w: region.x1 - region.x0,
                    h: region.y1 - region.y0,
                    score: read.score,
                });
                if repairs.len() < 8 {
                    repairs.push(("局部复核", "取消"));
                }
            }
        }
    }

    did_reread.then_some(total)
}

/// The debit's amount is the upper button label, not a generic confirm word.
pub(crate) fn league_debit_focus(frame: &v2_vision::Frame, words: &[Word]) -> Option<bool> {
    if !spend_prompt(words) { return None; }
    let (price, pay) = dialog_price_word(words)?;
    if !matches!(price, 3000 | 6000 | 9000) { return None; }
    let mut cancel = words.iter().filter(|w| in_band(w, (0.40, 0.60), (0.60, 0.76))
        && crate::ocr_norm::normalize_text(&w.text) == "取消");
    let cancel = cancel.next().filter(|_| cancel.next().is_none())?;
    let gap = (cancel.y + cancel.h * 0.5) - (pay.y + pay.h * 0.5);
    if !(0.045..=0.18).contains(&gap) { return None; }
    let pay_luma = crate::probes::band_luma(frame, pay);
    let cancel_luma = crate::probes::band_luma(frame, cancel);
    let pay_blue = crate::probes::accent_share(frame, pay);
    let cancel_blue = crate::probes::accent_share(frame, cancel);
    // A unique cyan fill surrounded by a neutral white companion, or a
    // unique white fill against a dark companion. Neither brightness alone
    // nor a price label is sufficient, and conflicting colors abstain.
    match (pay_blue >= 0.35 && cancel_blue < 0.175 && cancel_luma >= 200,
           cancel_blue >= 0.35 && pay_blue < 0.175 && pay_luma >= 200) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ if pay_blue < 0.175 && cancel_blue < 0.175 => match (pay_luma, cancel_luma) {
            (210..=255, 0..=115) => Some(true),
            (0..=115, 210..=255) => Some(false),
            _ => None,
        },
        _ => None,
    }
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
    fn nav_labels_require_the_same_bar_and_exp_requires_its_own_subtitle() {
        let mut nav = vec![word("我的求队", 0.24, 0.79), word("合約", 0.40, 0.79),
            word("任务", 0.55, 0.79), word("每日小游戏", 0.68, 0.30)];
        repair_menu_labels(&mut nav, &mut vec![]);
        assert_eq!(nav[0].text, "我的求队");
        nav[3].y = 0.79;
        repair_menu_labels(&mut nav, &mut vec![]);
        assert_eq!(nav[0].text, "我的球队");
        assert_eq!(nav[1].text, "合约");

        let mut shop = vec![word("我的联赛物品", 0.12, 0.07), word("经轮值:2x", 0.22, 0.72),
            word("有效场数:5场", 0.22, 0.58), word("经轮值:4x", 0.22, 0.72)];
        repair_menu_labels(&mut shop, &mut vec![]);
        assert_eq!(shop[1].text, "经轮值:2x");
        shop[2].y = 0.76;
        shop.push(word("付款确认", 0.5, 0.5));
        repair_menu_labels(&mut shop, &mut vec![]);
        assert_eq!(shop[1].text, "经轮值:2x");
        shop.pop();
        repair_menu_labels(&mut shop, &mut vec![]);
        assert_eq!(shop[1].text, "经验值:2x");
        assert_eq!(shop[3].text, "经轮值:4x");
    }

    #[test]
    fn league_debit_focus_requires_unique_price_and_two_distinct_button_fills() {
        use v2_vision::Frame;
        let words = vec![word("使用物品", 0.44, 0.31),
            word("消耗我的联赛积分以使用物品", 0.40, 0.43),
            word("9,000", 0.47, 0.53), word("取消", 0.47, 0.64)];
        for (w, h) in [(1280usize, 720usize), (1920, 1080), (2560, 1440)] {
            let make = |pay: [u8; 4], cancel: [u8; 4]| {
                let mut bgra = vec![0; w * h * 4];
                for (lo, hi, color) in [(0.50, 0.59, pay), (0.61, 0.70, cancel)] {
                    for y in (lo * h as f64) as usize..(hi * h as f64) as usize {
                        for x in w * 32 / 100..w * 68 / 100 {
                            let i = (y * w + x) * 4;
                            bgra[i..i+4].copy_from_slice(&color);
                        }
                    }
                }
                Frame { w: w as u32, h: h as u32, stride: (w * 4) as u32, bgra, dbg: String::new() }
            };
            let white = [245,245,245,255];
            let blue = [243,150,33,255];
            let dark = [42,42,42,255];
            for (pay, cancel, expected) in [(blue, white, Some(true)), (white, blue, Some(false)),
                (white, dark, Some(true)), (dark, white, Some(false)),
                (blue, blue, None), (white, white, None), (dark, dark, None)] {
                let f = make(pay, cancel);
                assert_eq!(league_debit_focus(&f, &words), expected);
                assert_eq!(league_debit_focus(&f, &words[..3]), None);
                let mut duplicate = words.clone();
                duplicate.push(word("6,000",0.45,0.53));
                assert_eq!(league_debit_focus(&f, &duplicate), None);
                for price in ["3,000", "6,000", "9,000"] {
                    let mut exp = words.clone();
                    exp[2].text = price.into();
                    assert_eq!(league_debit_focus(&f, &exp), expected);
                }
                let mut wrong = words.clone();
                wrong[2].text = "1,000".into();
                assert_eq!(league_debit_focus(&f, &wrong), None);
            }
        }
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

    #[test]
    fn dialog_price_tolerates_coin_icon_prefixes_and_dot_separator_without_stripping_digits() {
        for (raw, expected) in [
            ("0 9,000", Some(9000)),
            ("② 9,000", Some(9000)),
            ("9.000", Some(9000)),
            ("M 6,000", Some(6000)),
            ("19,000", Some(19000)),
            ("09,000", Some(9000)),
        ] {
            let words = vec![word(raw, 0.48, 0.53)];
            assert_eq!(dialog_price(&words), expected, "raw={raw:?}");
        }
    }
}
