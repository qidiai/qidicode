//! Request-level sampler and tool-dispatch cost events emitted through the existing unified log.
//!
//! Module split (no behavior change): this file keeps the shared vocabulary
//! ([`CostOutcome`]), the sequence counter, the task-id reader and the sampler
//! detail/metrics emitters. The tool-lifecycle stage events (proposed /
//! denied / completed) live in the [`cost_events_tool`] child module; its four
//! entry points are re-exported below so every caller keeps the single
//! `cost_events::…` API surface. The same emitters also feed the per-actor
//! [`cost_events_summary::SessionCostAggregator`], whose
//! `harness.task.cost.summary` event is the query-side projection of exactly
//! these point events.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cf_sampler::InferenceLatencyStats;
use cf_sampling_types::conversation::TokenUsage;
use cf_tool_runtime::ToolErrorKind;

const DETAIL_EVENT: &str = "harness.task.cost.detail";
const METRICS_EVENT: &str = "harness.task.cost.sampler_metrics";
const METRICS_SOURCE: &str = "cf_sampler.metrics.attempts";
const METRICS_PROVENANCE: &str = "sampler_turn.rs:run_turn_via_sampler";

static SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn next_sequence() -> u64 {
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

/// Closed outcome vocabulary shared by sampler and tool detail events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CostOutcome {
    Ok,
    Error,
    Cancelled,
    Timeout,
}

impl CostOutcome {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
        }
    }

    /// Map typed tool errors without inferring semantics from message text.
    pub(super) fn from_tool_error_kind(kind: ToolErrorKind) -> Self {
        match kind {
            ToolErrorKind::Timeout => Self::Timeout,
            ToolErrorKind::Cancelled => Self::Cancelled,
            _ => Self::Error,
        }
    }

    /// A logically failed tool output is an error even when dispatch returned `Ok`.
    pub(super) fn from_tool_result(result: &cf_tools::types::output::ToolRunResult) -> Self {
        if result.output.is_error() {
            Self::Error
        } else {
            Self::Ok
        }
    }
}

/// Read the active prompt id without allowing a poisoned mutex to panic the turn.
pub(super) fn current_task_id(current_prompt_id: &Arc<Mutex<Option<String>>>) -> Option<String> {
    current_prompt_id
        .lock()
        .ok()
        .and_then(|task_id| task_id.clone())
}

fn request_usage(usage: Option<&TokenUsage>) -> serde_json::Value {
    match usage {
        Some(usage) => serde_json::json!({
            "input_tokens": usage.prompt_tokens,
            "cached_input_tokens": usage.cached_prompt_tokens,
            "output_tokens": usage.completion_tokens,
            "total_tokens": usage.total_tokens,
        }),
        None => serde_json::json!({
            "input_tokens": null,
            "cached_input_tokens": null,
            "output_tokens": null,
            "total_tokens": null,
        }),
    }
}

/// Interaction-round key derived from the sampler `request_id` that opened the
/// round. One model response = one round: its sampler events and every tool
/// call/dispatch it produced carry this exact string.
pub(super) fn interaction_round_id(request_id: &str) -> String {
    format!("round:{request_id}")
}

fn sampler_detail_event(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    outcome: CostOutcome,
    usage: Option<&TokenUsage>,
    retry_of: Option<&str>,
    retry_index: Option<u32>,
    sequence: u64,
) -> Option<serde_json::Value> {
    let task_id = task_id?;
    Some(serde_json::json!({
        "event": DETAIL_EVENT,
        "schema_version": 1,
        "event_id": format!("req:{request_id}:sampler:{sequence}"),
        "session_id": session_id,
        "task_id": task_id,
        "request_id": request_id,
        "tool_call_id": null,
        "observation_id": null,
        "parent_request_id": null,
        "interaction_round_id": interaction_round_id(request_id),
        "sequence": sequence,
        "retry_index": retry_index,
        "attempt_index": null,
        "phase": "sampler",
        "outcome": outcome.as_str(),
        "retry_of": retry_of,
        "duration_ms": null,
        "usage_source": usage.map(|_| "provider"),
        "request_usage": request_usage(usage),
        "tool_name": null,
        "receipt_hash": null,
    }))
}

fn sampler_metrics_event(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    metrics: &InferenceLatencyStats,
    retry_of: Option<&str>,
    retry_index: Option<u32>,
    sequence: u64,
) -> Option<serde_json::Value> {
    let task_id = task_id?;
    Some(serde_json::json!({
        "event": METRICS_EVENT,
        "schema_version": 1,
        "event_id": format!("metrics:{request_id}:{sequence}"),
        "session_id": session_id,
        "task_id": task_id,
        "request_id": request_id,
        "interaction_round_id": interaction_round_id(request_id),
        "sequence": sequence,
        "phase": "sampler",
        "outcome": "ok",
        "attempts_total": metrics.attempts,
        "time_to_first_token_ms": metrics.time_to_first_token_ms,
        "metrics_source": METRICS_SOURCE,
        "provenance": METRICS_PROVENANCE,
        "retry_of": retry_of,
        "retry_index": retry_index,
    }))
}

/// Emit one sampler request's provider usage. Missing task context is skipped
/// rather than misattributing the request to the session. `retry_of` /
/// `retry_index` link a resubmitted request back to the failed attempt it
/// retries; both stay `null` on an ordinary (non-retry) request.
///
/// `aggregator` is this actor's in-memory [`SessionCostAggregator`]: it is fed
/// from the same values as the event, at the same moment, so the aggregate and
/// the point events can never drift into two calibers.
pub(super) fn emit_sampler_detail(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    outcome: CostOutcome,
    usage: Option<&TokenUsage>,
    retry_of: Option<&str>,
    retry_index: Option<u32>,
    aggregator: &SessionCostAggregator,
) {
    let sequence = next_sequence();
    let Some(event) = sampler_detail_event(
        session_id,
        task_id,
        request_id,
        outcome,
        usage,
        retry_of,
        retry_index,
        sequence,
    ) else {
        tracing::warn!(
            session_id,
            request_id,
            "skipping sampler cost detail: current task id unavailable"
        );
        return;
    };
    aggregator.record_sampler_detail(
        Some(&interaction_round_id(request_id)),
        outcome,
        usage,
        sequence,
    );
    cf_telemetry::unified_log::info(DETAIL_EVENT, Some(session_id), Some(event));
}

/// Emit the sampler's aggregate HTTP-attempt metrics for one logical request.
/// `retry_of` / `retry_index` mirror [`emit_sampler_detail`]'s linkage so a
/// resubmitted request's metrics row chains to the failed attempt.
///
/// The aggregator takes only `attempts` and `time_to_first_token_ms` — the
/// Phase 1 summary deliberately leaves TTLB / ITL / chunk_count /
/// truncation_retry in the event, out of the aggregate.
pub(super) fn emit_sampler_metrics(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    metrics: &InferenceLatencyStats,
    retry_of: Option<&str>,
    retry_index: Option<u32>,
    aggregator: &SessionCostAggregator,
) {
    let sequence = next_sequence();
    let Some(event) = sampler_metrics_event(
        session_id,
        task_id,
        request_id,
        metrics,
        retry_of,
        retry_index,
        sequence,
    ) else {
        tracing::warn!(
            session_id,
            request_id,
            "skipping sampler metrics: current task id unavailable"
        );
        return;
    };
    aggregator.record_sampler_metrics(
        metrics.attempts,
        metrics.time_to_first_token_ms,
        sequence,
    );
    cf_telemetry::unified_log::info(METRICS_EVENT, Some(session_id), Some(event));
}

// Module assembly: the in-process per-actor cost aggregator and its
// `harness.task.cost.summary` event live in the `cost_events_summary` child
// module. Re-export the types the actor and the query path need so callers
// keep addressing them as `cost_events::…` — the split is invisible at every
// call site.
#[path = "cost_events_summary.rs"]
mod cost_events_summary;
pub(crate) use cost_events_summary::{
    SessionCostAggregator, SessionCostSummary, TokenUsageSummary, emit_summary,
};

// Module assembly: the tool-lifecycle stage events (proposed / denied /
// completed) live in the `cost_events_tool` child module. Re-export its four
// entry points here so callers keep addressing them as `cost_events::…` —
// the split is invisible at every call site.
#[path = "cost_events_tool.rs"]
mod cost_events_tool;
pub(super) use cost_events_tool::{
    denial_code_for_tool_loop, emit_tool_denied, emit_tool_detail, emit_tool_proposed,
};

// Module assembly: the shell-visible fallback/rework events (compaction /
// auth-refresh resubmit) live in the `cost_events_recovery` child module.
// Re-export its entry point and closed vocabularies here so callers keep
// addressing them as `cost_events::emit_rework` / `cost_events::ReworkKind` —
// the split is invisible at every call site.
#[path = "cost_events_recovery.rs"]
mod cost_events_recovery;
pub(super) use cost_events_recovery::{ReworkKind, emit_rework};

// Module assembly: the compaction summarization cost events live in the
// `cost_events_compaction` child module. Re-export its entry point here so
// callers keep addressing it as `cost_events::emit_compaction` — the split is
// invisible at every call site.
#[path = "cost_events_compaction.rs"]
mod cost_events_compaction;
pub(crate) use cost_events_compaction::emit_compaction;

// Module assembly: the verified round-progress events (one signal per new
// successful tool receipt) live in the `cost_events_progress` child module.
// Re-export its entry point and the shared dedupe tracker here so callers
// keep addressing them as `cost_events::emit_verified_progress` /
// `cost_events::ProgressTracker` — the split is invisible at every call site.
#[path = "cost_events_progress.rs"]
mod cost_events_progress;
pub(crate) use cost_events_progress::ProgressTracker;
pub(super) use cost_events_progress::emit_verified_progress;

#[cfg(test)]
#[path = "cost_events_tests.rs"]
mod tests;

// Contract projection: every production cost-event builder output is projected
// into a `cf_log::LogEvent` (fixed legal wrapper values, envelope fields
// lifted from the ctx, the remaining object kept as `ctx`) and must pass
// `cf_log::LogEvent::validate` without a single error-severity issue. The
// module constrains the contract only — it never touches the production
// writer (`cf_telemetry::unified_log`).
#[cfg(test)]
#[path = "cost_events_contract_tests.rs"]
mod contract_tests;
