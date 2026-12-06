//! Sampler / shared cost-event tests (child of `cost_events`).
//!
//! Split from the pre-split inline `tests` module: sampler detail/metrics and
//! the shared vocabulary (sequence, task id, key sets) stay with the parent
//! module; the tool-stage tests live in `cost_events_tool_tests.rs`.

use super::*;
use std::collections::HashSet;

use super::cost_events_tool::tool_detail_event;

fn usage() -> TokenUsage {
    TokenUsage {
        prompt_tokens: 101,
        cached_prompt_tokens: 23,
        completion_tokens: 17,
        total_tokens: 118,
        reasoning_tokens: 5,
    }
}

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

#[test]
fn event_ids_use_request_phase_and_sequence() {
    let detail = sampler_detail_event(
        "s",
        Some("t"),
        "r",
        CostOutcome::Ok,
        Some(&usage()),
        None,
        None,
        7,
    )
    .unwrap();
    assert_eq!(detail["event_id"], "req:r:sampler:7");
    assert_eq!(detail["event"], DETAIL_EVENT);
    assert_eq!(detail["msg"], serde_json::Value::Null);
    assert_eq!(DETAIL_EVENT, "harness.task.cost.detail");

    let metrics = sampler_metrics_event(
        "s",
        Some("t"),
        "r",
        &InferenceLatencyStats::default(),
        None,
        None,
        9,
    )
    .unwrap();
    assert_eq!(metrics["event_id"], "metrics:r:9");
    assert_eq!(metrics["event"], METRICS_EVENT);
    assert_eq!(METRICS_EVENT, "harness.task.cost.sampler_metrics");
}

#[test]
fn sequence_is_monotonic_and_unique() {
    let mut previous = 0;
    let mut seen = HashSet::new();
    for _ in 0..128 {
        let sequence = next_sequence();
        assert!(sequence > previous);
        assert!(seen.insert(sequence));
        previous = sequence;
    }
}

#[test]
fn provider_usage_is_mapped_without_reasoning_tokens() {
    let event = sampler_detail_event(
        "s",
        Some("t"),
        "r",
        CostOutcome::Ok,
        Some(&usage()),
        None,
        None,
        1,
    )
    .unwrap();
    assert_eq!(event["usage_source"], "provider");
    assert_eq!(
        event["request_usage"],
        serde_json::json!({
            "input_tokens": 101,
            "cached_input_tokens": 23,
            "output_tokens": 17,
            "total_tokens": 118,
        })
    );
}

#[test]
fn missing_usage_and_ttft_remain_null() {
    let detail =
        sampler_detail_event("s", Some("t"), "r", CostOutcome::Error, None, None, None, 1).unwrap();
    assert_eq!(detail["usage_source"], serde_json::Value::Null);
    assert_eq!(
        detail["request_usage"],
        serde_json::json!({
            "input_tokens": null,
            "cached_input_tokens": null,
            "output_tokens": null,
            "total_tokens": null,
        })
    );

    let metrics = sampler_metrics_event(
        "s",
        Some("t"),
        "r",
        &InferenceLatencyStats {
            attempts: 2,
            ..InferenceLatencyStats::default()
        },
        None,
        None,
        2,
    )
    .unwrap();
    assert_eq!(metrics["attempts_total"], 2);
    assert_eq!(metrics["time_to_first_token_ms"], serde_json::Value::Null);
    assert_eq!(metrics["metrics_source"], METRICS_SOURCE);
    assert_eq!(metrics["provenance"], METRICS_PROVENANCE);
}

#[test]
fn missing_task_id_is_never_synthesized() {
    assert!(
        sampler_detail_event(
            "session-only",
            None,
            "r",
            CostOutcome::Ok,
            None,
            None,
            None,
            1
        )
        .is_none()
    );
    assert!(
        sampler_metrics_event(
            "session-only",
            None,
            "r",
            &InferenceLatencyStats::default(),
            None,
            None,
            2,
        )
        .is_none()
    );
    assert!(
        tool_detail_event(
            "session-only",
            None,
            "call-1",
            "read_file",
            CostOutcome::Ok,
            3,
            b"receipt",
            None,
            4,
            Some("round:req-1"),
            Some("req-1"),
        )
        .is_none()
    );
}

#[test]
fn current_task_id_handles_absent_and_poisoned_state() {
    let current = Arc::new(Mutex::new(Some("task-1".to_string())));
    assert_eq!(current_task_id(&current).as_deref(), Some("task-1"));
    *current.lock().unwrap() = None;
    assert_eq!(current_task_id(&current), None);

    let poisoned = Arc::new(Mutex::new(Some("task-2".to_string())));
    let poison_target = Arc::clone(&poisoned);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = poison_target.lock().unwrap();
        panic!("poison current_task_id for test");
    }));
    assert_eq!(current_task_id(&poisoned), None);
}

#[test]
fn events_contain_only_cost_metadata() {
    let detail = sampler_detail_event(
        "s",
        Some("t"),
        "r",
        CostOutcome::Ok,
        Some(&usage()),
        None,
        None,
        1,
    )
    .unwrap();
    assert_eq!(
        sorted_keys(&detail),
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

    let metrics = sampler_metrics_event(
        "s",
        Some("t"),
        "r",
        &InferenceLatencyStats {
            attempts: 3,
            time_to_first_token_ms: Some(42),
            ..InferenceLatencyStats::default()
        },
        None,
        None,
        2,
    )
    .unwrap();
    assert_eq!(
        sorted_keys(&metrics),
        vec![
            "attempts_total",
            "event",
            "event_id",
            "interaction_round_id",
            "metrics_source",
            "outcome",
            "phase",
            "provenance",
            "request_id",
            "retry_index",
            "retry_of",
            "schema_version",
            "sequence",
            "session_id",
            "task_id",
            "time_to_first_token_ms",
        ]
    );
    assert_eq!(metrics["time_to_first_token_ms"], 42);
}

/// One model response = one round: the sampler detail and metrics of the
/// same request carry the identical `round:<request_id>`, and the sampler
/// event itself has no parent request.
#[test]
fn sampler_events_share_one_round_per_request() {
    let request_id = "req-abc";
    let detail = sampler_detail_event(
        "s",
        Some("t"),
        request_id,
        CostOutcome::Ok,
        Some(&usage()),
        None,
        None,
        1,
    )
    .unwrap();
    let metrics = sampler_metrics_event(
        "s",
        Some("t"),
        request_id,
        &InferenceLatencyStats::default(),
        None,
        None,
        2,
    )
    .unwrap();
    assert_eq!(interaction_round_id(request_id), "round:req-abc");
    assert_eq!(detail["interaction_round_id"], "round:req-abc");
    assert_eq!(metrics["interaction_round_id"], "round:req-abc");
    assert_eq!(detail["request_id"], request_id);
    assert_eq!(metrics["request_id"], request_id);
    assert_eq!(detail["parent_request_id"], serde_json::Value::Null);
}

/// A resubmitted request (compaction / auth-refresh recovery) carries its
/// retry linkage on both sampler events, while still opening its own
/// interaction round: `retry_of` chains back to the failed request, the
/// round stays `round:<new request id>`.
#[test]
fn resubmitted_request_events_carry_retry_linkage() {
    let detail = sampler_detail_event(
        "s",
        Some("t"),
        "req-new",
        CostOutcome::Ok,
        Some(&usage()),
        Some("req-failed"),
        Some(1),
        3,
    )
    .unwrap();
    assert_eq!(detail["retry_of"], "req-failed");
    assert_eq!(detail["retry_index"], 1);
    assert_eq!(detail["interaction_round_id"], "round:req-new");
    assert_eq!(detail["request_id"], "req-new");

    let metrics = sampler_metrics_event(
        "s",
        Some("t"),
        "req-new",
        &InferenceLatencyStats::default(),
        Some("req-failed"),
        Some(2),
        4,
    )
    .unwrap();
    assert_eq!(metrics["retry_of"], "req-failed");
    assert_eq!(metrics["retry_index"], 2);
    assert_eq!(metrics["interaction_round_id"], "round:req-new");
}

/// An ordinary (non-retry) request keeps both retry fields null, so a plain
/// turn's sampler events never fabricate a retry chain.
#[test]
fn ordinary_request_events_have_null_retry_fields() {
    let detail = sampler_detail_event(
        "s",
        Some("t"),
        "req-plain",
        CostOutcome::Ok,
        Some(&usage()),
        None,
        None,
        5,
    )
    .unwrap();
    assert_eq!(detail["retry_of"], serde_json::Value::Null);
    assert_eq!(detail["retry_index"], serde_json::Value::Null);

    let metrics = sampler_metrics_event(
        "s",
        Some("t"),
        "req-plain",
        &InferenceLatencyStats::default(),
        None,
        None,
        6,
    )
    .unwrap();
    assert_eq!(metrics["retry_of"], serde_json::Value::Null);
    assert_eq!(metrics["retry_index"], serde_json::Value::Null);
}
