//! Request-level sampler and tool-dispatch cost events emitted through the existing unified log.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cf_sampler::InferenceLatencyStats;
use cf_sampling_types::conversation::TokenUsage;
use cf_tool_runtime::ToolErrorKind;
use sha2::{Digest, Sha256};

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
        "retry_index": null,
        "attempt_index": null,
        "phase": "sampler",
        "outcome": outcome.as_str(),
        "retry_of": null,
        "duration_ms": null,
        "usage_source": usage.map(|_| "provider"),
        "request_usage": request_usage(usage),
        "tool_name": null,
        "receipt_hash": null,
    }))
}

fn tool_detail_event(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    outcome: CostOutcome,
    duration_ms: u64,
    receipt: &[u8],
    sequence: u64,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> Option<serde_json::Value> {
    let task_id = task_id?;
    // Tool-phase events must stay attributable: without both the interaction
    // round and the model request that produced the call there is nothing
    // linking this dispatch to a round, so no event is emitted at all.
    let interaction_round_id = interaction_round_id?;
    let parent_request_id = parent_request_id?;
    Some(serde_json::json!({
        "event": DETAIL_EVENT,
        "schema_version": 1,
        "event_id": format!("tool:{tool_call_id}:tool:{sequence}"),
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
        "outcome": outcome.as_str(),
        "retry_of": null,
        "duration_ms": duration_ms,
        "usage_source": null,
        "request_usage": request_usage(None),
        "tool_name": tool_name,
        "receipt_hash": format!("{:x}", Sha256::digest(receipt)),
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
        "interaction_round_id": interaction_round_id(request_id),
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
    outcome: CostOutcome,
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

/// Emit one completed tool dispatch. Only the receipt hash is retained.
///
/// `interaction_round_id` is the round of the model response that produced the
/// call (`round:<request_id>`); `parent_request_id` is that response's sampler
/// request id. `request_id` stays null: a tool dispatch is not a model request.
/// Both ids are mandatory — a dispatch that cannot name its round and the
/// request that produced it is skipped with a warning instead of being logged
/// with null association fields.
pub(super) fn emit_tool_detail(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    outcome: CostOutcome,
    duration_ms: u64,
    receipt: &[u8],
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) {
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
        return;
    }
    let Some(event) = tool_detail_event(
        session_id,
        task_id,
        tool_call_id,
        tool_name,
        outcome,
        duration_ms,
        receipt,
        next_sequence(),
        interaction_round_id,
        parent_request_id,
    ) else {
        tracing::warn!(
            session_id,
            tool_call_id,
            tool_name,
            "skipping tool cost detail: current task id unavailable"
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
    use cf_tools::types::output::{GrepSearchOutput, ToolOutput as ToolsToolOutput, ToolRunResult};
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

    fn tool_result(exit_code: i32) -> ToolRunResult {
        ToolRunResult {
            output: ToolsToolOutput::GrepSearch(GrepSearchOutput {
                stdout: Vec::new(),
                stderr: Vec::new(),
                exit_code,
                match_count: 0,
                file_matches: Vec::new(),
            }),
            prompt_text: "receipt".to_string(),
            effective_tool_name: None,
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
        let detail =
            sampler_detail_event("s", Some("t"), "r", CostOutcome::Ok, Some(&usage()), 7).unwrap();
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
        let event =
            sampler_detail_event("s", Some("t"), "r", CostOutcome::Ok, Some(&usage()), 1).unwrap();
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
            sampler_detail_event("s", Some("t"), "r", CostOutcome::Error, None, 1).unwrap();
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
        assert!(
            sampler_detail_event("session-only", None, "r", CostOutcome::Ok, None, 1).is_none()
        );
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
        assert!(
            tool_detail_event(
                "session-only",
                None,
                "call-1",
                "read_file",
                CostOutcome::Ok,
                3,
                b"receipt",
                4,
                Some("round:req-1"),
                Some("req-1"),
            )
            .is_none()
        );
    }

    /// A tool event without its interaction round is not attributable to any
    /// model response, so no event is produced (null round ids are not logged).
    #[test]
    fn tool_detail_without_interaction_round_is_dropped() {
        assert!(
            tool_detail_event(
                "s",
                Some("t"),
                "call-1",
                "read_file",
                CostOutcome::Ok,
                1,
                b"receipt",
                1,
                None,
                Some("req-1"),
            )
            .is_none(),
            "missing interaction_round_id must suppress the tool event"
        );

        let with_round = tool_detail_event(
            "s",
            Some("t"),
            "call-1",
            "read_file",
            CostOutcome::Ok,
            1,
            b"receipt",
            1,
            Some("round:req-1"),
            Some("req-1"),
        );
        assert!(
            with_round.is_some(),
            "the same call with a round id must still be emitted"
        );
    }

    /// A tool event without the model request that produced it cannot name its
    /// parent, so it is dropped for the same reason.
    #[test]
    fn tool_detail_without_parent_request_is_dropped() {
        assert!(
            tool_detail_event(
                "s",
                Some("t"),
                "call-1",
                "read_file",
                CostOutcome::Ok,
                1,
                b"receipt",
                1,
                Some("round:req-1"),
                None,
            )
            .is_none(),
            "missing parent_request_id must suppress the tool event"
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
        let detail =
            sampler_detail_event("s", Some("t"), "r", CostOutcome::Ok, Some(&usage()), 1).unwrap();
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

    #[test]
    fn tool_detail_has_stable_schema_null_usage_duration_and_receipt_hash() {
        let event = tool_detail_event(
            "session-1",
            Some("task-1"),
            "call-1",
            "read_file",
            CostOutcome::Timeout,
            42,
            b"abc",
            7,
            Some("round:req-1"),
            Some("req-1"),
        )
        .unwrap();
        assert_eq!(event["event"], DETAIL_EVENT);
        assert_eq!(event["schema_version"], 1);
        assert_eq!(event["event_id"], "tool:call-1:tool:7");
        assert_eq!(event["session_id"], "session-1");
        assert_eq!(event["task_id"], "task-1");
        assert_eq!(event["tool_call_id"], "call-1");
        assert_eq!(event["tool_name"], "read_file");
        assert_eq!(event["sequence"], 7);
        assert_eq!(event["phase"], "tool");
        assert_eq!(event["outcome"], "timeout");
        assert_eq!(event["duration_ms"], 42);
        assert_eq!(event["interaction_round_id"], "round:req-1");
        assert_eq!(event["parent_request_id"], "req-1");
        assert_eq!(
            event["receipt_hash"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        for field in [
            "request_id",
            "observation_id",
            "retry_index",
            "attempt_index",
            "retry_of",
            "usage_source",
        ] {
            assert_eq!(event[field], serde_json::Value::Null, "{field}");
        }
        assert_eq!(
            event["request_usage"],
            serde_json::json!({
                "input_tokens": null,
                "cached_input_tokens": null,
                "output_tokens": null,
                "total_tokens": null,
            })
        );
    }

    /// One model response = one round: the sampler detail and metrics of the
    /// same request carry the identical `round:<request_id>`, and the sampler
    /// event itself has no parent request.
    #[test]
    fn sampler_events_share_one_round_per_request() {
        let request_id = "req-abc";
        let detail =
            sampler_detail_event("s", Some("t"), request_id, CostOutcome::Ok, Some(&usage()), 1)
                .unwrap();
        let metrics =
            sampler_metrics_event("s", Some("t"), request_id, &InferenceLatencyStats::default(), 2)
                .unwrap();
        assert_eq!(interaction_round_id(request_id), "round:req-abc");
        assert_eq!(detail["interaction_round_id"], "round:req-abc");
        assert_eq!(metrics["interaction_round_id"], "round:req-abc");
        assert_eq!(detail["request_id"], request_id);
        assert_eq!(metrics["request_id"], request_id);
        assert_eq!(detail["parent_request_id"], serde_json::Value::Null);
    }

    /// Tool events of one model response share its round, point at that
    /// response via `parent_request_id`, and keep `request_id` null because a
    /// dispatch is not a model request.
    #[test]
    fn same_request_tool_events_share_round_and_parent_request() {
        let round = interaction_round_id("req-abc");
        let first = tool_detail_event(
            "s",
            Some("t"),
            "call-1",
            "read_file",
            CostOutcome::Ok,
            1,
            b"receipt-1",
            1,
            Some(&round),
            Some("req-abc"),
        )
        .unwrap();
        let second = tool_detail_event(
            "s",
            Some("t"),
            "call-2",
            "grep",
            CostOutcome::Timeout,
            2,
            b"receipt-2",
            2,
            Some(&round),
            Some("req-abc"),
        )
        .unwrap();

        for event in [&first, &second] {
            assert_eq!(event["phase"], "tool");
            assert_eq!(event["interaction_round_id"], "round:req-abc");
            assert_eq!(event["parent_request_id"], "req-abc");
            assert_eq!(event["request_id"], serde_json::Value::Null);
        }
        assert_eq!(first["interaction_round_id"], second["interaction_round_id"]);
        assert_eq!(first["parent_request_id"], second["parent_request_id"]);
        assert_ne!(first["tool_call_id"], second["tool_call_id"]);
    }

    /// A different model request opens a different round for its tool calls,
    /// and the sampler event of that request uses the same round key.
    #[test]
    fn different_requests_get_different_rounds() {
        let round_a = interaction_round_id("req-a");
        let round_b = interaction_round_id("req-b");
        assert_ne!(round_a, round_b);

        let event_a = tool_detail_event(
            "s",
            Some("t"),
            "call-a",
            "read_file",
            CostOutcome::Ok,
            1,
            b"a",
            1,
            Some(&round_a),
            Some("req-a"),
        )
        .unwrap();
        let event_b = tool_detail_event(
            "s",
            Some("t"),
            "call-b",
            "read_file",
            CostOutcome::Ok,
            1,
            b"b",
            2,
            Some(&round_b),
            Some("req-b"),
        )
        .unwrap();
        assert_eq!(event_a["interaction_round_id"], "round:req-a");
        assert_eq!(event_b["interaction_round_id"], "round:req-b");
        assert_ne!(
            event_a["interaction_round_id"],
            event_b["interaction_round_id"]
        );
        assert_ne!(event_a["parent_request_id"], event_b["parent_request_id"]);

        let sampler_a =
            sampler_detail_event("s", Some("t"), "req-a", CostOutcome::Ok, None, 3).unwrap();
        let sampler_b =
            sampler_detail_event("s", Some("t"), "req-b", CostOutcome::Ok, None, 4).unwrap();
        assert_eq!(
            sampler_a["interaction_round_id"],
            event_a["interaction_round_id"]
        );
        assert_eq!(
            sampler_b["interaction_round_id"],
            event_b["interaction_round_id"]
        );
    }

    #[test]
    fn tool_detail_hash_does_not_include_raw_receipt_text() {
        let receipt = b"sensitive tool output must stay out of the event";
        let event = tool_detail_event(
            "s",
            Some("t"),
            "call-1",
            "bash",
            CostOutcome::Ok,
            1,
            receipt,
            2,
            Some("round:req-1"),
            Some("req-1"),
        )
        .unwrap();
        let serialized = serde_json::to_string(&event).unwrap();
        assert!(!serialized.contains(std::str::from_utf8(receipt).unwrap()));
        assert!(serialized.contains(event["receipt_hash"].as_str().unwrap()));
    }

    #[test]
    fn tool_outcomes_are_typed_and_complete() {
        assert_eq!(CostOutcome::Ok.as_str(), "ok");
        assert_eq!(CostOutcome::Error.as_str(), "error");
        assert_eq!(CostOutcome::Cancelled.as_str(), "cancelled");
        assert_eq!(CostOutcome::Timeout.as_str(), "timeout");
        assert_eq!(
            CostOutcome::from_tool_error_kind(ToolErrorKind::Timeout),
            CostOutcome::Timeout
        );
        assert_eq!(
            CostOutcome::from_tool_error_kind(ToolErrorKind::Cancelled),
            CostOutcome::Cancelled
        );
        assert_eq!(
            CostOutcome::from_tool_error_kind(ToolErrorKind::Execution),
            CostOutcome::Error
        );
        assert_eq!(
            CostOutcome::from_tool_result(&tool_result(0)),
            CostOutcome::Ok
        );
        assert_eq!(
            CostOutcome::from_tool_result(&tool_result(2)),
            CostOutcome::Error
        );
    }
}
