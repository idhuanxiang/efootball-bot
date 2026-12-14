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
