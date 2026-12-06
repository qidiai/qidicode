//! Tool-lifecycle cost events (proposed / denied / completed) emitted through
//! the existing unified log.
//!
//! Child module of [`super`] (`cost_events`): it reuses the shared vocabulary
//! ([`CostOutcome`], `DETAIL_EVENT`, `request_usage`, `next_sequence`,
//! `interaction_round_id`) and its four entry points are re-exported by the
//! parent, so callers keep addressing them as `cost_events::emit_tool_*` /
//! `cost_events::denial_code_for_tool_loop`.

use super::*;
use sha2::{Digest, Sha256};

use crate::session::ToolLoop;

/// Lifecycle stage of a tool cost event. One model response (one interaction
/// round) can produce up to three events per tool call: the call is
/// `proposed` by the model, then either `denied` before dispatch (prepare
/// failure, permission/hook denial, cancellation, followup, batch skip) or
/// `completed` by a real dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolStage {
    Proposed,
    Denied,
    Completed,
}

impl ToolStage {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Denied => "denied",
            Self::Completed => "completed",
        }
    }
}

/// Map a prepare-phase [`ToolLoop`] denial onto the closed denial-code
/// vocabulary and its cost outcome. Pure so the mapping is unit-testable
/// without driving a turn; the denial reason text itself never enters the
/// event (callers hash it into `receipt_hash`).
///
/// `prepare_error` / `batch_cancelled` are not `ToolLoop` variants — the
/// caller passes those constants directly at their emit sites.
pub(in super::super) fn denial_code_for_tool_loop(
    tool_loop: &ToolLoop,
) -> (&'static str, CostOutcome) {
    match tool_loop {
        ToolLoop::PermissionReject { .. } => ("permission_denied", CostOutcome::Error),
        ToolLoop::HookDenied { .. } => ("hook_denied", CostOutcome::Error),
        ToolLoop::Cancelled => ("cancelled", CostOutcome::Cancelled),
        ToolLoop::FollowupMessage(_) => ("followup", CostOutcome::Cancelled),
        ToolLoop::NonExistingTool => ("invalid_tool", CostOutcome::Error),
        ToolLoop::ToolParsingError => ("parse_error", CostOutcome::Error),
        // A prepare-phase `Continue` (plan-mode edit gate, exit-plan-mode
        // bounce-back) never reached dispatch: the call was denied at
        // preparation and the turn continues with a synthetic result.
        ToolLoop::Continue => ("prepare_error", CostOutcome::Error),
    }
}

/// Shared builder for the three tool lifecycle stages. All stages share one
/// key set; `tool_stage` selects the phase. `receipt` is the completed
/// stage's tool output (hashed) or the denied stage's denial reason (hashed);
/// `duration_ms` is completed-only and `denial_code` denied-only.
///
/// Phase 0 raw-vs-model-visible measurement rides the same closed key set:
/// `raw_bytes` / `raw_tokens_estimated` / `raw_measurement_source` /
/// `model_visible_bytes` / `model_visible_tokens_estimated` / `saved_bytes` /
/// `terminal_capture` / `reducer_decision` / `fallback_reason` / `evidence_id`.
/// Everything typed rides the single `measurement` argument; non-completed
/// stages pass `None` so the key set never drifts and the typed annotations can
/// never be an arbitrary string.
#[allow(clippy::too_many_arguments)]
fn tool_stage_event(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    stage: ToolStage,
    outcome: CostOutcome,
    duration_ms: Option<u64>,
    receipt: Option<&[u8]>,
    denial_code: Option<&str>,
    measurement: Option<&ToolResultMeasurement>,
    sequence: u64,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> Option<serde_json::Value> {
    let task_id = task_id?;
    // Tool-phase events must stay attributable: without both the interaction
    // round and the model request that produced the call there is nothing
    // linking this stage to a round, so no event is emitted at all.
    let interaction_round_id = interaction_round_id?;
    let parent_request_id = parent_request_id?;
    let raw_bytes = measurement.and_then(|m| m.raw_bytes);
    let stage_evidence = measurement.map(|m| &m.stage_evidence);
    let terminal_capture = measurement
        .and_then(|m| m.terminal_capture.as_ref())
        .map(|capture| {
            // Hashes/counts/booleans only — never captured text or error
            // window previews.
            serde_json::json!({
                "capture_hash": capture.capture_hash,
                "capture_bytes": capture.capture_bytes,
                "capture_complete": capture.capture_complete,
                "retained_bytes": capture.retained_bytes,
                "omitted_ranges_count": capture.omitted_ranges_count,
                "evidence_incomplete": capture.evidence_incomplete,
            })
        });
    Some(serde_json::json!({
        "event": DETAIL_EVENT,
        "schema_version": 1,
        "event_id": format!("tool:{tool_call_id}:{}:{sequence}", stage.as_str()),
        "session_id": session_id,
        "task_id": task_id,
        "request_id": null,
        "tool_call_id": tool_call_id,
        "observation_id": null,
        "parent_request_id": parent_request_id,
        "interaction_round_id": interaction_round_id,
        "sequence": sequence,
        "retry_index": null,
        "attempt_index": null,
        "phase": "tool",
        "tool_stage": stage.as_str(),
        "outcome": outcome.as_str(),
        "retry_of": null,
        "duration_ms": duration_ms,
        "usage_source": null,
        "request_usage": request_usage(None),
        "tool_name": tool_name,
        "receipt_hash": receipt.map(|receipt| format!("{:x}", Sha256::digest(receipt))),
        "denial_code": denial_code,
        "raw_bytes": raw_bytes,
        "raw_tokens_estimated": raw_bytes.map(|raw| super::raw_tokens_estimate(raw)),
        "raw_measurement_source": measurement.map(|m| m.raw_measurement_source.as_str()),
        "model_visible_bytes": measurement.map(|m| m.model_visible_bytes),
        "model_visible_tokens_estimated": measurement.map(|m| m.model_visible_tokens),
        "saved_bytes": measurement.and_then(|m| m.saved_bytes()),
        "terminal_capture": terminal_capture,
        "reducer_decision": stage_evidence
            .and_then(|e| e.reducer_decision)
            .map(ReducerDecision::as_str),
        "fallback_reason": stage_evidence
            .and_then(|e| e.fallback_reason)
            .map(ToolFallbackReason::as_str),
        "evidence_id": stage_evidence.and_then(|e| e.evidence_id.as_deref()),
    }))
}

/// `completed` stage: one real tool dispatch finished. Only the receipt hash
/// is retained; the raw-vs-model-visible measurement fields carry the Phase 0
/// ledger for this dispatch.
#[allow(clippy::too_many_arguments)]
pub(super) fn tool_detail_event(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    outcome: CostOutcome,
    duration_ms: u64,
    receipt: &[u8],
    measurement: Option<&ToolResultMeasurement>,
    sequence: u64,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> Option<serde_json::Value> {
    tool_stage_event(
        session_id,
        task_id,
        tool_call_id,
        tool_name,
        ToolStage::Completed,
        outcome,
        Some(duration_ms),
        Some(receipt),
        None,
        measurement,
        sequence,
        interaction_round_id,
        parent_request_id,
    )
}

/// `proposed` stage: the model just produced this tool call, before any
/// prepare/dispatch work. Nothing executed yet, so outcome is `ok` with null
/// duration / receipt / denial fields.
#[allow(clippy::too_many_arguments)]
pub(super) fn tool_proposed_event(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    sequence: u64,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> Option<serde_json::Value> {
    tool_stage_event(
        session_id,
        task_id,
        tool_call_id,
        tool_name,
        ToolStage::Proposed,
        CostOutcome::Ok,
        None,
        None,
        None,
        None,
        sequence,
        interaction_round_id,
        parent_request_id,
    )
}

/// `denied` stage: the call never reached dispatch. Only `sha256(reason)` is
/// retained in `receipt_hash` — the reason text itself never enters the event.
#[allow(clippy::too_many_arguments)]
pub(super) fn tool_denied_event(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    denial_code: &str,
    reason: &str,
    outcome: CostOutcome,
    sequence: u64,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> Option<serde_json::Value> {
    tool_stage_event(
        session_id,
        task_id,
        tool_call_id,
        tool_name,
        ToolStage::Denied,
        outcome,
        None,
        Some(reason.as_bytes()),
        Some(denial_code),
        None,
        sequence,
        interaction_round_id,
        parent_request_id,
    )
}

/// Shared attribution guard for the three tool stages: a tool event that
/// cannot name its round and the model request that produced it is skipped
/// with a warning instead of being logged with null association fields.
fn tool_event_attribution_present(
    session_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> bool {
    let missing_round = interaction_round_id.is_none();
    let missing_parent = parent_request_id.is_none();
    if missing_round || missing_parent {
        tracing::warn!(
            session_id,
            tool_call_id,
            tool_name,
            missing_interaction_round_id = missing_round,
            missing_parent_request_id = missing_parent,
            "skipping tool cost detail: a tool event requires both \
             interaction_round_id and parent_request_id"
        );
        return false;
    }
    true
}

/// Log a built tool event; a `None` build means the current task id was
/// unavailable, which is warned rather than synthesized.
///
/// The remaining arguments are the aggregator feed: they ride the same
/// attribution and task-id guards as the event itself, so a skipped event is
/// never counted by the aggregate (the two stay reconcilable).
///
/// Returns `true` exactly when the event was recorded (stage counted + log
/// line emitted), so callers that add further aggregate families (duration,
/// result measurement) gate them on the same decision.
#[allow(clippy::too_many_arguments)]
fn log_tool_event(
    session_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    event: Option<serde_json::Value>,
    aggregator: &super::SessionCostAggregator,
    stage: ToolStage,
    outcome: CostOutcome,
    denial_code: Option<&str>,
    interaction_round_id: Option<&str>,
    sequence: u64,
) -> bool {
    let Some(event) = event else {
        tracing::warn!(
            session_id,
            tool_call_id,
            tool_name,
            "skipping tool cost detail: current task id unavailable"
        );
        return false;
    };
    aggregator.record_tool_stage(stage, outcome, denial_code, interaction_round_id, sequence);
    cf_telemetry::unified_log::info(DETAIL_EVENT, Some(session_id), Some(event));
    true
}

/// Emit the `proposed` stage: the model just produced this tool call, before
/// any prepare/dispatch work. Outcome is `ok` (the call itself is valid model
/// output); duration/receipt stay null because nothing ran yet.
///
/// `interaction_round_id` is the round of the model response that produced the
/// call (`round:<request_id>`); `parent_request_id` is that response's sampler
/// request id. Both ids are mandatory — a call that cannot name its round and
/// the request that produced it is skipped with a warning.
///
/// `aggregator` is this actor's in-memory [`SessionCostAggregator`], fed from
/// the same values as the event at the same moment.
pub(in super::super) fn emit_tool_proposed(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
    aggregator: &super::SessionCostAggregator,
) {
    if !tool_event_attribution_present(
        session_id,
        tool_call_id,
        tool_name,
        interaction_round_id,
        parent_request_id,
    ) {
        return;
    }
    let sequence = next_sequence();
    log_tool_event(
        session_id,
        tool_call_id,
        tool_name,
        tool_proposed_event(
            session_id,
            task_id,
            tool_call_id,
            tool_name,
            sequence,
            interaction_round_id,
            parent_request_id,
        ),
        aggregator,
        ToolStage::Proposed,
        CostOutcome::Ok,
        None,
        interaction_round_id,
        sequence,
    );
}

/// Emit the `denied` stage: the call never reached dispatch (prepare failure,
/// permission/hook denial, cancellation, followup, batch skip). Only
/// `sha256(reason)` is logged — the reason text never enters the event.
///
/// `aggregator` is this actor's in-memory [`SessionCostAggregator`]; the denial
/// code joins its histogram, the reason text never does.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn emit_tool_denied(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    denial_code: &str,
    reason: &str,
    outcome: CostOutcome,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
    aggregator: &super::SessionCostAggregator,
) {
    if !tool_event_attribution_present(
        session_id,
        tool_call_id,
        tool_name,
        interaction_round_id,
        parent_request_id,
    ) {
        return;
    }
    let sequence = next_sequence();
    log_tool_event(
        session_id,
        tool_call_id,
        tool_name,
        tool_denied_event(
            session_id,
            task_id,
            tool_call_id,
            tool_name,
            denial_code,
            reason,
            outcome,
            sequence,
            interaction_round_id,
            parent_request_id,
        ),
        aggregator,
        ToolStage::Denied,
        outcome,
        Some(denial_code),
        interaction_round_id,
        sequence,
    );
}

/// Emit one completed tool dispatch (`completed` stage). Only the receipt hash
/// is retained.
///
/// `interaction_round_id` is the round of the model response that produced the
/// call (`round:<request_id>`); `parent_request_id` is that response's sampler
/// request id. `request_id` stays null: a tool dispatch is not a model request.
/// Both ids are mandatory — a dispatch that cannot name its round and the
/// request that produced it is skipped with a warning instead of being logged
/// with null association fields.
///
/// `aggregator` is this actor's in-memory [`SessionCostAggregator`]; the
/// completed-stage count, the success-rate numerator, the raw-vs-model-visible
/// ledger and the duration shape all come from here.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn emit_tool_detail(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    outcome: CostOutcome,
    duration_ms: u64,
    receipt: &[u8],
    measurement: ToolResultMeasurement,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
    aggregator: &super::SessionCostAggregator,
) {
    if !tool_event_attribution_present(
        session_id,
        tool_call_id,
        tool_name,
        interaction_round_id,
        parent_request_id,
    ) {
        return;
    }
    let sequence = next_sequence();
    let recorded = log_tool_event(
        session_id,
        tool_call_id,
        tool_name,
        tool_detail_event(
            session_id,
            task_id,
            tool_call_id,
            tool_name,
            outcome,
            duration_ms,
            receipt,
            Some(&measurement),
            sequence,
            interaction_round_id,
            parent_request_id,
        ),
        aggregator,
        ToolStage::Completed,
        outcome,
        None,
        interaction_round_id,
        sequence,
    );
    // Duration shape and the raw-vs-model-visible ledger ride the same dispatch
    // as the completed-stage counter, so the aggregate and the point events
    // stay one accounting path — including the skip: when the event could not
    // be built (e.g. no task id) the dispatch is not counted here either, so
    // the aggregate never diverges from the unified log.
    if recorded {
        aggregator.record_tool_duration(duration_ms, sequence);
        aggregator.record_tool_result_measurement(&measurement, sequence);
    }
}

#[cfg(test)]
#[path = "cost_events_tool_tests.rs"]
mod tests;
