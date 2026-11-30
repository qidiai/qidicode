//! Compaction summarization cost events emitted through the existing unified
//! log.
//!
//! Child module of [`super`] (`cost_events`): it reuses the shared vocabulary
//! ([`CostOutcome`], `DETAIL_EVENT`, `request_usage`, `next_sequence`,
//! `interaction_round_id`) and its entry point is re-exported by the parent,
//! so callers keep addressing it as `cost_events::emit_compaction`.
//!
//! Scope: the summarization request issued by
//! `helpers/session_compact::generate_session_compact`. One compaction
//! request = one `observation_id` (an independent uuid) + one `request_id`
//! (`compact-<uuid>`), both minted at the function entry so the request, its
//! payload-tap observation and its cost detail share one identity. Unlike the
//! payload tap (`QIDI_PAYLOAD_TAP`, default off) this event is never
//! sampling-gated: the cost ledger must see every compaction request.
//!
//! Terminal state, never a pre-request guess: a RAII guard owns the event
//! before the request's first await. Settled requests emit their real `ok` or
//! `error` outcome; dropping the outer future emits `cancelled` exactly once.
//! `duration_ms` is measured, and usage is present only after a backend stream
//! has been established.
//!
//! Privacy: the event carries ids, the phase/outcome vocabulary, a duration,
//! an optional estimated token count and a receipt hash only — no prompt text,
//! no summary, no error message and no secrets. The receipt (summary bytes on
//! `ok`, failure text on `error`, `cancelled` on drop) enters the event
//! exclusively as `sha256`.
//!
//! Limits (declared, not closed here):
//! - `parent_request_id` is `None` for prefire/manual paths; the reactive
//!   context-length path attaches the failed sampler request id so the
//!   compaction event joins that request's round.
//! - `usage_source` is `"estimate"` only after stream establishment. Before
//!   that boundary both `usage_source` and every `request_usage` field are
//!   null, keeping unsent requests separate from provider token usage.

use super::*;
use sha2::{Digest, Sha256};

/// Build one `phase="compaction"` detail event for a summarization request at
/// its terminal state.
///
/// `None` (caller must skip, never synthesize) when the current task id is
/// unavailable or when either identity string is empty — an event without a
/// task or without a usable request/observation identity would corrupt the
/// ledger rather than enrich it.
///
/// `outcome` / `duration_ms` / `receipt` describe the terminal request:
/// `ok` only when the summarizer produced a non-empty summary, `error` for a
/// settled failure, and `cancelled` when the outer future was dropped.
/// `duration_ms` is the measured request duration; `receipt` is the summary
/// bytes (`ok`), failure text (`error`) or cancellation marker (`cancelled`)
/// and is retained as `sha256` only. `estimated_tokens` is `Some` only after
/// stream establishment; `None` projects the existing all-null usage shape.
///
/// `pub(super)`: the contract-projection tests (`cost_events_contract_tests`)
/// build this payload directly to assert the shell→cf-log contract; the
/// production surface stays `emit_compaction`.
#[allow(clippy::too_many_arguments)]
pub(super) fn compaction_detail_event(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    observation_id: &str,
    parent_request_id: Option<&str>,
    estimated_tokens: Option<u64>,
    outcome: CostOutcome,
    duration_ms: u64,
    receipt: &[u8],
    sequence: u64,
) -> Option<serde_json::Value> {
    let task_id = task_id?;
    if request_id.is_empty() || observation_id.is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "event": DETAIL_EVENT,
        "schema_version": 1,
        "event_id": format!("compaction:{observation_id}:{sequence}"),
        "session_id": session_id,
        "task_id": task_id,
        "request_id": request_id,
        "tool_call_id": null,
        "observation_id": observation_id,
        "parent_request_id": parent_request_id,
        "interaction_round_id": parent_request_id.map(interaction_round_id),
        "sequence": sequence,
        "retry_index": null,
        "attempt_index": null,
        "phase": "compaction",
        "outcome": outcome.as_str(),
        "retry_of": null,
        "duration_ms": duration_ms,
        "usage_source": estimated_tokens.map(|_| "estimate"),
        "request_usage": estimated_tokens
            .map_or_else(|| request_usage(None), estimate_request_usage),
        "tool_name": null,
        "receipt_hash": format!("{:x}", Sha256::digest(receipt)),
    }))
}

/// Estimate-shaped usage block: `input_tokens` / `total_tokens` carry the
/// compaction request estimate, `cached_input_tokens` / `output_tokens` stay
/// null (the raw-stream path joins no provider usage). Derived from the
/// parent [`request_usage`] null block so both phases keep one key set.
fn estimate_request_usage(est_total_tokens: u64) -> serde_json::Value {
    let mut usage = request_usage(None);
    if let Some(obj) = usage.as_object_mut() {
        obj.insert("input_tokens".to_string(), est_total_tokens.into());
        obj.insert("total_tokens".to_string(), est_total_tokens.into());
    }
    usage
}

/// Emit one compaction summarization request's cost detail at its terminal
/// state.
///
/// `outcome` is the real terminal outcome of the request (`ok` / `error` /
/// `cancelled`) — never a pre-request guess. `estimated_tokens` is `Some`
/// only after the backend stream was established; before that boundary it is
/// `None`, so construction, serialization and connection failures do not
/// claim token spend. `duration_ms` is the measured request duration;
/// `receipt` is retained as `sha256` only.
///
/// Fail-closed: a missing task id or an empty request/observation identity is
/// warned and skipped, never synthesized.
///
/// `aggregator` is this actor's in-memory [`SessionCostAggregator`]. It is
/// `Option` because the compaction path runs outside the actor module tree
/// (`helpers/session_compact`) and some callers (tests, guard-less paths) have
/// no aggregator to offer; `None` simply means this event is not aggregated.
/// The estimate joins `estimated_compaction_tokens` and never the provider
/// calibers.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_compaction(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    observation_id: &str,
    parent_request_id: Option<&str>,
    estimated_tokens: Option<u64>,
    outcome: CostOutcome,
    duration_ms: u64,
    receipt: &[u8],
    aggregator: Option<&super::SessionCostAggregator>,
) {
    let sequence = next_sequence();
    let Some(event) = compaction_detail_event(
        session_id,
        task_id,
        request_id,
        observation_id,
        parent_request_id,
        estimated_tokens,
        outcome,
        duration_ms,
        receipt,
        sequence,
    ) else {
        tracing::warn!(
            session_id,
            request_id,
            observation_id,
            has_task_id = task_id.is_some(),
            "skipping compaction cost detail: task id unavailable or empty request/observation id"
        );
        return;
    };
    if let Some(aggregator) = aggregator {
        aggregator.record_compaction(estimated_tokens, sequence);
    }
    cf_telemetry::unified_log::info(DETAIL_EVENT, Some(session_id), Some(event));
}

#[cfg(test)]
#[path = "cost_events_compaction_tests.rs"]
mod tests;
