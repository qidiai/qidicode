//! Fallback/rework cost-event tests (child of `cost_events_recovery`).
//!
//! Split alongside the emitter code: the schema, event id, round/parent
//! linkage, null-field contract and the fail-closed task-id rule are tested
//! next to their definition.

use super::*;

fn sorted_keys(event: &serde_json::Value) -> Vec<&str> {
    let mut keys = event
        .as_object()
        .expect("event must be an object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    keys.sort_unstable();
    keys
}

/// Both recovery kinds share one schema; only `rework_kind` / `reason_code`
/// and the event id differ.
fn assert_rework_contract(kind: ReworkKind) {
    let event = rework_detail_event("s", Some("t"), "r", kind, 5)
        .expect("task id present must build an event");

    assert_eq!(event["event"], DETAIL_EVENT);
    assert_eq!(event["schema_version"], 1);
    assert_eq!(event["event_id"], format!("rework:r:{}:5", kind.as_str()));
    assert_eq!(event["session_id"], "s");
    assert_eq!(event["task_id"], "t");
    assert_eq!(event["request_id"], "r");

    // Round/parent linkage: the rework joins the failed request's round and
    // names it via `retry_of`; it is not a child of another request.
    assert_eq!(event["interaction_round_id"], "round:r");
    assert_eq!(event["retry_of"], "r");
    assert_eq!(event["parent_request_id"], serde_json::Value::Null);
    assert_eq!(event["retry_index"], serde_json::Value::Null);
    assert_eq!(event["attempt_index"], serde_json::Value::Null);

    assert_eq!(event["phase"], "fallback");
    assert_eq!(event["outcome"], "ok");
    assert_eq!(event["rework_kind"], kind.as_str());
    assert_eq!(event["reason_code"], kind.reason_code().as_str());

    // No attempt ran yet under this event: duration and usage stay null.
    assert_eq!(event["duration_ms"], serde_json::Value::Null);
    assert_eq!(event["usage_source"], serde_json::Value::Null);
    assert_eq!(
        event["request_usage"],
        serde_json::json!({
            "input_tokens": null,
            "cached_input_tokens": null,
            "output_tokens": null,
            "total_tokens": null,
        })
    );

    // Tool fields all null: a rework is not a tool call.
    assert_eq!(event["tool_call_id"], serde_json::Value::Null);
    assert_eq!(event["observation_id"], serde_json::Value::Null);
    assert_eq!(event["tool_name"], serde_json::Value::Null);
    assert_eq!(event["receipt_hash"], serde_json::Value::Null);

    // The event carries ids and the closed reason vocabulary only — no error
    // message, prompt text, token counts or secrets anywhere in the payload.
    assert_eq!(
        sorted_keys(&event),
        vec![
            "attempt_index",
            "duration_ms",
            "event",
            "event_id",
            "interaction_round_id",
            "observation_id",
            "outcome",
            "parent_request_id",
            "phase",
            "reason_code",
            "receipt_hash",
            "request_id",
            "request_usage",
            "retry_index",
            "retry_of",
            "rework_kind",
            "schema_version",
            "sequence",
            "session_id",
            "task_id",
            "tool_call_id",
            "tool_name",
            "usage_source",
        ]
    );
}

#[test]
fn compaction_rework_event_matches_contract() {
    assert_rework_contract(ReworkKind::CompactionResubmit);
}

#[test]
fn auth_refresh_rework_event_matches_contract() {
    assert_rework_contract(ReworkKind::AuthRefreshResubmit);
}

/// Closed vocabularies: illegal kind/reason strings cannot be constructed
/// (they are enum variants), the wire values are pinned here, and each kind
/// derives exactly one legal reason code — an illegal kind/reason
/// combination cannot be constructed.
#[test]
fn rework_kind_and_reason_are_closed_vocabularies() {
    assert_eq!(
        ReworkKind::CompactionResubmit.as_str(),
        "compaction_resubmit"
    );
    assert_eq!(
        ReworkKind::AuthRefreshResubmit.as_str(),
        "auth_refresh_resubmit"
    );
    assert_eq!(ReworkReason::ContextLength.as_str(), "context_length");
    assert_eq!(ReworkReason::Auth401.as_str(), "auth_401");
    assert_eq!(
        ReworkKind::CompactionResubmit.reason_code(),
        ReworkReason::ContextLength
    );
    assert_eq!(
        ReworkKind::AuthRefreshResubmit.reason_code(),
        ReworkReason::Auth401
    );
}

/// Fail-closed: without the current task id no event is built, so the rework
/// is never misattributed to the session alone.
#[test]
fn missing_task_id_builds_no_rework_event() {
    assert!(
        rework_detail_event("session-only", None, "r", ReworkKind::CompactionResubmit, 1).is_none()
    );
    assert!(
        rework_detail_event(
            "session-only",
            None,
            "r",
            ReworkKind::AuthRefreshResubmit,
            1,
        )
        .is_none()
    );
}
