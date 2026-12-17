use super::*;

/// 普通活动仅在主页右栏主奖绿勾与下个奖励 < 500 GP 同帧成立时完成。
#[must_use]
pub fn is_main_reward_done(obs: &Observation) -> bool {
    candidate(obs).is_some()
}

fn candidate(obs: &Observation) -> Option<(u16, f32)> {
    if !obs.popup_buttons.is_empty() || obs.probes.unlabelled_popup_button
        || obs.probes.dialog_panel_on_black || obs.evidence_stale || obs.mostly_black || !obs.probes.weekly_main_reward_green_check {
        return None;
    }
    let merged = obs.merged_words();
    let Some(next_reward) = obs.words.iter().chain(&merged).find(|w| {
        (0.64..=0.71).contains(&w.x) && (0.39..=0.47).contains(&cy(w))
            && {
                let line = norm(&w.text);
                line.starts_with("距离下个奖励")
                    || (line.starts_with("距离下个奖助还差") && line.ends_with("点积分"))
            }
    }) else {
        return None;
    };
    let mut row: Vec<_> = obs.words.iter().filter(|w| {
        crate::perception::is_finite_word(w)
            && (0.715..=0.89).contains(&w.x)
            && (0.055..=0.102).contains(&(cy(w) - cy(next_reward)))
    }).collect();
    row.sort_by(|a, b| a.x.total_cmp(&b.x));
    let first = row.first()?;
    let last = row.last()?;
    if !(0.715..=0.751).contains(&first.x)
        || !(0.024..=0.057).contains(&(last.x + last.w - first.x))
        || !row.windows(2).all(|p| (-0.008..=0.021).contains(&(p[1].x - p[0].x - p[0].w))
            && (cy(p[0]) - cy(p[1])).abs() <= 0.018)
    { return None; }
    let text = row.iter().map(|w| w.text.as_str()).collect::<String>();
    Some((gp(&text)?, cy(first)))
}

fn gp(text: &str) -> Option<u16> {
    let compact: String = text.chars().map(crate::ocr_norm::normalize_char)
        .filter(|c| !c.is_whitespace()).map(|c| c.to_ascii_uppercase()).collect();
    let digits = compact.strip_suffix("GP")?;
    if digits.len() > 3 || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&n| n < 500)
}

#[derive(Default)]
pub(super) struct Review {
    pending: Option<(i32, u16)>,
    conflicts: u8,
}

impl WeeklyScenario {
    pub(super) fn review_reward(&mut self, obs: &Observation) -> BotAction {
        let Some((amount, _)) = candidate(obs) else { return BotAction::Wait(150) };
        let key = (self.slot_index, amount);
        if self.reward.pending == Some(key) {
            self.reward = Review::default();
            return self.retire_completed_event();
        }
        self.reward.pending = Some(key);
        BotAction::Wait(150)
    }
}

impl Review {
    pub(super) fn pending(&self) -> bool { self.pending.is_some() }

    pub(super) fn check(&mut self, obs: &Observation, slot: i32, fresh: bool,
        read: &mut dyn FnMut([f32; 4]) -> Option<String>) -> bool {
        let Some(key) = self.pending.take() else { return false };
        let Some((amount, y)) = candidate(obs).filter(|_| fresh) else { return false };
        // Include a leading thousands digit even if the detected word missed it.
        let line = read([0.722, y - 0.021, 0.806, y + 0.021]);
        if key == (slot, amount) && line.as_deref().is_some_and(|s| gp(s) == Some(amount)) {
            self.pending = Some(key);
            return false;
        }
        self.conflicts = self.conflicts.saturating_add(1);
        self.conflicts >= 3
    }
}
