use super::*;

impl StudScenario {
    pub(super) fn buy_go_contract(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            // Never approve a player selected before this run. Back out and reselect.
            StudScreen::PaymentConfirm if !obs.evidence_stale && !obs.mostly_black
                && obs.probes.has_pixels && obs.probes.stud_transaction_focus.is_some()
                && self.transaction_sent_at.is_none() => BotAction::Back.with_wait(800),
            // Exit a verified prior receipt/detail on restart without counting it.
            StudScreen::AcquiredPopup if verified_player_receipt(obs) => BotAction::Confirm,
            StudScreen::PostAcquireDetail => BotAction::Confirm,
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions
            | StudScreen::SquadList | StudScreen::MyTeamHome
            | StudScreen::SortPopup | StudScreen::ContractDetail
            | StudScreen::ActionMenu | StudScreen::Filter
            | StudScreen::PositionFilter | StudScreen::TrainingFilter
            | StudScreen::RatingFilter | StudScreen::SkillTraining => BotAction::Back,
            StudScreen::ContractHome => {
                self.phase = Phase::BuyGoNormal;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(300)
            }
            StudScreen::MainMenu => self.step_main_menu(obs, "合约"),
            StudScreen::Unknown if Self::is_other_module_menu(obs) => {
                BotAction::Back.with_wait(1200)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn verified_navigation_frame(obs: &Observation) -> bool {
        !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
            && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
            && !obs.probes.corner_loading_verified
            && !obs.popup_buttons.iter().any(|b| (0.24..0.83).contains(&b.center_y))
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && !crate::engine::popup_safety::navigation_spend_prompt(obs)
            && !obs.contains_any(&[
                "付款确认", "付款", "支付", "购买", "是否购买", "消耗", "花费", "扣除",
                "签约", "解约", "出售", "删除", "放弃", "取消", "抽取",
                "执行训练课", "选择要使用的物品", "使用GP", "使用金币",
            ])
    }

    pub(super) fn step_main_menu(&mut self, obs: &Observation, target: &str) -> BotAction {
        if !Self::verified_navigation_frame(obs) {
            self.review_reason = Some("主菜单画面未就绪或存在遮挡，等待复核");
            return BotAction::Wait(350);
        }
        // A conflicting pair of outlines is not proof of progress.
        if obs.probes.stud_focus_conflict
            || (obs.probes.stud_top_focus_verified && obs.probes.stud_main_focus_x.is_some())
        {
            self.review_reason = Some("主菜单同时检测到顶部和底部焦点边框，等待重读");
            return BotAction::Wait(350);
        }
        if let Some(focus_x) = obs.probes.stud_main_focus_x.filter(|x| x.is_finite()) {
            self.main_menu_down_armed = false;
            self.main_menu_down_probes = 0;
            self.main_menu_down_settled = false;
            let mut action = Self::stud_main_menu_action(obs, target);
            // Recover only from a verified bottom focus on an unreadable
            // card. Use the same visible left anchor as the match modes.
            // No queued input survives a change of page or a focus conflict.
            if matches!(action, BotAction::Wait(_)) && self.main_menu_scan_left > 0
                && crate::match_brain::has_main_menu_top_bar(obs)
                && crate::hub_tiles::main_menu_match_offset(obs) == Some(0)
                && crate::hub_tiles::main_menu_tile_offset(obs, target).is_none()
                && focus_x > 0.30
                && !obs.words.iter().any(|w| (cx(w) - focus_x).abs() < 0.075
                    && crate::probes::stud_main_label_rank(w, &obs.words, |y| obs.probes.client_y(y)).is_some())
            {
                self.main_menu_scan_left -= 1;
                action = BotAction::DpadLeft.with_wait(350);
            }
            self.review_reason = matches!(action, BotAction::Wait(_))
                .then_some("主菜单底部焦点标签未命中，等待重读");
            return action;
        }
        if obs.probes.stud_top_focus_verified && !self.main_menu_down_armed {
            self.main_menu_down_armed = true;
            self.main_menu_down_probes = 3;
            self.main_menu_down_settled = false;
            self.review_reason = None;
            return BotAction::DpadDown.with_wait(350);
        }
        if self.main_menu_down_probes > 0 {
            if !self.main_menu_down_settled {
                self.main_menu_down_settled = true;
                self.review_reason = Some("主菜单下移后暂未见底栏焦点，等待复核");
                return BotAction::Wait(350);
            }
            self.main_menu_down_probes -= 1;
            self.main_menu_down_settled = false;
            self.review_reason = Some("主菜单下移后暂未见底栏焦点，继续单步下移复核");
            return BotAction::DpadDown.with_wait(350);
        }
        self.review_reason = Some(if self.main_menu_down_armed {
            "主菜单下移复核次数已用完，等待真实焦点变化"
        } else {
            "主菜单未核实当前焦点边框，等待重读"
        });
        BotAction::Wait(350)
    }

    /// Main menu navigation is closed-loop: every move must be derived from
    /// the current outlined bottom card or a verified white top-tab pill.
    pub(super) fn stud_main_menu_action(obs: &Observation, target: &str) -> BotAction {
        if !Self::verified_navigation_frame(obs) { return BotAction::Wait(350); }
        if obs.probes.stud_top_focus_verified {
            return if obs.probes.stud_main_focus_x.is_none() {
                BotAction::DpadDown.with_wait(350)
            } else { BotAction::Wait(350) };
        }
        let Some(x) = obs.probes.stud_main_focus_x.filter(|x| x.is_finite()) else {
            return BotAction::Wait(350);
        };
        let labels = crate::probes::STUD_MAIN_LABELS;
        let Some(target_rank) = labels.iter().position(|label| *label == target) else {
            return BotAction::Wait(350);
        };
        // Prefer the visible target over canonical ordering. A title elsewhere
        // guides a direction only. A requires one title on the current focus.
        let mut focused = None;
        let mut visible = None;
        for w in &obs.words {
            let Some(rank) = crate::probes::stud_main_label_rank(w, &obs.words, |y| obs.probes.client_y(y))
                else { continue; };
            if rank == target_rank {
                if visible.is_some_and(|prev: f32| (cx(w) - prev).abs() > 0.025) { return BotAction::Wait(350); }
                visible = Some(cx(w));
            }
            if (cx(w) - x).abs() <= 0.065 {
                if focused.is_some_and(|prev| prev != rank) { return BotAction::Wait(350); }
                focused = Some(rank);
            }
        }
        if let Some(tx) = visible {
            if tx < x - 0.09 { return BotAction::DpadLeft.with_wait(350); }
            if tx > x + 0.09 { return BotAction::DpadRight.with_wait(350); }
            return if focused == Some(target_rank) { BotAction::Confirm.with_wait(1800) }
                else { BotAction::Wait(350) };
        }
        let Some(rank) = focused else { return BotAction::Wait(350); };
        match rank.cmp(&target_rank) {
            std::cmp::Ordering::Less => BotAction::DpadRight.with_wait(350),
            std::cmp::Ordering::Greater => BotAction::DpadLeft.with_wait(350),
            std::cmp::Ordering::Equal => BotAction::Wait(350),
        }
    }

    /// Recognize the actual focused card by both its X and Y rectangle.
    /// In particular, a Normal Manager directly under Normal Players must
    /// never send A merely because the X coordinates match.
    pub(super) fn enter_submenu_tile(screen: StudScreen, obs: &Observation, target: &str) -> BotAction {
        if !Self::verified_navigation_frame(obs) { return BotAction::Wait(350); }
        let (Some(x), Some(y)) = (obs.probes.stud_submenu_focus_x.filter(|x| x.is_finite()),
            obs.probes.stud_submenu_focus_y.filter(|y| y.is_finite())) else { return BotAction::Wait(350); };
        let labels: &[(&str, usize)] = match screen {
            StudScreen::ContractHome => &[("特殊球员名单", 0), ("组合包", 1), ("可自定义物品", 2),
                ("普通球员", 3), ("普通主教练", 3)],
            StudScreen::MyTeamHome => &[("比赛计划", 0), ("球员", 1), ("球衣", 2), ("自定义球场", 2)],
            _ => return BotAction::Wait(350),
        };
        let Some((_, target_rank)) = labels.iter().find(|(label, _)| *label == target) else {
            return BotAction::Wait(350);
        };
        let half_height = if (y - 0.522).abs() < 0.04 { 0.35 } else { 0.16 };
        let focused: Vec<(&str, usize)> = obs.words.iter().filter_map(|word| {
            let (wx, wy) = (cx(word), obs.probes.client_y(cy(word)));
            if !(0.24..=0.87).contains(&wy) || (wx - x).abs() > 0.145
                || (wy - y).abs() > half_height { return None; }
            let normalized = crate::ocr_norm::normalize_text(&word.text);
            labels.iter().copied().find(|(label, _)| *label == normalized).or_else(||
                (screen == StudScreen::MyTeamHome && normalized == "球场").then_some(("自定义球场", 2)))
        }).collect();
        let Some(&(label, rank)) = focused.first() else {
            // If an unknown seasonal card or single-char OCR miss is currently
            // outlined, allow bounded directional stepping toward an unambiguous
            // visible target label. Never emit Confirm without a verified label
            // and matching Y rectangle on the focused card itself.
            let target_xs: Vec<f32> = obs.words.iter().filter_map(|word| {
                let (wx, wy) = (cx(word), obs.probes.client_y(cy(word)));
                if !(0.24..=0.87).contains(&wy) { return None; }
                (crate::ocr_norm::normalize_text(&word.text) == target).then_some(wx)
            }).collect();
            if let Some(&first_x) = target_xs.first() {
                if target_xs.iter().all(|&tx| (tx - first_x).abs() <= 0.15) {
                    if first_x - x > 0.16 {
                        return BotAction::DpadRight.with_wait(350);
                    }
                    if x - first_x > 0.16 {
                        return BotAction::DpadLeft.with_wait(350);
                    }
                }
            }
            return BotAction::Wait(350);
        };
        if focused.iter().any(|&other| other != (label, rank)) { return BotAction::Wait(350); }
        if label == target {
            // Confirm only the actual upper Normal Players half-card or
            // the actual full-height Players card; reject conflicting Y.
            let correct_y = if screen == StudScreen::ContractHome {
                (0.30..=0.39).contains(&y)
            } else { (0.48..=0.56).contains(&y) };
            return if correct_y { BotAction::Confirm.with_wait(1600) } else { BotAction::Wait(350) };
        }
        match rank.cmp(target_rank) {
            std::cmp::Ordering::Less => BotAction::DpadRight.with_wait(350),
            std::cmp::Ordering::Greater => BotAction::DpadLeft.with_wait(350),
            std::cmp::Ordering::Equal if label == "普通主教练" && (0.66..=0.74).contains(&y)
                => BotAction::DpadUp.with_wait(350),
            _ => BotAction::Wait(350),
        }
    }

    pub(super) fn buy_go_normal(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(300)
            }
            StudScreen::ContractHome => {
                let action = Self::enter_submenu_tile(screen, obs, "普通球员");
                if matches!(action, BotAction::Wait(_)) {
                    self.review_reason = Some(if obs.probes.stud_submenu_focus_x.is_none() || obs.probes.stud_submenu_focus_y.is_none() {
                        "子菜单未核实当前卡片焦点边框"
                    } else {
                        "子菜单焦点卡片标题未命中目标列表"
                    });
                }
                action
            }
            StudScreen::MainMenu => {
                self.phase = Phase::BuyGoContract;
                BotAction::Wait(200)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_sort_open(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SortPopup => {
                self.sort_skipped = false;
                self.phase = Phase::BuySortNavigate;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                let check_skip = !self.force_sort;
                self.force_sort = true;
                if check_skip && contract_list_already_free_sorted(obs) {
                    self.sort_skipped = true;
                    self.phase = Phase::BuyPick;
                    return self.buy_pick(screen);
                }
                self.sort_skipped = false;
                self.phase = Phase::BuySortNavigate;
                BotAction::PressX
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_sort_navigate(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(700)
            }
            StudScreen::SortPopup => {
                self.sort_flips = 0;
                self.sort_price_moves = 0;
                self.seq.push_n(BotAction::DpadUp, 9);
                self.seq.push_n(BotAction::DpadDown, 3);
                self.phase = Phase::BuySortConfirm;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_sort_confirm(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                // The sort dialog cannot be considered verified merely
                // because it disappeared (e.g. a dropped A or user B).
                self.force_sort = true;
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(300)
            }
            StudScreen::SortPopup if !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels => {
                if !obs.probes.stud_sort_price_focused {
                    if self.sort_price_moves >= 4 {
                        return self.abort("无法核实价格排序行焦点，已停止避免选错球员");
                    }
                    self.sort_price_moves += 1;
                    return BotAction::DpadDown.with_wait(350);
                }
                match sort_arrow_up(obs) {
                    Some(false) if self.sort_flips < 2 => {
                        self.sort_flips += 1;
                        BotAction::PressY
                    }
                    Some(false) => self.abort("价格排序仍为降序，已停止避免选错球员"),
                    Some(true) => {
                        self.sort_close_frames = 0;
                        self.phase = Phase::BuySortClose;
                        BotAction::Confirm
                    }
                    None => BotAction::Wait(350),
                }
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_sort_close(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.sort_skipped = false;
                self.phase = Phase::BuyPick;
                if self.sort_close_frames == 0 {
                    BotAction::Wait(400)
                } else {
                    self.buy_pick(screen)
                }
            }
            // A was issued on the verified price row. An animated close may
            // leave the same popup visible after B. Never toggle it again or
            // send a second B which could land on the player list.
            StudScreen::SortPopup if self.sort_close_frames >= 9 => {
                self.abort("价格排序弹窗未关闭，已停止，避免重复排序或误选球员")
            }
            StudScreen::SortPopup => {
                self.sort_close_frames += 1;
                if self.sort_close_frames == 1 { BotAction::Back } else { BotAction::Wait(250) }
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_pick(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SortPopup => self.abort("选卡期间排序窗口重新打开，已停止，请核对排序"),
            StudScreen::ContractHome => {
                self.phase = Phase::BuyGoNormal;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                if !self.prepare_next_purchase() {
                    return self.buy_finish();
                }
                // 归顶（2 次上足以确保回到首行，避免盲按 9 次触发静态菜单误判）→ 第 1 张（门将）/ 下 1 格第 2 张（非门将）→ A。
                // A mismatched position only authorizes a retry of the same slot.
                self.seq.push_n(BotAction::DpadUp, 2);
                if !self.buying_gk { self.seq.push(BotAction::DpadDown); }
                self.seq.push(BotAction::Confirm);
                self.category_review_since = None;
                self.acquired_counted = false;
                self.begin_card();
                self.phase = Phase::BuyDetail;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_detail(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ContractDetail => {
                if obs.probes.dialog_panel_on_black || obs.contains_joined("取消") {
                    return BotAction::Wait(180);
                }
                match contract_player_is_gk(obs) {
                    Some(actual_gk) if actual_gk == self.buying_gk => {
                        self.category_review_since = None;
                        self.phase = Phase::BuyPayment;
                        self.transaction_review_since.get_or_insert_with(Instant::now);
                        BotAction::Confirm
                    }
                    Some(_) => {
                        // If we skipped sorting on the fast path, fall back to
                        // an explicit price sort before retrying selection.
                        if self.sort_skipped {
                            self.sort_skipped = false;
                            self.force_sort = true;
                            self.phase = Phase::BuySortOpen;
                            self.category_review_since = None;
                            return BotAction::Back.with_wait(600);
                        }
                        // Equal-priced cards can reorder or a move can be missed.
                        // Back out before opening a payment dialog.
                        if self.wrong_candidates >= 4 {
                            return self.abort("连续候选球员实际位置与目标不符，请核对价格排序");
                        }
                        self.wrong_candidates += 1;
                        self.phase = Phase::BuyPick;
                        self.category_review_since = None;
                        BotAction::Back.with_wait(600)
                    }
                    None => {
                        if self.category_review_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(12) {
                            return self.abort("未能核实球员实际位置，已停止避免签错球员");
                        }
                        BotAction::Wait(350)
                    }
                }
            }
            StudScreen::PaymentConfirm => {
                // An unexpected payment dialog did not originate from a
                // verified category in this attempt. Never submit it.
                if !obs.evidence_stale && !obs.mostly_black && obs.probes.stud_transaction_focus.is_some() {
                    self.phase = Phase::BuyGoContract;
                    BotAction::Back.with_wait(600)
                } else { BotAction::Wait(350) }
            }
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuyAfterList;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_payment(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            StudScreen::ContractDetail => {
                // A fading detail page still contains the sign footer behind the dialog.
                if !obs.probes.dialog_panel_on_black && !obs.contains_joined("取消")
                    && self.transaction_review_since.is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
                    self.phase = Phase::BuyDetail;
                }
                BotAction::Wait(300)
            }
            StudScreen::PaymentConfirm => {
                self.verify_transaction(obs, Phase::BuyAcquired)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_acquired(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::PaymentConfirm => self.await_transaction_receipt(),
            // A frame showing the old list/detail after a debit does not prove
            // that signing failed. Never automatically start another purchase.
            StudScreen::ContractDetail | StudScreen::ContractPlayerList
                if self.transaction_sent_at.is_some() => self.await_transaction_receipt(),
            StudScreen::ContractDetail => {
                self.phase = Phase::BuyDetail;
                BotAction::Wait(300)
            }
            StudScreen::PostAcquireDetail => {
                if obs.probes.loading_veto(true) {
                    return self.await_transaction_receipt();
                }
                if self.transaction_sent_at.is_some() {
                    // The distinctive signed-player next footer can confirm a
                    // missed receipt, but a partially read detail cannot.
                    if !verified_post_acquire_footer(obs) {
                        return self.await_transaction_receipt();
                    }
                    self.transaction_sent_at = None;
                    self.count_acquired_once();
                    if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
                }
                self.phase = Phase::BuyPostAcquire;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuyAfterList;
                BotAction::Wait(300)
            }
            StudScreen::AcquiredPopup => {
                if !verified_player_receipt(obs) {
                    return self.await_transaction_receipt();
                }
                if self.transaction_sent_at.take().is_some() {
                    self.count_acquired_once();
                    if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
                }
                self.transaction_review_since = None;
                self.phase = Phase::BuyPostAcquire;
                BotAction::Confirm
            }
            _ if self.transaction_sent_at.is_some() => self.await_transaction_receipt(),
            _ => self.wait(),
        }
    }

    pub(super) fn count_acquired_once(&mut self) {
        if !self.acquired_counted {
            self.acquired_counted = true;
            self.wrong_candidates = 0;
            if self.buying_gk { self.gk_left -= 1; } else { self.outfield_left -= 1; }
        }
    }

    pub(super) fn buy_post_acquire(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuyAfterList;
                BotAction::Wait(300)
            }
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            StudScreen::PostAcquireDetail => {
                self.phase = Phase::BuyAfterList;
                BotAction::Confirm
            }
            _ => self.wait(),
        }
    }

    pub(super) fn buy_after_list(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractHome => {
                self.phase = Phase::BuyGoNormal;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                if !self.prepare_next_purchase() {
                    return self.buy_finish();
                }
                self.phase = Phase::BuyPick;
                BotAction::Wait(600)
            }
            StudScreen::PostAcquireDetail => {
                self.phase = Phase::BuyPostAcquire;
                BotAction::Wait(300)
            }
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    // ---- 培训分支 ----

}
