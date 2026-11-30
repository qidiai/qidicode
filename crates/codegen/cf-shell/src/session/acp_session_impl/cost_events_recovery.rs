//! Shell-visible fallback/rework cost events (compaction / auth-refresh
//! resubmit) emitted through the existing unified log.
//!
//! Child module of [`super`] (`cost_events`): it reuses the shared vocabulary
//! ([`CostOutcome`], `DETAIL_EVENT`, `request_usage`, `next_sequence`,
//! `interaction_round_id`) and its entry point plus closed enums are
//! re-exported by the parent, so callers keep addressing them as
//! `cost_events::emit_rework` / `cost_events::ReworkKind`.
//!
//! Scope: the shell-visible recovery paths of
//! `sampler_turn::run_turn_via_sampler` — compaction resubmit after a
//! context-length failure and auth-refresh resubmit after a 401. The
//! sampler-internal model failover is a separate, currently invisible source
//! and deliberately stays out of this module.
//!
//! Privacy: the event carries ids and the closed reason vocabulary only — no
//! error message, prompt text, token counts or secrets.

use super::*;

/// Which shell-visible recovery resubmitted the failed request. Closed
/// vocabulary: a new recovery path must add a variant here (with its reason
/// code) instead of passing free-form strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ReworkKind {
    /// Context-length failure: the conversation was compacted and the request
    /// resubmitted against the compacted history.
    CompactionResubmit,
    /// Auth 401: credentials were refreshed (devbox re-mint / OIDC refresh)
    /// and the request resubmitted once with the fresh token.
    AuthRefreshResubmit,
}

impl ReworkKind {
    pub(in super::super) const fn as_str(self) -> &'static str {
        match self {
            Self::CompactionResubmit => "compaction_resubmit",
            Self::AuthRefreshResubmit => "auth_refresh_resubmit",
        }
    }

    /// The one legal reason code for this kind. Derived here (not passed by
    /// the caller) so an illegal kind/reason combination — e.g.
    /// `CompactionResubmit` + `Auth401` — cannot be constructed.
    pub(in super::super) const fn reason_code(self) -> ReworkReason {
        match self {
            Self::CompactionResubmit => ReworkReason::ContextLength,
            Self::AuthRefreshResubmit => ReworkReason::Auth401,
        }
    }
}

/// Closed reason-code vocabulary. Exactly one legal code per [`ReworkKind`],
/// derived via [`ReworkKind::reason_code`] — an illegal kind/reason
/// combination cannot be constructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ReworkReason {
    /// The failed request exceeded the model context window.
    ContextLength,
    /// The failed request was rejected with an auth 401.
    Auth401,
}

impl ReworkReason {
    pub(in super::super) const fn as_str(self) -> &'static str {
        match self {
            Self::ContextLength => "context_length",
            Self::Auth401 => "auth_401",
        }
    }
}

/// Build one `phase="fallback"` rework detail event for a request that failed
/// and was resubmitted after a shell-visible recovery. `retry_of` names the
/// failed request this event retries; the round stays
/// `round:<request_id>` so the rework joins the same interaction round as the
/// failure it recovers from.
///
/// `None` means the current task id was unavailable — the caller must skip
/// the event rather than attribute it to the session alone.
///
/// `pub(super)`: the contract-projection tests (`cost_events_contract_tests`)
/// build this payload directly to assert the shell→cf-log contract; the
/// production surface stays `emit_rework`.
pub(super) fn rework_detail_event(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    kind: ReworkKind,
    sequence: u64,
) -> Option<serde_json::Value> {
    let task_id = task_id?;
    Some(serde_json::json!({
        "event": DETAIL_EVENT,
        "schema_version": 1,
        "event_id": format!("rework:{request_id}:{}:{sequence}", kind.as_str()),
        "session_id": session_id,
        "task_id": task_id,
        "request_id": request_id,
        "tool_call_id": null,
        "observation_id": null,
        "parent_request_id": null,
        "interaction_round_id": interaction_round_id(request_id),
        "sequence": sequence,
        "retry_index": null,
        "attempt_index": null,
        "phase": "fallback",
        "outcome": CostOutcome::Ok.as_str(),
        "retry_of": request_id,
        "duration_ms": null,
        "usage_source": null,
        "request_usage": request_usage(None),
        "tool_name": null,
        "receipt_hash": null,
        "rework_kind": kind.as_str(),
        "reason_code": kind.reason_code().as_str(),
    }))
}

/// Emit one fallback/rework cost event: a failed request that a shell-visible
/// recovery (compaction / auth refresh) resubmitted. Outcome is `ok` — the
/// recovery succeeded and decided the resubmit; `duration_ms` / usage stay
/// null because the resubmitted attempt is a separate sampler request that
/// emits its own events. Missing task context is warned and skipped, never
/// synthesized.
///
/// `aggregator` is this actor's in-memory [`SessionCostAggregator`]; only
/// `phase="fallback"` records are fed here, so `rework_count` never double
/// counts a retry that also carries `retry_of`.
pub(in super::super) fn emit_rework(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    kind: ReworkKind,
    aggregator: &super::SessionCostAggregator,
) {
    let sequence = next_sequence();
    let Some(event) = rework_detail_event(session_id, task_id, request_id, kind, sequence) else {
        tracing::warn!(
            session_id,
            request_id,
            rework_kind = kind.as_str(),
            "skipping rework cost detail: current task id unavailable"
        );
        return;
    };
    aggregator.record_rework(sequence);
    cf_telemetry::unified_log::info(DETAIL_EVENT, Some(session_id), Some(event));
}

#[cfg(test)]
#[path = "cost_events_recovery_tests.rs"]
mod tests;
