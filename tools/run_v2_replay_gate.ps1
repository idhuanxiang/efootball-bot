param(
    [switch]$SelfTest,
    [ValidateSet('all', 'bot', 'host')]
    [string]$Scope = 'all'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'v2/Cargo.toml'
function Assert-ReplayResults {
    param(
        [string[]]$OutputLines,
        [string[]]$ExpectedTests,
        [string[]]$ExpectedIgnored = @()
    )
    $expected = @($ExpectedTests) + @($ExpectedIgnored)
    foreach ($name in $expected) {
        if (@($expected | Where-Object { $_ -ceq $name }).Count -ne 1) {
            throw "Duplicate replay manifest entry: $name"
        }
    }
    $actual = @(
        foreach ($line in $OutputLines) {
            if ($line -cmatch '^test (?<name>[\w:]+) \.\.\. (?<status>ok|FAILED|ignored(?:,.*)?)\s*$') {
                [PSCustomObject]@{ Name = $Matches.name; Status = $Matches.status }
            }
        }
    )
    $disagreement = @(
        foreach ($name in $expected) {
            $rows = @($actual | Where-Object { $_.Name -ceq $name })
            $required = $ExpectedTests -ccontains $name
            if ($rows.Count -ne 1 -or ($required -and $rows[0].Status -cne 'ok') -or
                (-not $required -and $rows[0].Status -cnotmatch '^ignored(?:,.*)?$')) {
                $name
            }
        }
        foreach ($row in $actual) {
            if ($expected -cnotcontains $row.Name) { "unexpected: $($row.Name)" }
        }
    )
    if ($disagreement.Count -ne 0) {
        throw "Offline replay manifest disagreement (missing, skipped, duplicate, unexpected): $($disagreement -join ', ')"
    }
}

function Invoke-ReplaySuite {
    param(
        [string[]]$CargoArgs,
        [string[]]$ExpectedTests,
        [string[]]$ExpectedIgnored = @()
    )
    # A libtest exit of 0 does not prove that each exact test ran. Check the
    # complete per-binary manifest, including the explicit private exclusions.
    $output = @()
    & cargo @CargoArgs |
        Tee-Object -Variable output |
        ForEach-Object { Write-Host $_ }
    $testExit = $LASTEXITCODE
    if ($testExit -ne 0) { exit $testExit }
    Assert-ReplayResults -OutputLines $output -ExpectedTests $ExpectedTests -ExpectedIgnored $ExpectedIgnored
}

if ($SelfTest) {
    $pass = @('test module::case ... ok', 'test private ... ignored')
    Assert-ReplayResults -OutputLines $pass -ExpectedTests @('module::case') -ExpectedIgnored @('private')
    $badCases = @(
        ,@('test private ... ignored')
        ,@('test renamed ... ok', 'test private ... ignored')
        ,@('test module::case ... ignored', 'test private ... ignored')
        ,@('test module::case ... ok', 'test module::case ... ignored', 'test private ... ignored')
        ,@('test module::case ... ok', 'test private ... ignored', 'test extra ... ok')
        ,@('test module::case ... ok', 'test private ... ok')
    )
    foreach ($case in $badCases) {
        $failed = $false
        try { Assert-ReplayResults -OutputLines $case -ExpectedTests @('module::case') -ExpectedIgnored @('private') }
        catch { $failed = $true }
        if (-not $failed) { throw "Replay manifest checker accepted invalid results: $($case -join '; ')" }
    }
    $duplicateFailed = $false
    try { Assert-ReplayResults -OutputLines @('test module::case ... ok') -ExpectedTests @('module::case','module::case') }
    catch { $duplicateFailed = $true }
    if (-not $duplicateFailed) { throw 'Replay manifest checker accepted duplicate required entries' }
    Write-Host 'Replay manifest self-test: valid result + 7 failure modes passed'
    return
}

if ($Scope -in @('all', 'bot')) {
# Pre-compile all v2-bot test binaries once in parallel before running manifests.
& cargo test --no-run --locked --manifest-path $manifest -p v2-bot --lib --tests
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$expectedLibReplays = @(
    'engine::dialog_review::tests::release_replay_493_late_body_and_stale_frames_keep_press_budget',
    'engine::dialog_review::tests::release_replay_493_unknown_blocked_page_cannot_renew_or_recover',
    'engine::dialog_review::tests::release_replay_493_campaign_ignores_background_and_verifies_next_reward',
    'engine::dialog_review::tests::release_replay_480_short_notice_chain_and_rejected_input',
    'engine::dialog_review::tests::release_replay_480_unknown_footer_needs_fresh_safe_caption',
    'engine::input_review::release_replay_480_cadence_is_route_local_and_backs_off',
    'engine::loop_watch::release_replay_480_three_tile_shuttle_requires_real_reversals',
    'popup_brain::tests::release_replay_reward_labels_are_not_clocks_or_invalid_confidences',
    'popup_brain::tests::release_replay_challenge_failure_owns_single_ok_over_background',
    'popup_brain::tests::release_replay_challenge_season_end_requires_current_safe_single_ok',
    'popup_brain::tests::release_replay_460_notice_rejection_preserves_budget_and_deadline',
    'popup_brain::tests::release_replay_470_season_end_is_not_the_home_tile',
    'visual_signals::tests::release_replay_470_caption_overrides_class_and_never_authorizes_input',
    'engine::dialog_review::tests::release_replay_stud_league_challenge_receipts_are_navigation_only',
    'engine::dialog_review::tests::release_replay_queue_needs_the_same_destination_after_rebind',
    'engine::queue_return::loader_handoff_tests::release_replay_verified_loader_breaks_destination_confirmation_for_four_modules',
    'engine::queue_return::loader_handoff_tests::release_replay_verified_loader_blocks_queue_return_actions_without_spending_budget',
    'engine::queue_return::loader_handoff_tests::release_replay_four_module_ordered_handoffs_reject_stale_or_sensitive_frames',
    'engine::queue_return::loader_handoff_tests::release_replay_four_module_queue_handoff_real_frames',
    'engine::queue_return::loader_handoff_tests::release_replay_queue_return_timeout_faults_and_never_reenters',
    'engine::queue_return::loader_handoff_tests::release_replay_queue_handoff_requires_valid_window_identity',
    'engine::queue_return::loader_handoff_tests::release_replay_queue_handoff_rejects_contract_subpage_and_sensitive_main_menu',
    'engine::decision::diagnostic_reason_tests::release_replay_structural_non_reconnect_modal_never_traps_forever',
    'engine::decision::diagnostic_reason_tests::release_replay_modal_escape_never_blind_confirms_on_pixel_frame',
    'engine::decision::diagnostic_reason_tests::release_replay_reconnect_structural_flicker_budget_stays_bounded',
    'engine::decision::diagnostic_reason_tests::release_replay_fulltime_guards_all_three_modules_with_or_without_next_word',
    'engine::dialog_review::tests::release_replay_six_layer_submenu_allows_one_retry_and_still_caps',
    'scenarios::stud::other_module_nav::tests::release_replay_stud_reverse_navigation_real_frames',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_forward_navigation_both_tiers',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_same_top_focus_never_refills_down_budget',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_pause_resume_rearms_top_focus_budget',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_navigation_blocks_purchase_overlay_without_buttons',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_dual_focus_conflict_waits_without_spending_budget',
    'popup_brain::tests::release_replay_same_layout_reward_changes_require_fresh_reads_and_keep_budget',
    'engine::dialog_review::tests::release_replay_handoff_handles_late_league_notice_without_spending',
    'engine::static_menu::release_replay_heavy_repaints_preserve_post_input_priority',
    'scenarios::weekly::tests::release_replay_team_notice_single_ok_is_not_team_choice',
    'scenarios::weekly::tests::release_replay_weekly_workshop_exit_is_only_entry_navigation',
    'engine::detection::release_replay_yolo_recovery_needs_real_detection_after_reload',
    'scenarios::my_league::league_difficulty_route_tests::release_replay_key_difficulty_uses_visible_names_and_checks_footer',
    'engine::dialog_review::tests::release_replay_missing_heading_keeps_original_retry_budget',
    'engine::dialog_review::tests::release_replay_late_title_does_not_reset_ok_cooldown',
    'scenarios::my_league::league_difficulty_route_tests::release_replay_key_difficulty_rechecks_missing_superstar_without_legend',
    'scenarios::my_league::league_difficulty_route_tests::release_replay_stadium_after_difficulty_accepts_small_pitch_with_verified_titles_and_footer',
    'engine::dialog_review::tests::release_replay_two_untitled_receipts_require_distinct_verified_buttons',
    'scenarios::my_league::points_entry_tests::release_replay_points_dropout_after_move_never_confirms_twice',
    'scenarios::weekly::tests::release_replay_weekly_reward_conflict_never_retires',
    'engine::visual_policy::tests::release_replay_priority_and_pressure_never_delay_review',
    'scenarios::my_league::points_entry_tests::release_replay_item_aim_interrupted_scroll_does_not_retry_on_weak_evidence',
    'engine::recovery::tests::release_replay_rebind_rejects_old_evidence_in_every_scenario',
    'engine::tests::release_replay_real_frames_match_uncached_decisions',
    'engine::tests::release_replay_background_parking_enable_hot_applies_without_changing_active_mode_or_interval',
    'engine::tests::release_replay_ladder_rating_layout_not_change_wording_owns_page_and_input',
    'engine::tests::release_replay_ladder_rating_layout_rejects_unverified_and_sensitive_controls',
    'engine::tests::release_replay_ladder_rating_fading_panel_waits_for_the_same_bright_ok',
    'engine::tests::release_replay_failed_navigation_read_retries_without_full_interval',
    'engine::tests::release_replay_evidence_reports_soft_yolo_timeout_as_unavailable',
    'engine::dialog_review::tests::release_replay_league_unrelated_list_recovery_without_yolo',
    'engine::dialog_review::tests::release_replay_league_residual_skill_chooser_never_moves_or_confirms',
    'engine::dialog_review::tests::release_replay_ladder_off_route_list_and_chooser_recovery',
    'engine::dialog_review::tests::release_replay_p0_activity_inbox_preempts_residual_background',
    'engine::dialog_review::tests::release_replay_p0_activity_inbox_retains_cooldown_and_rejects_sensitive',
    'engine::dialog_review::tests::release_replay_p0_submenu_success_starts_a_new_cycle',
    'engine::dialog_review::tests::release_replay_p0_submenu_alternating_unresolved_pages_are_bounded',
    'engine::dialog_review::tests::release_replay_p0_submenu_uncertain_departures_preserve_same_page_budget',
    'engine::dialog_review::tests::release_replay_p0_submenu_confirmed_ab_reentry_still_bounded',
    'engine::dialog_review::tests::release_replay_p0_submenu_pause_preserves_budget_and_task_switch_resets',
    'engine::dialog_review::tests::release_replay_p0_stud_idle_activity_points_and_inbox_hold_same_receipt',
    'engine::dialog_review::tests::release_replay_p0_league_inbox_center_panel_receipt',
    'engine::dialog_review::tests::release_replay_p0_submenu_real_league_home_destination_both_ocr_tiers',
    'engine::dialog_review::tests::release_replay_p0_inbox_dim_background_is_not_transaction_authority',
    'scenarios::stud::is_at_menu_tests::release_replay_p0_stud_points_are_not_a_player_acquisition',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_purchase_split_next_is_owned_and_advances_without_generic_footer',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_training_rejoins_filtered_list_and_dispatches_x_from_player_detail',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_training_missing_capacity_header_keeps_list_and_quota',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_training_list_fallback_rejects_overlay_detail_or_incomplete_frame',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_training_detail_footer_alone_is_not_ready',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_training_filter_done_needs_current_focus_before_confirm',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_training_ignored_x_is_bounded',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_purchase_receipt_detail_list_chain_counts_once',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_skill_card_shortage_stops_without_input_or_completion',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_noisy_gp_amount_needs_an_independent_zero',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_public_transactions_require_intent_and_current_focus',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_transactions_do_not_retry_consume_or_count_ambiguous_results',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_prior_receipts_and_oscillating_focus_do_not_count',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_blocked_amounts_do_not_submit',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_focus_budget_and_receipt_timeout_are_separate',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_last_token_does_not_hide_pending_result',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_twenty_buys_then_twenty_skills_one_session',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_fifty_buys_then_fifty_skills_one_session',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_delivery_and_pause_never_repeat_possible_debit',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_closing_an_overlay_is_bounded_and_idempotent',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_missing_ok_review_only_for_weak_green_panel',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_wrong_position_and_sort_focus_never_authorize_payment',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_journal_blocks_prior_pending_and_restores_confirmed_quota',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_journal_unwritable_or_unknown_account_blocks_confirmation',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_partial_list_exhaustion_retains_confirmed_quota',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_pause_invalidates_pre_submit_player_identity',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_completion_survives_queue_handoff_crash',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_fifty_buys_and_skills_durable_journal_counts_every_receipt',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_first_frame_config_must_match_reviewed_start',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_paused_single_step_never_consumes_and_resume_reselects',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_account_change_after_initialization_stops_before_navigation',
    'scenarios::ai_ladder::tests::release_replay_ladder_promotion_failure_is_not_a_goal_or_repeated_approval',
    'scenarios::ai_ladder::tests::release_replay_ladder_late_promotion_receipt_is_bounded',
    'scenarios::ai_ladder::tests::release_replay_ladder_late_promotion_rejects_unverified_receipts',
    'scenarios::ai_ladder::tests::release_replay_ladder_opponent_preview_does_not_reenter_the_residual_guide',
    'engine::tests::release_replay_stud_unmodified_public_transaction_frames_use_real_ocr',
    'engine::tests::release_replay_dialog_never_confirms_old_focus_or_repeats_while_waiting',
    'engine::dialog_review::tests::release_replay_ordinary_popup_survives_ocr_dropout_and_slow_black_transition',
    'engine::input_review::release_replay_delayed_difficulty_input_waits_for_target_but_has_a_deadline',
    'engine::input_review::tests::release_replay_fresh_modal_interrupts_focus_wait_without_authorizing_input',
    'engine::dialog_review::tests::release_replay_unread_sibling_on_first_frame_has_a_deadline',
    'engine::loop_watch::tests::release_replay_three_page_cycle_requires_inputs_fresh_return_and_same_route_to_stop',
    'engine::dialog_review::tests::release_replay_dialog_refresh_distinguishes_frozen_and_animated_frames',
    'engine::tests::release_replay_settlement_is_recorded_once',
    'scenarios::weekly::tests::release_replay_weekly_setup_waits_for_the_activity_list',
    'scenarios::weekly::tests::release_replay_weekly_home_ok_preempts_background_back',
    'scenarios::weekly::tests::release_replay_delayed_and_consecutive_notices',
    'engine::dialog_review::tests::release_replay_unknown_footer_retries_then_relocates_and_stops',
    'engine::dialog_review::tests::release_replay_league_exp_footer_ignores_false_left_spinner_and_late_first_read',
    'engine::dialog_review::tests::release_replay_league_standings_footer_weak_hint_not_loading',
    'engine::dialog_review::tests::release_replay_league_campaign_to_standings_preserves_bounded_footer',
    'engine::dialog_review::tests::release_replay_league_matchday_and_overview_structural_routing',
    'probes::tests::release_replay_loading_ring_separates_weak_decorations_and_real_spinner',
    'page_lite::tests::release_replay_loading_evidence_rich_background_cannot_override_real_loader',
    'engine::dialog_review::tests::release_replay_campaign_weak_corner_alternation_does_not_block_verified_receipts',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_training_post_acquire_weak_corner_preserves_cooldown',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_loading_over_receipt_does_not_credit_pending_purchase',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_low_resolution_footer_is_navigation_only',
    'popup_brain::tests::release_replay_league_points_persistent_ok_rechecks_with_a_finite_budget',
    'popup_brain::tests::release_replay_notice_budget_survives_missing_title_and_blocks_transactions',
    'engine::dialog_review::tests::release_replay_stud_tasks_skip_shared_dialog_and_receipt_recovery',
    'scenarios::my_league::points_entry_tests::release_replay_item_charge_then_optional_replacement',
    'engine::dialog_review::tests::release_replay_weekly_card_and_intro_keep_navigation_ownership',
    'engine::dialog_review::tests::release_replay_distinct_body_needs_two_reads_and_ignores_counters',
    'engine::loop_watch::tests::release_replay_stuck_entry_and_four_page_loop',
    'engine::visual_policy::tests::release_replay_defer_only_unusable_menu_detections',
    'engine::dialog_review::tests::release_replay_queue_returns_only_on_fresh_safe_frames',
    'engine::dialog_review::tests::release_replay_late_dialog_over_foreign_menu_preempts_back',
    'engine::input_review::release_replay_adaptive_menu_wait_targets_all_modes_and_never_guesses',
    'engine::tests::release_replay_adaptive_menu_wait_sends_one_key_and_rechecks_until_destination',
    'engine::tests::release_replay_league_shop_unavailable_skips_purchase_until_next_match',
    'scenarios::weekly::tests::release_replay_weekly_next_opponent_then_loan_players_each_own_their_ok',
    'scenarios::weekly::tests::release_replay_weekly_difficulty_retries_only_once_on_verified_unchanged_target',
    'scenarios::weekly::tests::release_replay_weekly_difficulty_accepts_verified_stadium_after_deadline',
    'scenarios::weekly::tests::release_replay_weekly_difficulty_stadium_rejects_unsafe_or_unowned_frames',
    'scenarios::weekly::tests::release_replay_difficulty_confirm_then_next_opponent_notice',
    'scenarios::weekly::tests::release_replay_weekly_retries_are_bounded',
    'engine::dialog_review::tests::release_replay_493_campaign_rejects_flicker_and_allows_last_transition',
    'engine::dialog_review::tests::release_replay_494_fulltime_stats_to_ratings_clears_unknown_and_confirms',
    'engine::dialog_review::tests::release_replay_495_footer_and_exchange_and_cancel_guards',
    'engine::dialog_review::tests::release_replay_queue_return_backs_out_of_weekly_events_list_with_continue_button',
    'engine::dialog_review::tests::release_replay_reward_browse_respects_actions_and_stud',
    'engine::recovery::tests::release_replay_fault_budgets_across_registered_scenarios',
    'popup_brain::tests::release_replay_493_known_notice_late_body_needs_two_fresh_changed_reads',
    'popup_brain::tests::release_replay_center_lines_ignore_animation_and_require_matching_structure',
    'scenarios::ai_ladder::tests::release_replay_ladder_skip_requires_current_division_and_button',
    'scenarios::my_league::exp_panel_tests::release_replay_exp_panel_interrupt_does_not_clear_the_purchase_check',
    'scenarios::my_league::exp_panel_tests::release_replay_exp_panel_missing_label_never_immediately_launches',
    'scenarios::my_league::exp_panel_tests::release_replay_late_ok_during_panel_switch_requires_new_home_evidence',
    'scenarios::my_league::points_entry_tests::release_replay_exp_debit_all_multipliers_and_identical_price_non_exp',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_expected_result_without_description_or_header',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_late_payment',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_restart_on_free_payment_reselects_without_signing',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_result_overlay_after_early_confirm_counts_once',
    'scenarios::stud::is_at_menu_tests::release_replay_stud_two_cards_late_ok_does_not_spend_twice',
    'scenarios::weekly::tests::release_replay_activity_inbox_ignores_hud_but_keeps_safety_guards',
    'scenarios::weekly::tests::release_replay_weekly_01_02_resume_and_finish_complete_chain',
    'scenarios::weekly::tests::release_replay_weekly_completed_challenge_returns_instead_of_confirming',
    'scenarios::weekly::tests::release_replay_weekly_delayed_setup_over_contract_reward',
    'scenarios::weekly::tests::release_replay_weekly_readable_02_uses_direct_right_from_completed_01',
    'scenarios::weekly::tests::release_replay_weekly_two_checks_still_requires_real_tail'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--lib', 'release_replay_',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests $expectedLibReplays

$expectedClassificationReplays = @(
    'baseline_real_testdata_manifest_tiny_and_small',
    'synthetic_4x_scroll_separates_page_focus_and_navigation',
    'synthetic_4x_edge_cases_never_confirm_from_price_popup_insufficient_or_stale',
    'synthetic_insufficient_points_and_transition_residual_frames',
    'synthetic_difficulty_and_weekly_history_boundaries'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'page_classification_replay',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests $expectedClassificationReplays

# Real fulltime/experience/home frames plus controlled reward -> standings
# transition in both OCR tiers; private historical images stay local.
Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'league_postmatch_history',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @('release_replay_league_settlement_real_ocr_chain') -ExpectedIgnored @('local_league_postmatch_history', 'local_gdi_ratings', 'local_small_settlement_controls')

$expectedStabilityReplays = @(
    'v2_7_my_league_stability_paths',
    'v2_7_weekly_stability_paths',
    'v2_7_ai_ladder_stability_paths',
    'v2_7_stud_stability_paths',
    'v2_7_stability_summary_report'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'v2_7_stability_replay',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests $expectedStabilityReplays

$expectedNextPlanReplays = @(
    'gate_a_stop_conditions_duplicate_fulltime_and_popup_at_boundary',
    'gate_b_navigation_2x_to_3x_to_4x_zero_misconfirm_and_metrics',
    'gate_b_weekly_offscreen_tile_swallowed_key_and_insufficient_points',
    'gate_c_vision_coordination_blocks_stale_black_and_popup_conflict',
    'gate_c_real_testdata_tiny_small_yolo_conflict_bounded_review'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'v2_8_4_next_plan_gate',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests $expectedNextPlanReplays

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'weekly_popup_pause_regression',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'verified_weekly_receipt_replaces_old_generic_popup_once_but_cannot_self_transition',
    'stale_ambiguous_or_unfocused_receipt_keeps_the_old_protection',
    'weekly_no_skip_pause_never_presses_confirm_and_preserves_other_routes'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'weekly_settings_row_regression',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'both_switches_wrong_correct_auto_first_then_prove_flexible_disabled',
    'flexible_only_never_queues_nine_up_from_difficulty_or_confirms_on_other_rows',
    'auto_only_and_three_row_variant_follow_actual_focus',
    'challenge_keeps_existing_two_row_navigation',
    'missing_team_or_unknown_focus_does_not_authorize_a_key_or_start',
    'settings_focus_probe_requires_one_bright_row_on_a_verified_panel'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'weekly_ocr',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'weekly_reward_and_intro_screen_regression_in_both_shipping_tiers',
    'sampling_consumer_gets_exact_capture_and_rejects_cached_evidence',
    'weekly_challenge_unreadable_first_card_replays_visual_focus_and_bounded_recovery',
    'weekly_difficulty_layout_allows_navigation_with_only_the_title',
    'weekly_difficulty_modal_follows_real_highlight_in_both_tiers',
    'weekly_intro_and_next_screen_replay_without_back_or_second_confirm',
    'weekly_team_confirmation_rechecks_real_dialog_focus_in_both_tiers',
    'real_fulltime_with_missing_score_advances_only_on_current_evidence'
) -ExpectedIgnored @(
    'local_inbox_fullscreen',
    'local_league_challenge',
    'local_login_reward_grid_tiny_and_small',
    'local_next_footer',
    'local_plan_notice',
    'local_weekly_reward_chain',
    'local_weekly_routes',
    'local_weekly_settings',
    'r1_real_weekly_event_main_reward_done_tiny_and_small'
)

# v5 stability contracts are required on both main CI and tagged releases.
Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'p1_runtime_contracts',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'degraded_ocr_only_never_confirms_unverified_stud_payment',
    'degraded_ocr_only_never_confirms_unverified_league_exp_purchase',
    'stale_timeout_and_black_frames_never_drive_sensitive_confirm',
    'same_geometry_popup_with_changed_text_must_reevaluate',
    'blue_advance_button_or_corner_confirm_is_candidate_only',
    'input_receipt_tracker_separates_stages_and_rejects_stale_receipts',
    'engine_bumps_input_session_id_on_scenario_switch_and_reset',
    'rejected_requests_and_rebound_cannot_claim_input_or_old_progress'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'p2_safety_and_recovery',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'low_risk_single_button_confirms_once_and_respects_reread_guards',
    'decision_reason_stays_within_static_sanitized_vocabulary',
    'stud_zero_gp_only_and_nonzero_or_unknown_price_never_confirm',
    'my_league_exp_purchase_rejects_insufficient_or_unknown_price_or_unfocused_debit',
    'input_receipt_tracker_rejects_late_duplicate_and_cross_session_reconciliation'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'p2_stability_audit',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'wait_and_wait_after_refresh_pad_heartbeat_without_blocking_stop',
    'home_guide_never_fires_blind_back_on_unknown_frame_and_caps_total_budget',
    'match_brain_clears_settlement_chain_on_division_home_and_new_match_start',
    'opponent_preview_does_not_fire_back_in_weekly_or_my_league',
    'progress_and_reward_track_gates_handle_noise_and_unsubmitted_rollback'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'v4_9_regressions',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'post_purchase_item_receipt_classifies_as_has_confirm_and_not_match_hub',
    'actual_league_debit_prompt_stays_purchase_dialog_and_never_confirms_without_approval',
    'hub_tiles_rejects_league_items_and_points_headers',
    'english_sensitive_phrases_never_confirm_across_all_scenarios',
    'ai_ladder_promotion_skip_modal_classifies_as_has_confirm_not_match_hub'
)

Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'v4_9_1_audit_regressions',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'foreground_modals_override_background_menus_in_both_classifiers',
    'hub_tiles_reject_substrings_and_accept_traditional_chinese',
    'stud_and_weekly_classifiers_avoid_substring_traps',
    'my_league_invalid_key_match_difficulty_stops_instead_of_blind_confirming',
    'post_match_activity_popup_exit_resets_after_bounded_retries'
)

# Isolate the corrupt model test while keeping its exact mandatory name. The
# other popup_engine regressions already run in the shared release gate.
Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'popup_engine',
    '--', '--exact', 'load_vision_with_corrupt_model_reports_vision_missing',
    '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @(
    'load_vision_with_corrupt_model_reports_vision_missing'
)

# Merge exact v2-bot --lib replay assertions into a single test binary launch
# while keeping strict per-test manifest accounting.
$expectedExactLib = @(
    # v5.0.2 audit regressions
    'engine::tests::rejected_capture_frame_cannot_publish_a_restart_request',
    'engine::tests::stale_restart_evidence_is_cancelled_and_fresh_evidence_is_one_shot',
    'scenarios::stud::journal::tests::completion_acknowledgement_requires_exact_mode_config_and_completion',
    'scenarios::stud::journal::tests::legacy_guard_without_completion_marker_preserves_progress',
    # v5.1.4 - v5.1.7 navigation recovery
    'engine::tests::audit516_split_standings_routes_and_handoff',
    'engine::tests::audit516_split_standings_vetoes',
    'engine::tests::audit516_ratings_require_focus_and_two_columns',
    'engine::tests::audit516_login_never_queues_blind_confirm',
    'engine::tests::audit516_login_only_counts_submitted_round_trips',
    'engine::tests::audit516_login_verified_destination_and_outage',
    'engine::input_review::v516_challenge_return_ends_sleep_only_on_a_clean_new_page',
    'engine::tests::v516_late_destination_after_verified_loading_can_still_advance',
    'engine::tests::v516_late_hub_receipt_releases_original_input_after_reconnect',
    'engine::tests::v516_reconnected_matches_retire_pairing_at_each_confirmed_start',
    'scenarios::weekly::tests::r2_failed_challenge_never_repeats_back_or_confirms_a_locked_card',
    'engine::tests::v516_loading_preserves_entry_until_destination_or_fixed_limit',
    'engine::tests::v516_missing_title_recovers_once_on_a_real_hub',
    'engine::tests::v516_pairing_backoff_ends_on_new_page_and_keeps_timeout',
    'engine::tests::v516_pairing_with_verified_loading_keeps_original_timeout',
    'engine::tests::v516_rebound_requires_new_focus_without_resetting_navigation',
    'scenarios::weekly::tests::v516_late_activity_motion_cannot_use_stale_frames_or_renew_forever',
    'scenarios::weekly::tests::v516_weekly_four_to_six_cards_reanchor_on_missing_position_once',
    'engine::tests::navigation_recovers_gpu_overlay_without_discarding_prices',
    'engine::tests::navigation_recovers_conflicting_focus_once_without_pressing_or_renewing',
    'scenarios::ai_ladder::tests::navigation_recovers_loading_then_ignores_old_division_flashback',
    'scenarios::my_league::league_difficulty_route_tests::navigation_recovers_league_loading_without_repeating_difficulty',
    'scenarios::pre_match::navigation_recovers_difficulty_grace_only_for_its_verified_loading',
    'scenarios::weekly::tests::navigation_recovers_weekly_loading_without_duplicate_input',
    'scenarios::weekly::tests::navigation_recovers_delayed_right_by_relocating_the_same_card',
    # v5.1.8 weekly outer list & green-check skip regressions
    'scenarios::weekly::tests::handoff_log_premature_edge_continues_to_fifth_card_then_finishes',
    'scenarios::weekly::tests::handoff_log_real_four_cards_reuses_verified_receipt_and_returns_to_first',
    'scenarios::weekly::tests::handoff_seven_cards_and_missing_edge_verify_last_and_return_to_first',
    'scenarios::weekly::tests::handoff_similar_adjacent_cards_and_swallowed_right_do_not_stop_early',
    'scenarios::weekly::tests::handoff_queued_first_card_aborts_when_homing_reveals_green_check',
    'scenarios::weekly::tests::handoff_five_all_green_cards_enters_only_actual_last_card',
    'scenarios::weekly::tests::handoff_audit_resets_waits_retried_aligns_slot_and_guards_first_card_art'
)
Invoke-ReplaySuite -CargoArgs (@(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--lib',
    '--', '--exact', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) + $expectedExactLib) -ExpectedTests $expectedExactLib

$expectedV502Pad = @(
    'physical_pad::tests::stopped_host_cancels_queued_hide_before_delayed_helper_can_touch_devices',
    'physical_pad::tests::restore_waits_for_consumed_ticket_until_disable_journal_and_device_are_complete',
    'physical_pad::tests::abandoned_owner_cancels_stale_hide_but_preserves_owned_records_for_restore',
    'physical_pad::tests::delayed_restore_respects_foreign_live_owner_and_pending_restore_fences_new_hide',
    'physical_pad::tests::os_operation_lock_fences_another_process_in_same_data_dir',
    'physical_pad::tests::stale_same_process_stop_rechecks_generation_under_operation_lock',
    'physical_pad::tests::new_owner_cannot_authorize_abandoned_ticket_or_publish_partial_credential'
)
Invoke-ReplaySuite -CargoArgs (@(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-input', '--lib',
    '--', '--exact', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) + $expectedV502Pad) -ExpectedTests $expectedV502Pad

# Workshop exit must be proven on actual screenshots, in both OCR tiers.
Invoke-ReplaySuite -CargoArgs @(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'v2-bot', '--test', 'stud_shared_navigation_replay',
    '--', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) -ExpectedTests @('release_replay_stud_to_match_modules_focus_exit', 'release_replay_stud_exit_low_resolution_never_confirms', 'release_replay_stud_step_guards_real_frames')
}

if ($Scope -in @('all', 'host')) {
$expectedV502Host = @(
    'bot_host::worker::render_tests::recovery_accepts_complete_weak_decoration_in_two_frames',
    'bot_host::worker::render_tests::recovery_waits_for_real_ring_to_clear_and_two_new_frames',
    'bot_host::worker::render_tests::recovery_rejects_persistent_verified_ring_black_and_wrong_geometry',
    'bot_host::queue_progress::tests::stud_queue_ack_only_after_durable_checkpoint',
    'bot_host::worker_restart::tests::restart_failure_requires_verified_unpark_before_any_continuation',
    'bot_host::worker_restart::tests::restart_owner_cannot_inherit_a_replaced_host_generation',
    'bot_host::host_state::distinct_start_refusals_preserve_the_first_window_failure_and_exact_attempt_count',
    'tools::feedback::window_history_does_not_count_non_starting_messages_as_attempts',
    'bot_host::commands::stud_start_review_rejects_changed_account_no_ledger_mode_config_or_generation',
    'bot_host::commands::stud_start_review_requires_same_partial_batch_and_completed_manual_discard',
    'bot_host::commands::stud_config_mode_reports_explicit_and_legacy_mode_changes',
    'bot_host::commands::stud_start_review_blocks_unreviewed_real_host_start_and_running_queue_review',
    'bot_host::commands::stud_review_token_rejects_stale_account_session_and_pending_state',
    'bot_host::lifecycle::stud_read_only_collection_does_not_attach_production_ledger_or_request_debit',
    'parker::tests::vanished_parked_window_and_unconfirmed_exit_preserve_journal',
    'window720::tests::corrupt_original_record_clears_only_on_verified_game_exit',
    'window720::tests::stale_window_record_tracks_exact_original_owner',
    'restart::tests::bound_process_rejects_wrong_identity_and_cancel_before_termination',
    'tools::window_ops::rescue_tests::manual_rescue_admits_minimized_without_title_only_fallback',
    'tools::window_ops::rescue_tests::rescue_minimized_dummy_rejects_wrong_owner_then_verifies_visible'
)
Invoke-ReplaySuite -CargoArgs (@(
    'test', '--locked', '--manifest-path', $manifest, '-p', 'efootball-bot', '--bin', 'efootball-bot',
    '--', '--exact', '--test-threads=1', '--format', 'pretty', '--color', 'never'
) + $expectedV502Host) -ExpectedTests $expectedV502Host
}
