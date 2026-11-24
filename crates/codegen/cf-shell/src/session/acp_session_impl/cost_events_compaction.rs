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
//! Privacy: the event carries ids, the phase/outcome vocabulary and an
//! estimated token count only — no prompt text, no summary, no error message
//! and no secrets.
//!
//! Limits (declared, not closed here):
//! - `parent_request_id` is `None` for prefire/manual paths; the reactive
//!   context-length path attaches the failed sampler request id so the
//!   compaction event joins that request's round.
//! - `usage_source` is `"estimate"` — the compaction raw-stream path never
//!   joins provider usage, so no provider-accounted usage is claimed.

use super::*;

/// Build one `phase="compaction"` detail event for a summarization request.
///
/// `None` (caller must skip, never synthesize) when the current task id is
/// unavailable or when either identity string is empty — an event without a
/// task or without a usable request/observation identity would corrupt the
/// ledger rather than enrich it.
///
/// `pub(super)`: the contract-projection tests (`cost_events_contract_tests`)
/// build this payload directly to assert the shell→cf-log contract; the
/// production surface stays `emit_compaction`.
pub(super) fn compaction_detail_event(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    observation_id: &str,
    parent_request_id: Option<&str>,
    estimated_tokens: u64,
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
        "outcome": CostOutcome::Ok.as_str(),
        "retry_of": null,
        "duration_ms": null,
        "usage_source": "estimate",
        "request_usage": estimate_request_usage(estimated_tokens),
        "tool_name": null,
        "receipt_hash": null,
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

/// Emit one compaction summarization request's cost detail.
///
/// `outcome` is `ok` because the request was issued — it is not a judgement
/// that the compaction succeeded. `estimated_tokens` is the payload-tap
/// section estimate (`Σ` partition rows) of the exact request payload.
///
/// Fail-closed: a missing task id or an empty request/observation identity is
/// warned and skipped, never synthesized.
pub(crate) fn emit_compaction(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    observation_id: &str,
    parent_request_id: Option<&str>,
    estimated_tokens: u64,
) {
    let Some(event) = compaction_detail_event(
        session_id,
        task_id,
        request_id,
        observation_id,
        parent_request_id,
        estimated_tokens,
        next_sequence(),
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
    cf_telemetry::unified_log::info(DETAIL_EVENT, Some(session_id), Some(event));
}

#[cfg(test)]
#[path = "cost_events_compaction_tests.rs"]
mod tests;
