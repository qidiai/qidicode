//! Request-level sampler cost events emitted through the existing unified log.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cf_sampler::InferenceLatencyStats;
use cf_sampling_types::conversation::TokenUsage;

const DETAIL_EVENT: &str = "harness.task.cost.detail";
const METRICS_EVENT: &str = "harness.task.cost.sampler_metrics";
const METRICS_SOURCE: &str = "cf_sampler.metrics.attempts";
const METRICS_PROVENANCE: &str = "sampler_turn.rs:run_turn_via_sampler";

static SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn next_sequence() -> u64 {
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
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

fn sampler_detail_event(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    outcome: &str,
    usage: Option<&TokenUsage>,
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
        "sequence": sequence,
        "retry_index": null,
        "attempt_index": null,
        "phase": "sampler",
        "outcome": outcome,
        "retry_of": null,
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
        "sequence": sequence,
        "attempts_total": metrics.attempts,
        "time_to_first_token_ms": metrics.time_to_first_token_ms,
        "metrics_source": METRICS_SOURCE,
        "provenance": METRICS_PROVENANCE,
    }))
}

/// Emit one sampler request's provider usage. Missing task context is skipped
/// rather than misattributing the request to the session.
pub(super) fn emit_sampler_detail(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    outcome: &str,
    usage: Option<&TokenUsage>,
) {
    let Some(event) = sampler_detail_event(
        session_id,
        task_id,
        request_id,
        outcome,
        usage,
        next_sequence(),
    ) else {
        tracing::warn!(
            session_id,
            request_id,
            "skipping sampler cost detail: current task id unavailable"
        );
        return;
    };
    cf_telemetry::unified_log::info(DETAIL_EVENT, Some(session_id), Some(event));
}

/// Emit the sampler's aggregate HTTP-attempt metrics for one logical request.
pub(super) fn emit_sampler_metrics(
    session_id: &str,
    task_id: Option<&str>,
    request_id: &str,
    metrics: &InferenceLatencyStats,
) {
    let Some(event) =
        sampler_metrics_event(session_id, task_id, request_id, metrics, next_sequence())
    else {
        tracing::warn!(
            session_id,
            request_id,
            "skipping sampler metrics: current task id unavailable"
        );
        return;
    };
    cf_telemetry::unified_log::info(METRICS_EVENT, Some(session_id), Some(event));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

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
        let detail = sampler_detail_event("s", Some("t"), "r", "ok", Some(&usage()), 7).unwrap();
        assert_eq!(detail["event_id"], "req:r:sampler:7");
        assert_eq!(detail["event"], DETAIL_EVENT);
        assert_eq!(detail["msg"], serde_json::Value::Null);
        assert_eq!(DETAIL_EVENT, "harness.task.cost.detail");

        let metrics =
            sampler_metrics_event("s", Some("t"), "r", &InferenceLatencyStats::default(), 9)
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
        let event = sampler_detail_event("s", Some("t"), "r", "ok", Some(&usage()), 1).unwrap();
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
        let detail = sampler_detail_event("s", Some("t"), "r", "error", None, 1).unwrap();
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
        assert!(sampler_detail_event("session-only", None, "r", "ok", None, 1).is_none());
        assert!(
            sampler_metrics_event(
                "session-only",
                None,
                "r",
                &InferenceLatencyStats::default(),
                2,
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
        let detail = sampler_detail_event("s", Some("t"), "r", "ok", Some(&usage()), 1).unwrap();
        assert_eq!(
            sorted_keys(&detail),
            vec![
                "attempt_index",
                "duration_ms",
                "event",
                "event_id",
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
            2,
        )
        .unwrap();
        assert_eq!(
            sorted_keys(&metrics),
            vec![
                "attempts_total",
                "event",
                "event_id",
                "metrics_source",
                "provenance",
                "request_id",
                "schema_version",
                "sequence",
                "session_id",
                "task_id",
                "time_to_first_token_ms",
            ]
        );
        assert_eq!(metrics["time_to_first_token_ms"], 42);
    }
}
