//! Tool-stage cost-event tests (child of `cost_events_tool`).
//!
//! Split from the pre-split inline `tests` module alongside the emitter code:
//! the proposed / denied / completed builders, the denial-code mapping and the
//! fail-closed attribution rules are tested next to their definitions.

use super::*;
use cf_tool_runtime::ToolErrorKind;
use cf_tools::types::output::{GrepSearchOutput, ToolOutput as ToolsToolOutput, ToolRunResult};
use sha2::{Digest, Sha256};

use crate::session::ToolLoop;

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
            None,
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
        None,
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
            None,
            1,
            Some("round:req-1"),
            None,
        )
        .is_none(),
        "missing parent_request_id must suppress the tool event"
    );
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
        None,
        7,
        Some("round:req-1"),
        Some("req-1"),
    )
    .unwrap();
    assert_eq!(event["event"], DETAIL_EVENT);
    assert_eq!(event["schema_version"], 1);
    assert_eq!(event["event_id"], "tool:call-1:completed:7");
    assert_eq!(event["session_id"], "session-1");
    assert_eq!(event["task_id"], "task-1");
    assert_eq!(event["tool_call_id"], "call-1");
    assert_eq!(event["tool_name"], "read_file");
    assert_eq!(event["sequence"], 7);
    assert_eq!(event["phase"], "tool");
    assert_eq!(event["tool_stage"], "completed");
    assert_eq!(event["outcome"], "timeout");
    assert_eq!(event["duration_ms"], 42);
    assert_eq!(event["interaction_round_id"], "round:req-1");
    assert_eq!(event["parent_request_id"], "req-1");
    assert_eq!(event["denial_code"], serde_json::Value::Null);
    assert_eq!(event["terminal_capture"], serde_json::Value::Null);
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
        None,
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
        None,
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
    assert_eq!(
        first["interaction_round_id"],
        second["interaction_round_id"]
    );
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
        None,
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
        None,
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

    let sampler_a = sampler_detail_event(
        "s",
        Some("t"),
        "req-a",
        CostOutcome::Ok,
        None,
        None,
        None,
        3,
    )
    .unwrap();
    let sampler_b = sampler_detail_event(
        "s",
        Some("t"),
        "req-b",
        CostOutcome::Ok,
        None,
        None,
        None,
        4,
    )
    .unwrap();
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
        None,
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

/// `proposed` is the pre-dispatch stage: the call exists but nothing ran,
/// so outcome is `ok` and duration / receipt / denial fields stay null.
#[test]
fn tool_proposed_stage_schema_is_null_beyond_identity() {
    let event = tool_proposed_event(
        "session-1",
        Some("task-1"),
        "call-1",
        "read_file",
        3,
        Some("round:req-1"),
        Some("req-1"),
    )
    .unwrap();
    assert_eq!(event["event"], DETAIL_EVENT);
    assert_eq!(event["event_id"], "tool:call-1:proposed:3");
    assert_eq!(event["phase"], "tool");
    assert_eq!(event["tool_stage"], "proposed");
    assert_eq!(event["outcome"], "ok");
    assert_eq!(event["interaction_round_id"], "round:req-1");
    assert_eq!(event["parent_request_id"], "req-1");
    assert_eq!(event["request_id"], serde_json::Value::Null);
    for field in ["duration_ms", "receipt_hash", "denial_code"] {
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

/// `denied` carries the closed denial code and only `sha256(reason)` — the
/// reason text itself never reaches the event.
#[test]
fn tool_denied_stage_hashes_reason_without_raw_text() {
    let event = tool_denied_event(
        "s",
        Some("t"),
        "call-1",
        "bash",
        "permission_denied",
        "user rejected the command",
        CostOutcome::Error,
        5,
        Some("round:req-1"),
        Some("req-1"),
    )
    .unwrap();
    assert_eq!(event["event_id"], "tool:call-1:denied:5");
    assert_eq!(event["tool_stage"], "denied");
    assert_eq!(event["denial_code"], "permission_denied");
    assert_eq!(event["outcome"], "error");
    assert_eq!(event["duration_ms"], serde_json::Value::Null);
    assert_eq!(
        event["receipt_hash"],
        format!("{:x}", Sha256::digest(b"user rejected the command"))
    );
    let serialized = serde_json::to_string(&event).unwrap();
    assert!(!serialized.contains("user rejected the command"));

    let cancelled = tool_denied_event(
        "s",
        Some("t"),
        "call-2",
        "bash",
        "batch_cancelled",
        "skipped after an earlier final result",
        CostOutcome::Cancelled,
        6,
        Some("round:req-1"),
        Some("req-1"),
    )
    .unwrap();
    assert_eq!(cancelled["event_id"], "tool:call-2:denied:6");
    assert_eq!(cancelled["outcome"], "cancelled");
    assert_eq!(cancelled["denial_code"], "batch_cancelled");
}

/// All three tool stages share one key set, so a log consumer sees a
/// stable schema with `tool_stage` selecting the lifecycle phase.
#[test]
fn tool_stage_events_share_one_key_set() {
    let proposed =
        tool_proposed_event("s", Some("t"), "c", "bash", 1, Some("round:r"), Some("r")).unwrap();
    let denied = tool_denied_event(
        "s",
        Some("t"),
        "c",
        "bash",
        "cancelled",
        "stopped",
        CostOutcome::Cancelled,
        2,
        Some("round:r"),
        Some("r"),
    )
    .unwrap();
    let completed = tool_detail_event(
        "s",
        Some("t"),
        "c",
        "bash",
        CostOutcome::Ok,
        3,
        b"receipt",
        None,
        3,
        Some("round:r"),
        Some("r"),
    )
    .unwrap();
    let expected = vec![
        "attempt_index",
        "denial_code",
        "duration_ms",
        "event",
        "event_id",
        "evidence_id",
        "fallback_reason",
        "interaction_round_id",
        "model_visible_bytes",
        "model_visible_tokens_estimated",
        "observation_id",
        "outcome",
        "parent_request_id",
        "phase",
        "raw_bytes",
        "raw_measurement_source",
        "raw_tokens_estimated",
        "receipt_hash",
        "reducer_decision",
        "request_id",
        "request_usage",
        "retry_index",
        "retry_of",
        "saved_bytes",
        "schema_version",
        "sequence",
        "session_id",
        "task_id",
        "terminal_capture",
        "tool_call_id",
        "tool_name",
        "tool_stage",
        "usage_source",
    ];
    for event in [&proposed, &denied, &completed] {
        assert_eq!(sorted_keys(event), expected);
    }
    // Only the completed stage can carry capture evidence; proposed/denied
    // have nothing to measure and stay null.
    assert_eq!(proposed["terminal_capture"], serde_json::Value::Null);
    assert_eq!(denied["terminal_capture"], serde_json::Value::Null);
}

/// The completed event's `terminal_capture` object is scalar-only evidence:
/// hash, counts and booleans. There is no field that can carry captured text,
/// omitted-range payloads or error-window previews.
#[test]
fn completed_terminal_capture_is_scalar_evidence_only() {
    let measurement = ToolResultMeasurement {
        raw_bytes: Some(12),
        raw_measurement_source: RawMeasurementSource::ToolOutputTotalBytes,
        model_visible_bytes: 12,
        model_visible_tokens: 3,
        terminal_capture: Some(TerminalCaptureMeasurement {
            capture_hash: Some(
                "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447".to_string(),
            ),
            capture_bytes: 12,
            capture_complete: true,
            retained_bytes: Some(12),
            omitted_ranges_count: 1,
            evidence_incomplete: false,
        }),
        stage_evidence: ToolStageEvidence::passthrough(),
    };
    let event = tool_detail_event(
        "s",
        Some("t"),
        "call-1",
        "bash",
        CostOutcome::Ok,
        1,
        b"receipt",
        Some(&measurement),
        2,
        Some("round:req-1"),
        Some("req-1"),
    )
    .unwrap();
    let capture = event["terminal_capture"]
        .as_object()
        .expect("completed capture must be an object");
    let mut keys = capture.keys().map(String::as_str).collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "capture_bytes",
            "capture_complete",
            "capture_hash",
            "evidence_incomplete",
            "omitted_ranges_count",
            "retained_bytes",
        ]
    );
    for (key, value) in capture {
        assert!(
            value.is_string() || value.is_number() || value.is_boolean(),
            "terminal_capture.{key} must stay scalar, got {value:?}"
        );
    }
    assert_eq!(
        capture["capture_hash"],
        "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447"
    );
    assert_eq!(capture["capture_bytes"], 12);
    assert_eq!(capture["capture_complete"], true);
    assert_eq!(capture["retained_bytes"], 12);
    assert_eq!(capture["omitted_ranges_count"], 1);
    assert_eq!(capture["evidence_incomplete"], false);
}

/// proposed/denied fail closed on the same missing-context rule as
/// completed: no task id, no round, or no parent request → no event.
#[test]
fn proposed_and_denied_require_task_round_and_parent() {
    assert!(tool_proposed_event("s", None, "c", "bash", 1, Some("round:r"), Some("r")).is_none());
    assert!(tool_proposed_event("s", Some("t"), "c", "bash", 1, None, Some("r")).is_none());
    assert!(tool_proposed_event("s", Some("t"), "c", "bash", 1, Some("round:r"), None).is_none());
    assert!(
        tool_denied_event(
            "s",
            None,
            "c",
            "bash",
            "cancelled",
            "x",
            CostOutcome::Cancelled,
            1,
            Some("round:r"),
            Some("r"),
        )
        .is_none()
    );
    assert!(
        tool_denied_event(
            "s",
            Some("t"),
            "c",
            "bash",
            "cancelled",
            "x",
            CostOutcome::Cancelled,
            1,
            None,
            Some("r"),
        )
        .is_none()
    );
    assert!(
        tool_denied_event(
            "s",
            Some("t"),
            "c",
            "bash",
            "cancelled",
            "x",
            CostOutcome::Cancelled,
            1,
            Some("round:r"),
            None,
        )
        .is_none()
    );
}

/// Every `ToolLoop` denial maps onto the closed code vocabulary with its
/// cost outcome; `Continue`-as-deny is a prepare-phase interception.
#[test]
fn tool_loop_denial_codes_cover_every_variant() {
    let cases: Vec<(ToolLoop, &str, CostOutcome)> = vec![
        (
            ToolLoop::PermissionReject {
                tool_name: "bash".to_string(),
                reason: "nope".to_string(),
            },
            "permission_denied",
            CostOutcome::Error,
        ),
        (
            ToolLoop::HookDenied {
                hook_name: "guard".to_string(),
            },
            "hook_denied",
            CostOutcome::Error,
        ),
        (ToolLoop::Cancelled, "cancelled", CostOutcome::Cancelled),
        (
            ToolLoop::FollowupMessage("do this instead".to_string()),
            "followup",
            CostOutcome::Cancelled,
        ),
        (
            ToolLoop::NonExistingTool,
            "invalid_tool",
            CostOutcome::Error,
        ),
        (
            ToolLoop::ToolParsingError,
            "parse_error",
            CostOutcome::Error,
        ),
        (ToolLoop::Continue, "prepare_error", CostOutcome::Error),
    ];
    for (tool_loop, code, outcome) in cases {
        assert_eq!(
            denial_code_for_tool_loop(&tool_loop),
            (code, outcome),
            "wrong mapping for {tool_loop:?}"
        );
    }
}

/// Regression guard: a completed dispatch whose task id is missing cannot be
/// logged (`tool_detail_event` returns `None`), so the aggregate must not
/// count it either. Pre-fix `emit_tool_detail` still called
/// `record_tool_duration` / `record_tool_result_measurement` after the skip,
/// so a dispatch absent from the unified log still moved the duration shape
/// and the raw-vs-model-visible ledger.
#[test]
fn completed_dispatch_without_task_id_records_no_metrics() {
    let measurement = ToolResultMeasurement {
        raw_bytes: Some(900),
        raw_measurement_source: RawMeasurementSource::ToolOutputTotalBytes,
        model_visible_bytes: 400,
        model_visible_tokens: 100,
        terminal_capture: None,
        stage_evidence: ToolStageEvidence::default(),
    };

    // task_id = None → the event build yields None → the dispatch is skipped.
    let agg = SessionCostAggregator::new();
    emit_tool_detail(
        "s",
        None,
        "call-1",
        "read_file",
        CostOutcome::Ok,
        42,
        b"receipt",
        measurement.clone(),
        Some("round:req-1"),
        Some("req-1"),
        &agg,
    );

    let skipped = agg.summary(0);
    assert_eq!(
        skipped.tool_calls_completed, 0,
        "a skipped completed stage must not be counted"
    );
    assert_eq!(
        skipped.tool_duration.total_ms, 0,
        "a skipped dispatch must not enter the duration shape"
    );
    assert_eq!(skipped.tool_duration.max_ms, 0);
    assert_eq!(skipped.tool_duration.p50_ms, 0);
    assert_eq!(
        skipped.tool_result.model_visible_bytes, 0,
        "a skipped dispatch must not enter the result ledger"
    );
    assert_eq!(skipped.tool_result.raw_measured_count, 0);
    assert_eq!(skipped.tool_result.raw_bytes, 0);
    assert_eq!(
        skipped.sequence_max, 0,
        "nothing reached the aggregator, so no sequence was observed"
    );

    // Control: the identical dispatch with a task id is recorded exactly once,
    // so the zeroes above mean "skipped", not "the recorder is broken".
    emit_tool_detail(
        "s",
        Some("t"),
        "call-2",
        "read_file",
        CostOutcome::Ok,
        42,
        b"receipt",
        measurement,
        Some("round:req-1"),
        Some("req-1"),
        &agg,
    );

    let recorded = agg.summary(0);
    assert_eq!(recorded.tool_calls_completed, 1);
    assert_eq!(recorded.tool_duration.total_ms, 42);
    assert_eq!(recorded.tool_duration.max_ms, 42);
    assert_eq!(recorded.tool_result.raw_bytes, 900);
    assert_eq!(recorded.tool_result.raw_measured_count, 1);
    assert_eq!(recorded.tool_result.model_visible_bytes, 400);
    assert_eq!(recorded.tool_result.model_visible_tokens, 100);
}
