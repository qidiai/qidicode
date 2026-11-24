//! Compaction cost-event tests (child of `cost_events_compaction`).
//!
//! Split alongside the emitter code: the schema, event id, estimate usage,
//! parent/round linkage, null-field contract and the fail-closed rules
//! (missing task id, empty request/observation identity) are tested next to
//! their definition.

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

fn event(
    task_id: Option<&str>,
    request_id: &str,
    observation_id: &str,
    parent_request_id: Option<&str>,
) -> serde_json::Value {
    compaction_detail_event(
        "s",
        task_id,
        request_id,
        observation_id,
        parent_request_id,
        4321,
        5,
    )
    .expect("valid identities must build an event")
}

/// One schema for every compaction request: only the identity linkage
/// (`request_id` / `observation_id` / `parent_request_id` /
/// `interaction_round_id`) varies with the caller's context.
#[test]
fn compaction_event_matches_contract() {
    let event = event(Some("t"), "compact-abc", "obs-1", None);

    assert_eq!(event["event"], DETAIL_EVENT);
    assert_eq!(DETAIL_EVENT, "harness.task.cost.detail");
    assert_eq!(event["schema_version"], 1);
    assert_eq!(event["event_id"], "compaction:obs-1:5");
    assert_eq!(event["session_id"], "s");
    assert_eq!(event["task_id"], "t");
    assert_eq!(event["request_id"], "compact-abc");
    assert_eq!(event["observation_id"], "obs-1");

    // Phase/outcome: the request was issued; this is not a compaction
    // success judgement.
    assert_eq!(event["phase"], "compaction");
    assert_eq!(event["outcome"], CostOutcome::Ok.as_str());
    assert_eq!(event["outcome"], "ok");

    // No attempt metadata exists for a request that has only been issued.
    assert_eq!(event["duration_ms"], serde_json::Value::Null);
    assert_eq!(event["retry_of"], serde_json::Value::Null);
    assert_eq!(event["retry_index"], serde_json::Value::Null);
    assert_eq!(event["attempt_index"], serde_json::Value::Null);

    // Estimate accounting: the payload-tap section estimate is the only
    // usage figure; cached/output stay null (raw-stream path, no provider
    // usage join).
    assert_eq!(event["usage_source"], "estimate");
    assert_eq!(
        event["request_usage"],
        serde_json::json!({
            "input_tokens": 4321,
            "cached_input_tokens": null,
            "output_tokens": null,
            "total_tokens": 4321,
        })
    );

    // Tool fields all null: a compaction is not a tool call.
    assert_eq!(event["tool_call_id"], serde_json::Value::Null);
    assert_eq!(event["tool_name"], serde_json::Value::Null);
    assert_eq!(event["receipt_hash"], serde_json::Value::Null);

    // Ids and the closed vocabularies only — no prompt, summary, error text
    // or secrets anywhere in the payload.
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
            "receipt_hash",
            "request_id",
            "request_usage",
            "retry_index",
            "retry_of",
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

/// Without a parent request the compaction opens no interaction round.
#[test]
fn missing_parent_leaves_round_null() {
    let event = event(Some("t"), "compact-abc", "obs-1", None);
    assert_eq!(event["parent_request_id"], serde_json::Value::Null);
    assert_eq!(event["interaction_round_id"], serde_json::Value::Null);
}

/// With a parent request the compaction joins that request's round, using
/// the same `round:<request_id>` key the sampler events carry.
#[test]
fn parent_request_joins_its_round() {
    let event = event(Some("t"), "compact-abc", "obs-1", Some("req-parent"));
    assert_eq!(event["parent_request_id"], "req-parent");
    assert_eq!(event["interaction_round_id"], "round:req-parent");
    assert_eq!(interaction_round_id("req-parent"), "round:req-parent");
}

/// The estimate travels into input/total untouched, including zero.
#[test]
fn estimate_tokens_feed_input_and_total() {
    for est in [0u64, 1, 12_345] {
        let event = compaction_detail_event("s", Some("t"), "r", "o", None, est, 1)
            .expect("valid identities must build an event");
        assert_eq!(event["request_usage"]["input_tokens"], est);
        assert_eq!(event["request_usage"]["total_tokens"], est);
        assert_eq!(
            event["request_usage"]["cached_input_tokens"],
            serde_json::Value::Null
        );
        assert_eq!(
            event["request_usage"]["output_tokens"],
            serde_json::Value::Null
        );
    }
}

/// Fail-closed: without the current task id no event is built, so the
/// compaction request is never misattributed to the session alone.
#[test]
fn missing_task_id_builds_no_event() {
    assert!(
        compaction_detail_event("session-only", None, "compact-abc", "obs-1", None, 10, 1)
            .is_none()
    );
    assert!(
        compaction_detail_event(
            "session-only",
            None,
            "compact-abc",
            "obs-1",
            Some("p"),
            10,
            1
        )
        .is_none()
    );
}

/// Fail-closed: an empty request or observation identity is refused rather
/// than emitting a ledger row that cannot be correlated.
#[test]
fn empty_identities_build_no_event() {
    assert!(compaction_detail_event("s", Some("t"), "", "obs-1", None, 10, 1).is_none());
    assert!(compaction_detail_event("s", Some("t"), "compact-abc", "", None, 10, 1).is_none());
    assert!(compaction_detail_event("s", Some("t"), "", "", None, 10, 1).is_none());
}
