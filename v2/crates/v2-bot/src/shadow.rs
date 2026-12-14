//! V3.0.0 零输入影子对照器：并排评估基线 `BotEngine` 与可替换 `DecisionPolicy`，输出分歧与 P50/P95 延迟。

use std::time::Instant;

use crate::engine::BotEngine;
use crate::match_brain::PageKind;
use crate::pipeline::DecisionPolicy;
use crate::{BotAction, Observation};

/// 影子对照中发现的首处分歧。
#[derive(Debug, Clone, PartialEq)]
pub struct ShadowDivergence {
    pub step: usize,
    pub label: String,
    pub baseline_page: PageKind,
    pub shadow_page: PageKind,
    pub baseline_action: BotAction,
    pub shadow_action: BotAction,
}

/// 零输入影子对照汇总报告。
#[derive(Debug, Clone)]
pub struct ShadowReport {
    pub total_steps: usize,
    pub page_divergences: usize,
    pub action_divergences: usize,
    pub stop_divergences: usize,
    pub baseline_p50_us: u64,
    pub shadow_p50_us: u64,
    pub baseline_p95_us: u64,
    pub shadow_p95_us: u64,
    pub first_divergence: Option<ShadowDivergence>,
}

fn percentile_us(samples: &[u64], pct: usize) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() - 1) * pct) / 100;
    sorted[idx]
}

/// 在不发送任何真实手柄输入的条件下，对同一帧序列同时运行基线引擎与影子策略并对比页型/动作/停机状态。
pub fn run_zero_input_shadow(
    baseline: &mut BotEngine,
    policy: &mut dyn DecisionPolicy,
    frames: &[(String, Observation)],
) -> ShadowReport {
    let mut page_divergences = 0;
    let mut action_divergences = 0;
    let mut stop_divergences = 0;
    let mut first_divergence = None;
    let mut base_us = Vec::with_capacity(frames.len());
    let mut shadow_us = Vec::with_capacity(frames.len());

    for (step, (label, obs)) in frames.iter().enumerate() {
        let t0 = Instant::now();
        let b_action = baseline.tick(obs);
        base_us.push(t0.elapsed().as_micros() as u64);
        let b_page = baseline.last_page_kind();
        let b_stopped = baseline.is_stopped();

        let t1 = Instant::now();
        let out = policy.evaluate(obs);
        shadow_us.push(t1.elapsed().as_micros() as u64);

        let page_diff = b_page != out.page;
        let action_diff = b_action != out.action;
        let stop_diff = b_stopped != out.stopped;
        if page_diff {
            page_divergences += 1;
        }
        if action_diff {
            action_divergences += 1;
        }
        if stop_diff {
            stop_divergences += 1;
        }
        if (page_diff || action_diff || stop_diff) && first_divergence.is_none() {
            first_divergence = Some(ShadowDivergence {
                step,
                label: label.clone(),
                baseline_page: b_page,
                shadow_page: out.page,
                baseline_action: b_action,
                shadow_action: out.action,
            });
        }
    }

    ShadowReport {
        total_steps: frames.len(),
        page_divergences,
        action_divergences,
        stop_divergences,
        baseline_p50_us: percentile_us(&base_us, 50),
        shadow_p50_us: percentile_us(&shadow_us, 50),
        baseline_p95_us: percentile_us(&base_us, 95),
        shadow_p95_us: percentile_us(&shadow_us, 95),
        first_divergence,
    }
}

/// 独立编写的动作预期（不依赖任何被测引擎生成）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpectedAction {
    AnyConfirm,
    AnyBack,
    Wait,
    Nothing,
    IdleTap,
    Dpad,
    Exact(BotAction),
}

impl ExpectedAction {
    #[must_use]
    pub fn matches(&self, actual: &BotAction) -> bool {
        match self {
            Self::AnyConfirm => actual.is_confirm(),
            Self::AnyBack => matches!(actual.inner(), BotAction::Back),
            Self::Wait => matches!(actual.inner(), BotAction::Wait(_)),
            Self::Nothing => matches!(actual.inner(), BotAction::Nothing),
            Self::IdleTap => matches!(actual.inner(), BotAction::IdleTap),
            Self::Dpad => matches!(
                actual.inner(),
                BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight
            ),
            Self::Exact(want) => actual == want,
        }
    }
}

/// 单步独立预期：页型、动作、停机状态与场次计数。
#[derive(Debug, Clone)]
pub struct ExpectedStep {
    pub page: Option<PageKind>,
    pub action: ExpectedAction,
    pub stopped: Option<bool>,
    pub matches_done: Option<u32>,
}

/// 独立预期 + 零输入双边影子对照：
/// 1. 拒绝空序列；
/// 2. 不仅要求 `baseline` 与 `policy` 一致，还要求两边同时满足独立编写的 `expected`（防止两边犯同样的错）；
/// 3. 核验 `baseline.matches_done_count()`，防止重复计数或漏记。
pub fn verify_shadow_against_expectations(
    baseline: &mut BotEngine,
    policy: &mut dyn DecisionPolicy,
    frames: &[(String, Observation)],
    expected: &[ExpectedStep],
) -> Result<ShadowReport, String> {
    if frames.is_empty() {
        return Err("影子对照轨迹不能为空（拒绝零样本通过）".to_string());
    }
    if frames.len() != expected.len() {
        return Err(format!(
            "轨迹长度({})与独立预期长度({})不一致",
            frames.len(),
            expected.len()
        ));
    }

    let mut page_divergences = 0;
    let mut action_divergences = 0;
    let mut stop_divergences = 0;
    let mut first_divergence = None;
    let mut base_us = Vec::with_capacity(frames.len());
    let mut shadow_us = Vec::with_capacity(frames.len());
    let mut expectation_errors = Vec::new();

    for (step, ((label, obs), exp)) in frames.iter().zip(expected.iter()).enumerate() {
        let t0 = Instant::now();
        let b_action = baseline.tick(obs);
        base_us.push(t0.elapsed().as_micros() as u64);
        let b_page = baseline.last_page_kind();
        let b_stopped = baseline.is_stopped();
        let b_matches = baseline.matches_done_count();

        let t1 = Instant::now();
        let out = policy.evaluate(obs);
        shadow_us.push(t1.elapsed().as_micros() as u64);

        let page_diff = b_page != out.page;
        let action_diff = b_action != out.action;
        let stop_diff = b_stopped != out.stopped;
        if page_diff {
            page_divergences += 1;
        }
        if action_diff {
            action_divergences += 1;
        }
        if stop_diff {
            stop_divergences += 1;
        }
        if (page_diff || action_diff || stop_diff) && first_divergence.is_none() {
            first_divergence = Some(ShadowDivergence {
                step,
                label: label.clone(),
                baseline_page: b_page,
                shadow_page: out.page,
                baseline_action: b_action.clone(),
                shadow_action: out.action.clone(),
            });
        }

        if let Some(want_page) = exp.page {
            if b_page != want_page || out.page != want_page {
                expectation_errors.push(format!(
                    "step #{step} ({label}): page mismatch want={want_page:?}, baseline={b_page:?}, shadow={:?}",
                    out.page
                ));
            }
        }
        if !exp.action.matches(&b_action) || !exp.action.matches(&out.action) {
            expectation_errors.push(format!(
                "step #{step} ({label}): action mismatch want={:?}, baseline={b_action:?}, shadow={:?}",
                exp.action, out.action
            ));
        }
        if let Some(want_stop) = exp.stopped {
            if b_stopped != want_stop || out.stopped != want_stop {
                expectation_errors.push(format!(
                    "step #{step} ({label}): stop mismatch want={want_stop}, baseline={b_stopped}, shadow={}",
                    out.stopped
                ));
            }
        }
        if let Some(want_matches) = exp.matches_done {
            if b_matches != want_matches {
                expectation_errors.push(format!(
                    "step #{step} ({label}): matches_done mismatch want={want_matches}, got={b_matches}"
                ));
            }
        }
    }

    if !expectation_errors.is_empty() {
        return Err(expectation_errors.join("\n"));
    }

    Ok(ShadowReport {
        total_steps: frames.len(),
        page_divergences,
        action_divergences,
        stop_divergences,
        baseline_p50_us: percentile_us(&base_us, 50),
        shadow_p50_us: percentile_us(&shadow_us, 50),
        baseline_p95_us: percentile_us(&base_us, 95),
        shadow_p95_us: percentile_us(&shadow_us, 95),
        first_divergence,
    })
}
