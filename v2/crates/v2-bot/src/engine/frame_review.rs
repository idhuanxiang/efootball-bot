//! Same-frame OCR and pixel arbitration. Never transfer a crop to a later frame.
use super::*;

pub(super) struct ReviewRequest {
    pub(super) fresh_ocr: bool,
    pub(super) reuse_static: bool,
    pub(super) cue: Option<MatchWakeCue>,
    pub(super) prior_field: field_review::FieldReview,
    pub(super) review: Option<usize>,
}

impl BotEngine {
    /// The full pass has already missed a control. On Tiny, review just
    /// that crop with Small first. Never overwrite a conflicting numeric read.
    pub(crate) fn stud_line(vision: &mut Vision, crop: &v2_vision::Bgra<'_>) -> Option<crate::Word> {
        vision.review_tiny_line(crop).or_else(|| vision.recognize_text_line(crop).ok().flatten())
    }

    pub(super) fn review_observation(
        &mut self, frame: &Frame, vision: &mut Vision, mut obs: Observation, request: ReviewRequest,
    ) -> (Observation, bool) {
        let ReviewRequest { fresh_ocr, reuse_static, cue, prior_field, review } = request;
        let (focused_hub_slot, hub_focus_needs_retry) = (obs.focused_hub_slot, obs.hub_focus_needs_retry);
        let mut cacheable_menu = false;
        // Keep the full OCR for scene/popup recognition. Reread only missing
        // numeric fields from this exact frame, never on an external backend.
        if fresh_ocr
            && !obs.evidence_stale && !obs.mostly_black && !looks_like_own_gui(&obs)
        {
            let page = self.match_brain.classify_with_probes(&obs, &obs.probes);
            let expecting_payment = self.active.is_some_and(|i| self.scenarios[i].expects_free_payment());
            if (page == PageKind::PaymentConfirmDialog
                || (expecting_payment && obs.contains_joined("付款")))
                && matches!(self.active_scenario_id(), Some("intlstud" | "intlstudbuy"))
                && obs.contains_joined("付款")
            {
                let start = Instant::now();
                let mut amount = None;
                obs.probes.stud_transaction_focus =
                    crate::probes::recover_free_gp_focus(frame, &obs.words, |crop| {
                        let line = Self::stud_line(vision, crop);
                        // The first crop is always the isolated amount, never the balance.
                        amount.get_or_insert_with(|| match line.as_ref() {
                            Some(w) if w.text.trim() == "0" && (0.85..=1.0).contains(&w.score) => "0",
                            Some(w) if w.text.chars().any(|c| matches!(c, '1'..='9')) => "nonzero",
                            _ => "unclear",
                        });
                        line
                    });
                if amount.is_some() {
                    obs.probes.stud_amount_review = amount;
                    self.add_roi_ocr_cost(start.elapsed());
                }
            }
            if matches!(self.active_scenario_id(), Some("intlstud" | "intlstudbuy"))
                && crate::scenarios::stud::classify_stud(&obs) == crate::scenarios::stud::StudScreen::ContractDetail
                && crate::scenarios::stud::contract_player_is_gk(&obs).is_none()
            {
                use crate::match_numbers::Region;
                let region = Region { x0: 0.303, y0: 0.193, x1: 0.365, y1: 0.254 };
                if let Some(crop) = region.crop_line(frame) {
                    let start = Instant::now();
                    if let Some(word) = Self::stud_line(vision, &crop) {
                        obs = obs.with_additional_words([crate::Word { x: region.x0, y: region.y0,
                            w: region.x1-region.x0, h: region.y1-region.y0, ..word }]);
                    }
                    self.add_roi_ocr_cost(start.elapsed());
                }
            }
            if obs.probes.stud_skill_panel && self.active.is_some_and(|i| self.scenarios[i].expects_skill_receipt()) {
                let mut cost = None;
                let recovered = crate::scenarios::stud::recover_skill_ok(&obs, |region| {
                    let crop = region.crop_line(frame)?;
                    let start = Instant::now();
                    let word = Self::stud_line(vision, &crop);
                    cost = Some(start.elapsed());
                    word
                });
                if let Some(duration) = cost { self.add_roi_ocr_cost(duration); }
                if let Some(word) = recovered { obs = obs.with_additional_words([word]); }
            }
            if page == PageKind::ItemList && obs.probes.league_item_focus.is_none()
                && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
                && self.active.is_some_and(|i| self.scenarios[i].wants_league_exp_reread(&self.cfg))
                && crate::scenarios::classify_menu(&obs) == crate::scenarios::MenuScreen::ItemList
            {
                let start = Instant::now();
                let mut attempted = false;
                if let Some((row, in_use)) =
                    crate::probes::recover_league_exp_focus(frame, &obs.words, |crop, review| {
                        attempted = true;
                        if review { vision.review_tiny_line(crop) }
                        else { vision.recognize_text_line(crop).ok().flatten() }
                    })
                {
                    if let Some(in_use) = in_use {
                        obs.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row, in_use });
                        obs.probes.league_item_reread_row = Some(row);
                    } else {
                        obs.probes.league_item_directional_row = Some(row);
                    }
                }
                if attempted {
                    self.add_roi_ocr_cost(start.elapsed());
                }
            }
            let points = page == PageKind::PointsPage
                && obs.probes.league_points_focus.is_some()
                && crate::scenarios::classify_menu(&obs) == crate::scenarios::MenuScreen::PointsPage;
            cacheable_menu = (points || matches!(page, PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage))
                && !obs.yolo_timed_out
                && !obs.words.is_empty()
                && !obs.probes.unlabelled_popup_button
                && !obs.probes.dialog_panel_on_black;
            let start = Instant::now();
            let mut attempted = false;
            let recovered = crate::match_numbers::recover(frame, &obs, page, |crop| {
                attempted = true;
                vision.recognize_field(crop).ok()
            });
            if attempted {
                self.add_roi_ocr_cost(start.elapsed());
            }
            if !recovered.is_empty() {
                cacheable_menu = false;
                let mut augmented = obs.with_additional_words(recovered);
                // The reread must not change which page drives controller actions.
                if self.match_brain.classify_with_probes(&augmented, &obs.probes) == page {
                    self.last_words = augmented.words.clone();
                    // Reset caches for calls that inspect the complete enriched observation.
                    augmented.joined_normalized = Default::default();
                    augmented.joined_normalized_lower = Default::default();
                    obs = augmented;
                }
            }
        }
        // A replay title is tiny. Only a same-frame pairing of the title-bar
        // and replay-control pixels permits one read of the known title box.
        if fresh_ocr && cue == Some(MatchWakeCue::Replay) && !looks_like_own_gui(&obs) {
            let page = self.match_brain.classify_with_probes(&obs, &obs.probes);
            let start = Instant::now();
            let mut attempted = false;
            if let Some(word) = crate::match_transition_ocr::recover_replay_title(
                frame, &obs, page, |crop| {
                    attempted = true;
                    vision.recognize_field(crop).ok()
                },
            ) {
                let augmented = obs.with_additional_words([word]);
                let classified = self.match_brain.classify_with_probes(&augmented, &obs.probes);
                // Two exact replay titles are recognized by the normal classifier
                // as HasConfirm. No other page reassignment is allowed.
                if crate::match_brain::is_replay_cutscene(&augmented)
                    && (classified == page || classified == PageKind::HasConfirm)
                {
                    self.last_words = augmented.words.clone();
                    obs = augmented;
                }
            }
            if attempted {
                self.add_roi_ocr_cost(start.elapsed());
            }
        }
        PopupBrain::observe_buttons(&mut obs, frame);
        if fresh_ocr {
            self.review_cancel(&mut obs, frame, vision);
            self.review_league_inbox_ok(&mut obs, frame, vision);
        }

        // Weekly entry needs actual tile edges, not brightness inside a
        // neighboring poster. Keep the cached/shared probe intact for other
        // modes; both navigation and its input review see the weekly verdict.
        if self.active_scenario_id() == Some("intlweekly")
            && !obs.evidence_stale && !obs.mostly_black
            && obs.popup_buttons.is_empty() && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
            && crate::hub_tiles::is_real_match_hub(
                &obs,
                crate::scenarios::classify_menu(&obs) == crate::scenarios::MenuScreen::MatchHub,
            )
        {
            (obs.focused_hub_slot, obs.hub_focus_needs_retry) =
                crate::probes::weekly_hub_focus(frame, (focused_hub_slot, hub_focus_needs_retry));
        }

        // The active scenario can ask for one missing UI label. The full frame
        // must still agree on the page; popup/transition frames never use this scenario crop.
        if (fresh_ocr || reuse_static)
            && obs.popup_buttons.is_empty()
            && !obs.evidence_stale && !obs.mostly_black && !obs.probes.dialog_panel_on_black
            && !looks_like_own_gui(&obs)
        {
            if let Some(i) = self.active {
                if let Some(request) = self.scenarios[i].ui_ocr_request(&obs, &self.cfg) {
                    // Preserve on-demand rereads and don't carry augmented menu
                    // words forward as a reusable full-frame result.
                    cacheable_menu = false;
                    self.static_ocr_pixels = None;
                    let start = Instant::now();
                    let recovered = crate::ui_ocr::recover_with_vision(frame, &obs, request, vision);
                    self.add_roi_ocr_cost(start.elapsed());
                    let candidate = recovered.and_then(|word| {
                        let page = self.match_brain.classify_with_probes(&obs, &obs.probes);
                        self.field_review.accept(prior_field, request, page, &obs, &word, Instant::now())
                            .then_some((word, page))
                    });
                    if let Some((word, base_page)) = candidate {
                        let mut augmented = obs.with_additional_words([word]);
                        if self.match_brain.classify_with_probes(&augmented, &obs.probes) == base_page
                            && crate::scenarios::classify_menu(&augmented)
                                == crate::scenarios::classify_menu(&obs)
                            && self.scenarios[i].accepts_ui_ocr(&obs, &augmented)
                        {
                            if matches!(request, crate::ui_ocr::UiOcrRequest::LeagueGo) {
                                augmented.probes.league_go_match_focused =
                                    crate::probes::go_focused(frame, &augmented.words);
                            } else if matches!(request, crate::ui_ocr::UiOcrRequest::Difficulty(_, true)) {
                                augmented.probes.league_difficulty =
                                    crate::probes::recompute_league_difficulty(frame, &augmented.words);
                            } else if matches!(request, crate::ui_ocr::UiOcrRequest::Difficulty(_, false)) {
                                augmented.probes.weekly_difficulty_focus =
                                    crate::probes::recompute_weekly_difficulty_focus(frame, &augmented.words);
                            }
                            PopupBrain::observe_buttons(&mut augmented, frame);
                            self.last_words = augmented.words.clone();
                            obs = augmented;
                        }
                    }
                }
            }
        }
        if fresh_ocr && matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"))
            && !self.collection_guard && !looks_like_own_gui(&obs)
        {
            let mut duration = None;
            let mut read = |region: crate::match_numbers::Region| {
                if self.inference_pressure > 0 { return None; }
                let crop = region.crop_line(frame)?;
                let start = Instant::now();
                let result = vision.recognize_text_line(&crop).ok().flatten();
                let result = if result.as_ref().is_none_or(|w| w.score < 0.90) {
                    vision.review_tiny_line(&crop)
                } else { result };
                duration = Some(start.elapsed());
                result
            };
            obs.footer_caption = if self.active_scenario_id() == Some("intl")
                && crate::screen_predicates::standings_candidate(&obs)
                && !crate::screen_predicates::verified_league_postmatch_next(&obs)
                && !crate::screen_predicates::competing_footer(&obs)
                && !obs.yolo_timed_out && !obs.slow_frame_degraded
                && dialog_review::safe_navigation_frame_with_verified_footer(&obs, true)
            {
                // Exclude the controller glyph on the right. Never override raw words.
                read(crate::match_numbers::Region { x0: 0.86, x1: 0.921, y0: 0.906, y1: 0.96 })
                    .filter(|w| w.score >= 0.90 && w.text.trim() == "下一步").map(|_| "下一步")
            } else {
                crate::visual_signals::read_footer(&obs, read)
            };
            if let Some(cost) = duration { self.add_roi_ocr_cost(cost); }
        }
        if let Some(i) = review {
            let start = Instant::now();
            self.scenarios[i].review_frame(&obs, fresh_ocr, &mut |[x0, y0, x1, y1]| {
                let crop = crate::match_numbers::Region { x0, y0, x1, y1 }.crop_line(frame)?;
                vision.review_tiny_line(&crop)
                    .or_else(|| vision.recognize_text_line(&crop).ok().flatten())
                    .map(|w| w.text)
            });
            self.add_roi_ocr_cost(start.elapsed());
        }
        (obs, cacheable_menu)
    }
}
