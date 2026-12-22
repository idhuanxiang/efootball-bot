//! Bounded, same-frame OCR for known menu fields. A crop cannot classify a menu.
mod anchors;
use v2_vision::{Bgra, Frame, Vision};

use crate::hub_tiles::{self, HUB_SLOT_RANGES};
use crate::match_numbers::Region;
use crate::ocr_norm::normalize_text;
use crate::scenarios::DIFFICULTIES;
use crate::{Observation, Word};

/// One extra OCR pass, only when the active scenario sees its menu but lacks a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiOcrRequest {
    Hub(&'static str),
    Difficulty(&'static str, bool),
    Division,
    AiCategory,
    WeeklyFirstChallenge,
    WeeklySettingsLevel(u16),
    LeagueGo,
    LeaguePanel,
}

fn cx(w: &Word) -> f32 {
    w.x + w.w / 2.0
}
fn cy(w: &Word) -> f32 {
    w.y + w.h / 2.0
}
fn slot(x: f32) -> Option<usize> {
    HUB_SLOT_RANGES
        .iter()
        .position(|&(lo, hi)| (lo..hi).contains(&x))
}
fn difficulty_row(w: &Word, centered: bool) -> bool {
    if centered {
        (0.23..0.43).contains(&cx(w)) && (0.26..0.83).contains(&cy(w))
    } else {
        cx(w) < 0.25 && (0.20..0.89).contains(&cy(w))
    }
}

impl UiOcrRequest {
    pub(crate) fn hub(obs: &Observation, target: &'static str) -> Option<Self> {
        (obs.focused_hub_slot.is_some() && hub_tiles::visible_tile_slot(obs, target).is_none())
            .then_some(Self::Hub(target))
    }

    pub(crate) fn difficulty(obs: &Observation, target: &str, centered: bool) -> Option<Self> {
        let &name = DIFFICULTIES.iter().find(|&&name| name == target)?;
        (!obs
            .words
            .iter()
            .any(|w| difficulty_row(w, centered) && normalize_text(&w.text) == name))
        .then_some(Self::Difficulty(name, centered))
    }

    pub(crate) fn league_go(obs: &Observation) -> Option<Self> {
        (!obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
            && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
            && crate::match_brain::has_my_league_home_layout(obs)
            && crate::probes::league_home_button(&obs.words, "前往比赛").is_none()
            && crate::probes::league_season_end_button(&obs.words).is_none())
            .then_some(Self::LeagueGo)
    }

    pub(crate) fn weekly_settings_level(obs: &Observation) -> Option<Self> {
        let mut labels = obs.words.iter().filter(|w| normalize_text(&w.text) == "赛事等级"
            && (0.53..=0.70).contains(&cx(w)) && (0.13..=0.25).contains(&cy(w)));
        let first = labels.next()?;
        labels.next().is_none().then_some(Self::WeeklySettingsLevel((cy(first) * 1000.0).round() as u16))
    }

    fn region(self) -> Region {
        let (x0, y0, x1, y1) = match self {
            Self::Hub("我的联赛") => (0.05, 0.30, 0.95, 0.55),
            Self::Hub(_) => (0.05, 0.63, 0.95, 0.85),
            Self::Difficulty(_, true) => (0.23, 0.26, 0.43, 0.83),
            Self::Difficulty(_, false) => (0.01, 0.20, 0.25, 0.89),
            Self::LeaguePanel => (0.65, 0.32, 0.84, 0.40),
            Self::LeagueGo => (0.045, 0.16, 0.28, 0.34),
            Self::Division => (0.06, 0.01, 0.36, 0.22),
            Self::AiCategory => (0.06, 0.30, 0.35, 0.63),
            Self::WeeklyFirstChallenge => (0.070, 0.185, 0.195, 0.375),
            Self::WeeklySettingsLevel(label) => {
                let y = f32::from(label) / 1000.0;
                (0.53, y + 0.018, 0.70, y + 0.09)
            }
        };
        Region { x0, y0, x1, y1 }
    }

    fn accept(self, obs: &Observation, word: &Word) -> Option<String> {
        let norm = normalize_text(&word.text);
        match self {
            Self::Hub(title) => {
                let i = slot(cx(word))?;
                let matches = if title == "eFootball联赛" {
                    matches!(
                        norm.to_ascii_lowercase().as_str(),
                        "efootball联赛" | "efootballtm联赛" | "efootballr联赛"
                    )
                } else {
                    norm == title
                };
                // Do not override a differently identified card.
                (matches && hub_tiles::title_at_slot(obs, i).is_none()).then(|| title.to_owned())
            }
            Self::Difficulty(name, centered) => {
                let rank = DIFFICULTIES.iter().position(|d| *d == name)?;
                let compatible = obs
                    .words
                    .iter()
                    .filter(|w| difficulty_row(w, centered))
                    .all(|w| {
                        let label = normalize_text(&w.text);
                        let Some(other) = DIFFICULTIES.iter().position(|d| *d == label) else {
                            return true;
                        };
                        if other == rank {
                            return false;
                        }
                        let distance = cy(word) - cy(w);
                        distance.abs() >= 0.035 && (rank > other) == (distance > 0.0)
                    });
                (norm == name && difficulty_row(word, centered) && compatible)
                    .then(|| name.to_owned())
            }
            Self::LeaguePanel => (matches!(norm.as_str(), "使用的物品" | "挑战")
                && word.score >= 0.85 && (0.66..0.80).contains(&cx(word))
                && (0.33..0.39).contains(&cy(word))).then_some(norm),
            Self::LeagueGo => (norm == "前往比赛" && word.score >= 0.85
                && (0.06..0.26).contains(&cx(word)) && (0.18..0.32).contains(&cy(word)))
                .then_some(norm),
            Self::Division => {
                let digits = norm.strip_prefix("组别")?;
                (digits.bytes().all(|c| c.is_ascii_digit())
                    && digits.parse::<u8>().is_ok_and(|n| (1..=10).contains(&n)))
                .then_some(norm)
            }
            Self::WeeklyFirstChallenge => {
                // 只接受完整 01；残字不补成编号，交由焦点兜底。
                (norm.eq_ignore_ascii_case("o1") || norm == "01")
                    .then(|| "01".to_owned())
            }
            Self::WeeklySettingsLevel(label) => {
                let dy = cy(word) - f32::from(label) / 1000.0;
                ((0.53..=0.70).contains(&cx(word)) && (0.024..=0.085).contains(&dy)
                    && (0.85..=1.0).contains(&word.score) && DIFFICULTIES.contains(&norm.as_str()))
                    .then_some(norm)
            }
            Self::AiCategory => {
                let text = norm.to_ascii_lowercase();
                (text == "对阵ai类别" || text == "ai类别").then(|| "对阵AI类别".to_owned())
            }
        }
    }
}

// Narrow only when exactly two distinct cards are known. Never infer a
// missing label from slot order, or accept an ambiguous crop.
fn missing_card(obs: &Observation, request: UiOcrRequest) -> Option<Region> {
    let UiOcrRequest::Hub(target) = request else { return None };
    if obs.hub_focus_needs_retry || obs.focused_hub_slot? >= 3 { return None; }
    let mut titles: [Option<String>; 3] = Default::default();
    for (x, title) in hub_tiles::review_tiles(obs) {
        let i = slot(x)?;
        if title == target || titles[i].as_ref().is_some_and(|old| old != &title) {
            return None;
        }
        titles[i] = Some(title);
    }
    let mut known = titles.iter().flatten();
    if known.next()? == known.next()? || known.next().is_some() { return None; }
    let (x0, x1) = HUB_SLOT_RANGES[titles.iter().position(Option::is_none)?];
    Some(Region { x0, x1, ..request.region() })
}

fn recover_card(
    frame: &Frame, obs: &Observation, request: UiOcrRequest, vision: &mut Vision,
) -> Option<Word> {
    let region = missing_card(obs, request)?;
    recover_region(frame, obs, request, region, |crop| {
        let words = vision.recognize_card(crop)?;
        // A card usually has a description under the title. Only a second
        // title is a conflict. Still require the exact requested label below.
        let titles = words.iter().filter(|w| {
            hub_tiles::normalize_title(&normalize_text(&w.text)).is_some()
        }).count();
        (titles == 1).then_some(words)
    }).filter(|w| (0.94..=1.0).contains(&w.score))
}

pub(crate) fn recover_with_vision(
    frame: &Frame,
    obs: &Observation,
    request: UiOcrRequest,
    vision: &mut Vision,
) -> Option<Word> {
    if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button || !obs.popup_buttons.is_empty()
    {
        return None;
    }
    if let Some(word) = recover_card(frame, obs, request, vision) {
        return Some(word);
    }
    if let Some((region, target)) = anchors::line(obs, request) {
        let mut conflict = false;
        let hit = recover_region(frame, obs, request, region, |crop| {
            let first = vision.recognize_text_line(crop).ok().flatten();
            let (word, blocked) = anchors::choose(first, target, || vision.review_tiny_line(crop));
            conflict = blocked;
            word.map(|word| vec![word])
        });
        if conflict || hit.is_some() {
            return hit;
        }
    }
    if matches!(request, UiOcrRequest::WeeklySettingsLevel(_)) {
        let hit = recover_region(frame, obs, request, request.region(), |crop| {
            let exact = |w: &Word| w.score >= 0.85
                && DIFFICULTIES.contains(&normalize_text(&w.text).as_str());
            let word = vision.recognize_text_line(crop).ok().flatten().filter(exact)
                .or_else(|| vision.review_tiny_line(crop).filter(exact))?;
            Some(vec![word])
        });
        if hit.is_some() { return hit; }
    }
    recover(frame, obs, request, |crop| {
        if matches!(request, UiOcrRequest::WeeklyFirstChallenge)
            && vision.ocr_tier() == v2_core::config::OcrModelTier::Tiny
        {
            // The existing scenario guard has already found and aligned the
            // challenge list. Read this known line without a second detector pass.
            vision.recognize_number(crop).ok().flatten()
                .filter(|word| word.score.is_finite() && word.score >= 0.85)
                .map(|word| vec![word])
        } else if matches!(request, UiOcrRequest::LeagueGo | UiOcrRequest::LeaguePanel) {
            vision.recognize_field(crop).ok()
        } else {
            vision.recognize(crop).ok()
        }
    })
}

pub(crate) fn recover(
    frame: &Frame,
    obs: &Observation,
    request: UiOcrRequest,
    recognize: impl FnMut(&Bgra<'_>) -> Option<Vec<Word>>,
) -> Option<Word> {
    recover_region(frame, obs, request, request.region(), recognize)
}

fn recover_region(
    frame: &Frame,
    obs: &Observation,
    request: UiOcrRequest,
    region: Region,
    mut recognize: impl FnMut(&Bgra<'_>) -> Option<Vec<Word>>,
) -> Option<Word> {
    if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black {
        return None;
    }
    let (crop, x, y) = region.crop(frame)?;
    let words = recognize(&crop)?;
    let mut candidates = words.into_iter().filter_map(|mut w| {
        if ![w.x, w.y, w.w, w.h].iter().all(|v| (0.0..=1.0).contains(v))
            || !w.score.is_finite()
            || w.w <= 0.0
            || w.h <= 0.0
            || w.x + w.w > 1.001
            || w.y + w.h > 1.001
        {
            return None;
        }
        w.x = (x as f32 + w.x * crop.w as f32) / frame.w as f32;
        w.y = (y as f32 + w.y * crop.h as f32) / frame.h as f32;
        w.w *= crop.w as f32 / frame.w as f32;
        w.h *= crop.h as f32 / frame.h as f32;
        w.text = request.accept(obs, &w)?;
        Some(w)
    });
    let best = candidates.next()?;
    candidates.next().is_none().then_some(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scenario;
    use v2_core::AppConfig;

    fn frame() -> Frame {
        Frame {
            w: 1280,
            h: 720,
            stride: 5120,
            bgra: vec![125; 1280 * 720 * 4],
            dbg: String::new(),
        }
    }
    fn word(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.to_owned(),
            x,
            y,
            w: 0.08,
            h: 0.035,
            score: 0.99,
        }
    }

    #[test]
    fn dynamic_card_needs_two_distinct_unambiguous_neighbours() {
        let mut obs = Observation {
            words: vec![word("锦标赛", 0.12, 0.68), word("我的联赛", 0.76, 0.38)],
            focused_hub_slot: Some(1), ..Default::default()
        };
        let request = UiOcrRequest::Hub("活动");
        let r = missing_card(&obs, request).unwrap();
        assert_eq!((r.x0, r.x1), HUB_SLOT_RANGES[1]);
        let hit = recover_region(&frame(), &obs, request, r, |crop| {
            assert!(crop.w < 400);
            Some(vec![word("活动", 0.4, 0.4)])
        }).unwrap();
        assert_eq!(slot(cx(&hit)), Some(1));
        obs.words.push(word("初出茅庐", 0.12, 0.68));
        assert!(missing_card(&obs, request).is_none());
        obs.words.truncate(1);
        assert!(missing_card(&obs, request).is_none());
    }

    #[test]
    fn league_crop_needs_a_known_missing_label_and_strong_unique_read() {
        let mut base = Observation {
            words: vec![word("比赛记录", 0.7, 0.3), word("赛程表", 0.1, 0.4), word("赛季纪录", 0.4, 0.5)],
            ..Default::default()
        };
        base.probes.has_pixels = true;
        let request = UiOcrRequest::league_go(&base).unwrap();
        let f = frame();
        let mut label = word("前往比赛", 0.3, 0.4);
        label.score = 0.6;
        assert!(recover(&f, &base, request, |_| Some(vec![label.clone()])).is_none());
        label.score = 0.99;
        assert!(recover(&f, &base, request, |_| Some(vec![label.clone(), label.clone()])).is_none());
        base.probes.dialog_panel_on_black = true;
        assert!(UiOcrRequest::league_go(&base).is_none());
        base.probes.dialog_panel_on_black = false;
        base.words.push(word("前往比赛", 0.1, 0.23));
        assert!(UiOcrRequest::league_go(&base).is_none());
    }

    #[test]
    fn hub_keeps_real_card_coordinates_and_rejects_conflicts() {
        let frame = frame();
        let obs = Observation {
            focused_hub_slot: Some(0),
            ..Default::default()
        };
        let request = UiOcrRequest::hub(&obs, "活动").unwrap();
        let candidate = word("活动", 0.39, 0.66);
        let found = recover(&frame, &obs, request, |_| Some(vec![candidate.clone()])).unwrap();
        assert_eq!(slot(cx(&found)), Some(1));
        assert!(recover(&frame, &obs, request, |_| Some(vec![
            candidate.clone(),
            candidate.clone()
        ]))
        .is_none());
        let conflicting = Observation {
            words: vec![word("锦标赛", 0.40, 0.74)],
            ..obs
        };
        assert!(recover(&frame, &conflicting, request, |_| Some(vec![
            candidate.clone()
        ]))
        .is_none());
        assert!(recover(&frame, &conflicting, request, |_| Some(vec![word(
            "活动已完成",
            0.11,
            0.66
        )]))
        .is_none());
    }

    #[test]
    fn weekly_first_challenge_crop_recovers_only_the_complete_number() {
        let frame = frame();
        let obs = Observation::default();
        for label in ["0", "1C", "02"] {
            assert!(recover(&frame, &obs, UiOcrRequest::WeeklyFirstChallenge, |_| {
                Some(vec![word(label, 0.22, 0.15)])
            })
            .is_none());
        }
        let recovered = recover(&frame, &obs, UiOcrRequest::WeeklyFirstChallenge, |crop| {
            assert!(crop.w < frame.w / 5 && crop.h < frame.h / 4);
            let mut w = word("O1", 0.18, 0.13);
            w.h = 0.55;
            Some(vec![w])
        }).unwrap();
        assert_eq!(recovered.text, "01");
        let cards = crate::scenarios::weekly::scan_challenge_cards(&Observation {
            words: vec![recovered],
            ..obs
        });
        assert_eq!(cards.first().map(|c| c.index), Some(1));
    }

    #[test]
    fn weekly_card_crop_is_not_run_on_stale_or_blocked_evidence() {
        let frame = frame();
        for mut obs in [Observation { evidence_stale: true, ..Default::default() }, Observation::default()] {
            if !obs.evidence_stale {
                obs.probes.dialog_panel_on_black = true;
            }
            assert!(recover(&frame, &obs, UiOcrRequest::WeeklyFirstChallenge, |_| {
                panic!("blocked observations must not call OCR")
            }).is_none());
        }
    }

    #[test]
    fn weekly_tiny_reads_real_card_crop_without_redetecting() {
        use v2_vision::{load_image_bgra, Ep, Vision, VisionOptions};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (bgra, w, h) = load_image_bgra(
            &root.join("tests/EfootballBot.Tests/TestData/weekly/challenge_list.png"),
        ).unwrap();
        let frame = Frame { w, h, stride: w * 4, bgra, dbg: String::new() };
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"), Ep::Cpu, VisionOptions::default(),
        ).unwrap();
        let obs = Observation::default();
        let word = recover_with_vision(
            &frame, &obs, UiOcrRequest::WeeklyFirstChallenge, &mut vision,
        ).expect("Tiny should read 01 without redetecting the known crop");
        let cards = crate::scenarios::weekly::scan_challenge_cards(&Observation {
            words: vec![word],
            ..obs
        });
        assert_eq!(cards.first().map(|card| card.index), Some(1));
    }

    #[test]
    fn difficulty_checks_row_order_and_skips_when_already_read() {
        let frame = frame();
        let first = DIFFICULTIES[0];
        let target = DIFFICULTIES[1];
        let mut obs = Observation {
            words: vec![word(first, 0.1, 0.37)],
            ..Default::default()
        };
        let request = UiOcrRequest::difficulty(&obs, target, false).unwrap();
        assert!(recover(&frame, &obs, request, |_| Some(vec![word(
            target, 0.3, 0.03
        )]))
        .is_none());
        let recovered = recover(&frame, &obs, request, |_| {
            Some(vec![word(target, 0.3, 0.45)])
        })
        .unwrap();
        assert!(cy(&recovered) > 0.45);
        obs.words.push(recovered);
        assert!(UiOcrRequest::difficulty(&obs, target, false).is_none());
    }

    #[test]
    fn ai_division_requires_a_known_page_and_rejects_ambiguous_or_stale_reads() {
        let scenario = crate::scenarios::AiLadderScenario::new();
        let cfg = AppConfig::default();
        let frame = frame();
        assert!(scenario
            .ui_ocr_request(&Observation::default(), &cfg)
            .is_none());
        let mut obs = Observation {
            words: vec![word("前往比赛", 0.10, 0.22), word("组别分布", 0.4, 0.4)],
            ..Default::default()
        };
        let request = scenario.ui_ocr_request(&obs, &cfg).unwrap();
        assert!(matches!(request, UiOcrRequest::Division));
        assert!(recover(&frame, &obs, request, |_| Some(vec![word(
            "组别11", 0.2, 0.2
        )]))
        .is_none());
        assert!(recover(&frame, &obs, request, |_| Some(vec![
            word("组别3", 0.2, 0.2),
            word("组别8", 0.2, 0.4)
        ]))
        .is_none());
        let found = recover(&frame, &obs, request, |_| {
            Some(vec![word("组别3", 0.2, 0.2)])
        })
        .unwrap();
        let mut enriched = obs.clone();
        enriched.words.push(found);
        assert!(scenario.accepts_ui_ocr(&obs, &enriched));
        assert_eq!(
            crate::scenarios::ai_ladder::parse_division(&enriched),
            Some(3)
        );
        obs.evidence_stale = true;
        assert!(recover(&frame, &obs, request, |_| panic!("stale frame")).is_none());
    }

    #[test]
    fn category_rejects_the_other_card_and_does_not_scan_unknown_pages() {
        let frame = frame();
        let scenario = crate::scenarios::AiLadderScenario::new();
        let cfg = AppConfig::default();
        let mut obs = Observation {
            words: vec![word("对阵玩家类别", 0.38, 0.4)],
            ..Default::default()
        };
        let request = scenario.ui_ocr_request(&obs, &cfg).unwrap();
        assert!(matches!(request, UiOcrRequest::AiCategory));
        assert!(recover(&frame, &obs, request, |_| Some(vec![word(
            "对阵玩家类别",
            0.2,
            0.2
        )]))
        .is_none());
        assert!(recover(&frame, &obs, request, |_| Some(vec![word(
            "对阵AI类别",
            0.2,
            0.2
        )]))
        .is_some());
        obs.probes.dialog_panel_on_black = true;
        assert!(recover(&frame, &obs, request, |_| panic!("overlay")).is_none());
    }
    #[test]
    fn real_menu_labels_with_both_local_model_tiers() {
        use std::path::Path;
        use v2_core::config::{OcrEngineKind, OcrModelTier};
        use v2_vision::{Ep, Vision, VisionOptions};

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let fixtures = repo.join("tests/EfootballBot.Tests/TestData");
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(
                &repo.join("src/EfootballBot/models"),
                Ep::Cpu,
                VisionOptions {
                    tier,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(vision.ocr_engine(), OcrEngineKind::RustOcr);
            for (path, request, expected) in [
                (
                    "user_focus_go.png", UiOcrRequest::LeagueGo, "前往比赛",
                ),
                (
                    "user_focus_points.png", UiOcrRequest::LeagueGo, "前往比赛",
                ),
                (
                    "matchhub_after_category_exit.png",
                    UiOcrRequest::Hub("活动"),
                    "活动",
                ),
                (
                    "difficulty_2.png",
                    UiOcrRequest::Difficulty("标准", true),
                    "标准",
                ),
                (
                    "weekly/wk_difficulty_focus.png",
                    UiOcrRequest::Difficulty("标准", false),
                    "标准",
                ),
                (
                    "weekly/wk_difficulty_focus.png",
                    UiOcrRequest::Difficulty("传奇", false),
                    "传奇",
                ),
            ] {
                let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join(path)).unwrap();
                let f = Frame {
                    bgra,
                    w,
                    h,
                    stride: w * 4,
                    dbg: String::new(),
                };
                // Represent a trusted base frame in which the target alone was missed.
                let obs = Observation {
                    focused_hub_slot: Some(2),
                    ..Default::default()
                };
                if let UiOcrRequest::Difficulty(label, _) = request {
                    let words = vision.recognize(&f.as_bgra()).unwrap().into_iter()
                        .filter(|w| normalize_text(&w.text) != label).collect();
                    let anchored = Observation { words, ..Default::default() };
                    if label == "传奇" {
                        assert!(anchors::line(&anchored, request).is_none());
                        let hit = recover_with_vision(&f, &anchored, request, &mut vision).unwrap();
                        assert_eq!(hit.text, label);
                    } else {
                        let (line, _) = anchors::line(&anchored, request)
                            .unwrap_or_else(|| panic!("missing neighbours for {tier:?}/{path}/{label}"));
                        let (crop, _, _) = line.crop(&f).unwrap();
                        let read = vision.recognize_text_line(&crop).unwrap().unwrap();
                        assert_eq!(read.text.trim(), label, "{tier:?} {path}");
                        let hit = recover_with_vision(&f, &anchored, request, &mut vision).unwrap();
                        assert_eq!(hit.text, label);
                        assert!((line.y0..line.y1).contains(&cy(&hit)));
                    }
                }
                let found = recover_with_vision(&f, &obs, request, &mut vision);
                if let UiOcrRequest::Hub("活动") = request {
                    let actual = slot(cx(found.as_ref().unwrap())).unwrap();
                    // Simulate the other two cards being read, keeping the actual
                    // target pixels and the label position from the broad read.
                    let mut partial = obs.clone();
                    let mut labels = ["锦标赛", "我的联赛"].into_iter();
                    for (i, (x, _)) in HUB_SLOT_RANGES.iter().enumerate() {
                        if i != actual {
                            partial.words.push(word(labels.next().unwrap(), x + 0.05, 0.68));
                        }
                    }
                    let narrow = missing_card(&partial, request).unwrap();
                    let (crop, _, _) = narrow.crop(&f).unwrap();
                    assert!(crop.w * 2 < f.w);
                    let recovered = recover_card(&f, &partial, request, &mut vision).unwrap();
                    assert_eq!(recovered.text, expected);
                    assert_eq!(slot(cx(&recovered)), Some(actual));
                }
                if matches!(request, UiOcrRequest::LeagueGo) {
                    if tier == OcrModelTier::Tiny {
                        let region = Region { x0: 0.090, y0: 0.219, x1: 0.164, y1: 0.268 };
                        let (crop, _, _) = region.crop(&f).unwrap();
                        let review = vision.review_tiny_line(&crop).unwrap();
                        assert_eq!(review.text.trim(), "前往比赛");
                        assert_eq!(vision.ocr_tier(), OcrModelTier::Tiny);
                    }
                    let via_detector = recover(&f, &obs, request, |crop| vision.recognize_field(crop).ok());
                    assert_eq!(via_detector.as_ref().map(|w| w.text.as_str()), Some(expected));
                    let words = found.iter().cloned().collect::<Vec<_>>();
                    assert_eq!(crate::probes::go_focused(&f, &words), path == "user_focus_go.png", "{tier:?} {path} {found:?}");
                }
                assert_eq!(
                    found.map(|w| w.text).as_deref(),
                    Some(expected),
                    "{tier:?}: {path}"
                );
            }
        }
    }
}
