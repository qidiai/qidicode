//! Shell→cf-log contract projection tests (child of `cost_events`).
//!
//! Every production cost-event family builds one ctx payload for the unified
//! log. These tests project that payload into a `cf_log::LogEvent` exactly the
//! way a reader would reconstruct it — fixed legal wrapper values, envelope
//! fields lifted from the ctx, the remaining object kept as `ctx` — and assert
//! `cf_log::LogEvent::validate` reports no error-severity issue.
//!
//! Scope: the contract only. No production writer is involved: the builders
//! are called directly and nothing is emitted through
//! `cf_telemetry::unified_log`.

use super::cost_events_compaction::compaction_detail_event;
use super::cost_events_progress::{
    PROGRESS_EVENT, PROGRESS_EVENT_KIND, ProgressKind, progress_event,
};
use super::cost_events_recovery::rework_detail_event;
use super::cost_events_summary::{SUMMARY_EVENT, summary_event};
use super::cost_events_tool::{
    ToolStage, tool_denied_event, tool_detail_event, tool_proposed_event,
};
// The shared vocabulary (`CostOutcome`, `ReworkKind`, `sampler_detail_event`,
// …) lives in the parent module and is reachable from this child module.
use super::*;
use cf_log::{
    COST_DETAIL_EVENT, COST_SUMMARY_EVENT, IssueSeverity, KNOWN_EVENT_NAMES, LogEvent, LogLevel,
    LogOutcome, LogPhase, LogSource, PROGRESS_EVENT as CF_LOG_PROGRESS_EVENT,
    SAMPLER_METRICS_EVENT,
};
use sha2::{Digest, Sha256};

/// Fixed wrapper values: the projection only ever varies the envelope fields
/// and the ctx, so these must be legal once and for every family.
const TS: &str = "2026-11-25T00:00:00Z";
const LEVEL: LogLevel = LogLevel::Info;
const SOURCE: LogSource = LogSource::Shell;
const PID: u32 = 4242;
const BOOT_ID: &str = "boot-contract";
const BINARY_VERSION: &str = "0.1.220-alpha.4";

/// Envelope field names the projection lifts out of the ctx; everything else
/// stays inside `ctx`. Mirrors [`cf_log::RESERVED_FIELDS`] minus the pure
/// wrapper fields the projection supplies itself.
const ENVELOPE_FIELDS: &[&str] = &[
    "schema_version",
    "event_id",
    "session_id",
    "task_id",
    "request_id",
    "tool_call_id",
    "observation_id",
    "parent_request_id",
    "interaction_round_id",
    "sequence",
    "event",
    "phase",
    "outcome",
];

/// Read one ctx string field: a JSON string (even empty) is `Some`, a `null`
/// or a missing key is `None` — the same `null Option → None` rule the
/// serde attributes of [`cf_log::LogEvent`] apply on deserialization.
fn id_field(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    match object.get(key) {
        Some(serde_json::Value::String(value)) => Some(value.clone()),
        _ => None,
    }
}

fn required_field(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> String {
    id_field(object, key).unwrap_or_else(|| panic!("production ctx must carry `{key}`"))
}

/// Project one production ctx payload into a [`cf_log::LogEvent`].
fn project(ctx: &serde_json::Value) -> LogEvent {
    let object = ctx
        .as_object()
        .expect("production cost-event ctx must be a JSON object");

    let outcome = match object.get("outcome") {
        Some(serde_json::Value::Null) | None => None,
        Some(value) => Some(
            serde_json::from_value::<LogOutcome>(value.clone())
                .expect("production outcome must be a cf-log LogOutcome"),
        ),
    };

    let remaining: serde_json::Map<String, serde_json::Value> = object
        .iter()
        .filter(|(key, _)| !ENVELOPE_FIELDS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();

    LogEvent {
        schema_version: object
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .expect("production ctx must carry schema_version") as u32,
        event_id: required_field(object, "event_id"),
        ts: TS.to_owned(),
        level: LEVEL,
        source: SOURCE,
        pid: PID,
        boot_id: BOOT_ID.to_owned(),
        binary_version: BINARY_VERSION.to_owned(),
        session_id: required_field(object, "session_id"),
        task_id: required_field(object, "task_id"),
        request_id: id_field(object, "request_id"),
        tool_call_id: id_field(object, "tool_call_id"),
        observation_id: id_field(object, "observation_id"),
        parent_request_id: id_field(object, "parent_request_id"),
        interaction_round_id: id_field(object, "interaction_round_id"),
        sequence: object
            .get("sequence")
            .and_then(serde_json::Value::as_u64)
            .expect("production ctx must carry sequence"),
        event: required_field(object, "event"),
        phase: serde_json::from_value::<LogPhase>(
            object
                .get("phase")
                .expect("production ctx must carry phase")
                .clone(),
        )
        .expect("production phase must be a cf-log LogPhase"),
        outcome,
        ctx: serde_json::Value::Object(remaining),
        extra: serde_json::Map::new(),
    }
}

/// Assert the projection satisfies the cf-log v1 contract: no error-severity
/// issue at all (warnings are impossible here because no unknown top-level
/// field survives the projection).
fn assert_projection_valid(ctx: &serde_json::Value) -> LogEvent {
    let event = project(ctx);
    let errors: Vec<_> = event
        .validate()
        .into_iter()
        .filter(|issue| issue.severity == IssueSeverity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "projected event must validate without errors: {errors:?}"
    );
    event
}

/// One sampler request's cost detail: `phase="sampler"`, the round derived
/// from the request id, null usage (the same shape a request without provider
/// usage emits).
#[test]
fn sampler_detail_projects_into_the_cf_log_contract() {
    let ctx = sampler_detail_event(
        "sess-contract",
        Some("task-contract"),
        "req-1",
        CostOutcome::Ok,
        None,
        None,
        None,
        1,
    )
    .expect("full attribution must build an event");

    let event = assert_projection_valid(&ctx);
    assert_eq!(event.phase, LogPhase::Sampler);
    assert_eq!(event.event, "harness.task.cost.detail");
    assert_eq!(event.outcome, Some(LogOutcome::Ok));
    assert_eq!(event.request_id.as_deref(), Some("req-1"));
    assert_eq!(
        event.interaction_round_id.as_deref(),
        Some("round:req-1"),
        "the sampler round is derived from the request id"
    );
    assert_eq!(
        event.ctx["request_usage"]["input_tokens"],
        serde_json::Value::Null,
        "a missing provider usage stays null, which the token rule accepts"
    );
}

#[test]
fn sampler_metrics_projects_into_the_cf_log_contract() {
    let metrics = cf_sampler::InferenceLatencyStats {
        attempts: 2,
        time_to_first_token_ms: Some(17),
        ..Default::default()
    };
    let ctx = sampler_metrics_event(
        "sess-contract",
        Some("task-contract"),
        "req-1",
        &metrics,
        Some("req-0"),
        Some(1),
        2,
    )
    .expect("full attribution must build an event");

    let event = assert_projection_valid(&ctx);
    assert_eq!(event.phase, LogPhase::Sampler);
    assert_eq!(event.event, SAMPLER_METRICS_EVENT);
    assert_eq!(event.outcome, Some(LogOutcome::Ok));
    assert_eq!(event.request_id.as_deref(), Some("req-1"));
    assert_eq!(event.ctx["attempts_total"], 2);
    assert_eq!(event.ctx["time_to_first_token_ms"], 17);
    assert_eq!(event.ctx["retry_of"], "req-0");
    assert_eq!(event.ctx["retry_index"], 1);
}

#[test]
fn shell_event_names_are_bound_to_the_cf_log_vocabulary() {
    assert_eq!(DETAIL_EVENT, COST_DETAIL_EVENT);
    assert_eq!(METRICS_EVENT, SAMPLER_METRICS_EVENT);
    assert_eq!(PROGRESS_EVENT, CF_LOG_PROGRESS_EVENT);
    assert_eq!(PROGRESS_EVENT_KIND, CF_LOG_PROGRESS_EVENT);
    for name in [
        DETAIL_EVENT,
        METRICS_EVENT,
        PROGRESS_EVENT,
        PROGRESS_EVENT_KIND,
    ] {
        assert!(
            KNOWN_EVENT_NAMES.contains(&name),
            "shell event `{name}` must be in the cf-log vocabulary"
        );
    }
}

/// The three tool lifecycle stages share one key set; `tool_stage` selects
/// the stage. All three project into `phase="tool"` with the round and parent
/// request they were built with.
#[test]
fn tool_stage_events_project_into_the_cf_log_contract() {
    let round = Some("round:req-1");

    let proposed = tool_proposed_event(
        "sess-contract",
        Some("task-contract"),
        "call-1",
        "search_replace",
        2,
        round,
        Some("req-1"),
    )
    .expect("full attribution must build an event");

    let denied = tool_denied_event(
        "sess-contract",
        Some("task-contract"),
        "call-1",
        "search_replace",
        "permission_denied",
        "user said no",
        CostOutcome::Error,
        3,
        round,
        Some("req-1"),
    )
    .expect("full attribution must build an event");

    let completed = tool_detail_event(
        "sess-contract",
        Some("task-contract"),
        "call-1",
        "search_replace",
        CostOutcome::Ok,
        12,
        b"receipt",
        Some(&ToolResultMeasurement {
            raw_bytes: Some(4096),
            raw_measurement_source: RawMeasurementSource::ToolOutputTotalBytes,
            model_visible_bytes: 128,
            model_visible_tokens: 32,
            terminal_capture: Some(TerminalCaptureMeasurement {
                capture_hash: Some(
                    "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447".to_string(),
                ),
                capture_bytes: 12,
                capture_complete: true,
                retained_bytes: Some(12),
                omitted_ranges_count: 0,
                evidence_incomplete: false,
            }),
            stage_evidence: ToolStageEvidence::passthrough(),
        }),
        4,
        round,
        Some("req-1"),
    )
    .expect("full attribution must build an event");

    for (ctx, stage, outcome) in [
        (proposed, "proposed", LogOutcome::Ok),
        (denied, "denied", LogOutcome::Error),
        (completed, "completed", LogOutcome::Ok),
    ] {
        let event = assert_projection_valid(&ctx);
        assert_eq!(event.phase, LogPhase::Tool, "stage {stage}");
        assert_eq!(event.event, "harness.task.cost.detail");
        assert_eq!(event.outcome, Some(outcome), "stage {stage}");
        assert_eq!(event.ctx["tool_stage"], stage, "stage {stage}");
        if stage == "completed" {
            assert_eq!(event.ctx["terminal_capture"]["capture_bytes"], 12);
            assert_eq!(event.ctx["terminal_capture"]["capture_complete"], true);
        } else {
            assert!(
                event.ctx["terminal_capture"].is_null(),
                "stage {stage} has no capture evidence"
            );
        }
        assert_eq!(event.tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(
            event.interaction_round_id.as_deref(),
            Some("round:req-1"),
            "stage {stage}"
        );
        assert_eq!(
            event.request_id, None,
            "a tool dispatch is not a model request: request_id stays null"
        );
    }
}

/// A fallback/rework event: `phase="fallback"`, the failed request named as
/// `retry_of`, the round of the request it recovers.
#[test]
fn fallback_rework_projects_into_the_cf_log_contract() {
    let ctx = rework_detail_event(
        "sess-contract",
        Some("task-contract"),
        "req-1",
        ReworkKind::CompactionResubmit,
        5,
    )
    .expect("full attribution must build an event");

    let event = assert_projection_valid(&ctx);
    assert_eq!(event.phase, LogPhase::Fallback);
    assert_eq!(event.event, "harness.task.cost.detail");
    assert_eq!(event.outcome, Some(LogOutcome::Ok));
    assert_eq!(event.request_id.as_deref(), Some("req-1"));
    assert_eq!(event.ctx["rework_kind"], "compaction_resubmit");
    assert_eq!(event.ctx["reason_code"], "context_length");
}

/// A compaction summarization request: `phase="compaction"`, named by its
/// observation id, estimated usage only, real terminal outcome and hashed
/// receipt.
#[test]
fn compaction_projects_into_the_cf_log_contract() {
    let receipt = b"<summary>the summary</summary>";
    let ctx = compaction_detail_event(
        "sess-contract",
        Some("task-contract"),
        "compact-1",
        "obs-1",
        Some("req-1"),
        Some(1234),
        CostOutcome::Ok,
        17,
        receipt,
        6,
    )
    .expect("full attribution must build an event");

    let event = assert_projection_valid(&ctx);
    assert_eq!(event.phase, LogPhase::Compaction);
    assert_eq!(event.event, "harness.task.cost.detail");
    assert_eq!(event.outcome, Some(LogOutcome::Ok));
    assert_eq!(event.observation_id.as_deref(), Some("obs-1"));
    assert_eq!(
        event.interaction_round_id.as_deref(),
        Some("round:req-1"),
        "the reactive compaction joins the failed request's round"
    );
    assert_eq!(event.ctx["usage_source"], "estimate");
    assert_eq!(event.ctx["request_usage"]["total_tokens"], 1234);
    assert_eq!(event.ctx["duration_ms"], 17);
    assert_eq!(
        event.ctx["receipt_hash"],
        serde_json::json!(format!("{:x}", Sha256::digest(receipt))),
        "only the sha256 of the summary enters the event"
    );
}

/// A failed compaction projects the same way with `outcome=error`: the
/// terminal state is real, so the cf-log contract must accept it.
#[test]
fn error_compaction_projects_into_the_cf_log_contract() {
    let failure = b"compact failed: model returned empty response";
    let ctx = compaction_detail_event(
        "sess-contract",
        Some("task-contract"),
        "compact-1",
        "obs-1",
        Some("req-1"),
        Some(1234),
        CostOutcome::Error,
        4,
        failure,
        6,
    )
    .expect("full attribution must build an event");

    let event = assert_projection_valid(&ctx);
    assert_eq!(event.phase, LogPhase::Compaction);
    assert_eq!(event.event, "harness.task.cost.detail");
    assert_eq!(event.outcome, Some(LogOutcome::Error));
    assert_eq!(event.ctx["usage_source"], "estimate");
    assert_eq!(event.ctx["duration_ms"], 4);
    assert_eq!(
        event.ctx["receipt_hash"],
        serde_json::json!(format!("{:x}", Sha256::digest(failure))),
        "the failure text is retained as sha256 only"
    );
}

/// A cancelled compaction before stream establishment has no usage. The
/// cancelled outcome is already in the cf-log vocabulary, and null usage must
/// project without being mistaken for provider token truth.
#[test]
fn cost_events_contract_cancelled_compaction_without_usage_projects_into_the_cf_log_contract() {
    let ctx = compaction_detail_event(
        "sess-contract",
        Some("task-contract"),
        "compact-1",
        "obs-1",
        Some("req-1"),
        None,
        CostOutcome::Cancelled,
        0,
        b"cancelled",
        6,
    )
    .expect("full attribution must build an event");

    let event = assert_projection_valid(&ctx);
    assert_eq!(event.phase, LogPhase::Compaction);
    assert_eq!(event.event, "harness.task.cost.detail");
    assert_eq!(event.outcome, Some(LogOutcome::Cancelled));
    assert_eq!(event.ctx["usage_source"], serde_json::Value::Null);
    assert_eq!(
        event.ctx["request_usage"],
        serde_json::json!({
            "input_tokens": null,
            "cached_input_tokens": null,
            "output_tokens": null,
            "total_tokens": null,
        })
    );
}

/// Verified round progress: `phase="progress"` with the closed dotted event
/// name — the phase and the event name that used to be missing from the
/// cf-log contract.
#[test]
fn progress_projects_into_the_cf_log_contract() {
    let hash = "a".repeat(64);
    let ctx = progress_event(
        "sess-contract",
        Some("task-contract"),
        "call-1",
        "run_terminal_command",
        ProgressKind::VerificationPassed,
        &hash,
        7,
        Some("round:req-1"),
        Some("req-1"),
    )
    .expect("full attribution must build an event");

    let event = assert_projection_valid(&ctx);
    assert_eq!(event.phase, LogPhase::Progress);
    assert_eq!(event.event, "harness.task.progress");
    assert_eq!(event.outcome, Some(LogOutcome::Ok));
    assert_eq!(event.tool_call_id.as_deref(), Some("call-1"));
    assert_eq!(
        event.interaction_round_id.as_deref(),
        Some("round:req-1"),
        "the signal joins the round of the request that produced the call"
    );
    assert_eq!(event.ctx["progress_kind"], "verification_passed");
    assert_eq!(event.ctx["verification_level"], "command_exit");
    assert_eq!(event.ctx["evidence_hash"], hash.as_str());
}

/// The ctx event name is closed: a progress payload whose `event` field lost
/// its dotted shape would fail the projection, which is what keeps the
/// unified-log vocabulary and the cf-log contract in sync.
#[test]
fn progress_event_name_is_the_closed_dotted_shape() {
    let hash = "b".repeat(64);
    let ctx = progress_event(
        "sess-contract",
        Some("task-contract"),
        "call-1",
        "run_terminal_command",
        ProgressKind::ArtifactWrite,
        &hash,
        8,
        Some("round:req-1"),
        Some("req-1"),
    )
    .expect("full attribution must build an event");

    assert_eq!(ctx["event"], "harness.task.progress");
    assert_eq!(ctx["phase"], "progress");
    let event = assert_projection_valid(&ctx);
    assert_eq!(event.event, "harness.task.progress");
    assert_eq!(event.phase, LogPhase::Progress);
}

/// One synthetic session that touches every ledger bucket the summary reports:
/// a usage-bearing sampler detail, sampler metrics with a TTFB sample, an ok tool
/// stage, a denied tool stage, a progress milestone, a compaction and a rework.
///
/// Kept in a single place so every assertion below reads the same numbers; the
/// trailing `u64`s are stamped at 0 to keep the tests deterministic.
fn synthetic_session() -> SessionCostAggregator {
    let usage = TokenUsage {
        prompt_tokens: 100,
        completion_tokens: 10,
        // Deliberately inconsistent with prompt + completion: the ledger must trust
        // its own arithmetic (see `summary(110)` below), never this echo field.
        total_tokens: 999,
        reasoning_tokens: 0,
        cached_prompt_tokens: 40,
    };

    let agg = SessionCostAggregator::new();
    agg.record_sampler_detail(Some("round:req-1"), CostOutcome::Ok, Some(&usage), 0);
    agg.record_sampler_metrics(2, Some(17), None, 0);
    agg.record_tool_stage(ToolStage::Completed, CostOutcome::Ok, None, None, 0);
    // Denial codes are part of the public payload: they are how operators tell a
    // policy block apart from a crash without reading prompts or argv.
    agg.record_tool_stage(
        ToolStage::Denied,
        CostOutcome::Error,
        Some("permission_denied"),
        None,
        0,
    );
    agg.record_progress(ProgressKind::VerificationPassed, 0);
    agg.record_compaction(Some(1234), 0);
    agg.record_rework(0);
    agg
}

#[test]
fn summary_projects_into_the_cf_log_contract() {
    let summary = synthetic_session().summary(110);
    let ctx = summary_event("sess-contract", Some("task-contract"), &summary, 9)
        .expect("a session with recorded cost buckets must emit a summary event");

    let event = assert_projection_valid(&ctx);
    // A summary describes the whole session; it is not scoped to a round, so it
    // rides the system phase and must never claim an interaction round.
    assert_eq!(event.phase, LogPhase::System);
    assert_eq!(
        event.event, COST_SUMMARY_EVENT,
        "the shell must emit the cf-log name, not a local alias"
    );
    assert_eq!(event.outcome, Some(LogOutcome::Ok));
    assert_eq!(event.sequence, 9);
    assert!(
        event.interaction_round_id.is_none(),
        "a system-phase summary must not name the round it was taken in"
    );
    assert_eq!(event.task_id, "task-contract");
}

#[test]
fn summary_event_without_task_id_uses_the_session_placeholder() {
    let summary = synthetic_session().summary(110);
    let ctx = summary_event("sess-contract", None, &summary, 10)
        .expect("a session-level summary must still be emittable outside a task");

    let event = assert_projection_valid(&ctx);
    // The envelope requires a non-empty task id, so session-level rows carry the
    // documented placeholder instead of an empty string. Readers must not join
    // this back to a real task: it is a label, not an id.
    assert_eq!(event.task_id, "session:sess-contract");
}

#[test]
fn summary_ctx_and_query_response_are_the_same_value() {
    use std::collections::BTreeSet;

    let summary = synthetic_session().summary(110);
    let ctx = summary_event("sess-contract", Some("task-contract"), &summary, 9)
        .expect("a session with recorded cost buckets must emit a summary event");

    // One source of truth: `cost_summary` answers from the ledger and the log
    // event carries the same struct. If they ever diverge, an operator's query and
    // their dashboard will disagree about the same session.
    let serialized = serde_json::to_value(&summary).expect("SessionCostSummary must serialise");
    let serialized = serialized
        .as_object()
        .expect("SessionCostSummary serialises as an object");
    for (key, value) in serialized {
        assert_eq!(
            ctx.get(key),
            Some(value),
            "ctx must carry the summary's `{key}` verbatim"
        );
    }

    let mut expected: BTreeSet<String> = [
        "event",
        "schema_version",
        "event_id",
        "session_id",
        "task_id",
        "sequence",
        "phase",
        "outcome",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    expected.extend(serialized.keys().cloned());
    let actual: BTreeSet<String> = ctx
        .as_object()
        .expect("summary ctx must serialise as a JSON object")
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        actual, expected,
        "the summary ctx is a closed set: envelope plus summary fields, nothing else"
    );

    let generated_at =
        serde_json::to_value(&summary.generated_at).expect("generated_at must serialise");
    assert_eq!(
        ctx["generated_at"], generated_at,
        "the ctx must reuse the summary's timestamp, not read the clock twice"
    );
    assert!(
        !ctx.as_object()
            .expect("summary ctx must serialise as a JSON object")
            .contains_key("interaction_round_id"),
        "a system-phase summary must not advertise an interaction round"
    );
}

#[test]
fn summary_event_is_privacy_safe() {
    use std::collections::BTreeSet;

    // Keys are schema vocabulary; values are what a user can actually read back
    // out of the log store, so only the leaves matter for leakage.
    fn leaves(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::String(text) => out.push(text.clone()),
            serde_json::Value::Array(items) => items.iter().for_each(|item| leaves(item, out)),
            serde_json::Value::Object(map) => {
                out.extend(map.keys().filter(|key| *key != "novel_receipt").cloned());
                map.values().for_each(|item| leaves(item, out));
            }
            _ => {}
        }
    }

    let summary = synthetic_session().summary(110);
    let ctx = summary_event("sess-contract", Some("task-contract"), &summary, 9)
        .expect("a session with recorded cost buckets must emit a summary event");
    // A payload that fails the envelope never reaches a reader, so check both: a
    // privacy leak in a dropped event is still a leak in the store.
    assert_projection_valid(&ctx);

    // Payload policy: ids, denial codes, token counts and durations are the whole
    // vocabulary of a summary. Prompts, argv, file contents, receipts and provider
    // keys never reach this event, and the canaries below are the shapes they
    // would take if a future field started carrying them.
    let mut found = Vec::new();
    leaves(&ctx, &mut found);
    for canary in ["rm -rf", "/etc/passwd", "receipt", "cargo test"] {
        assert!(
            !found.iter().any(|text| text.contains(canary)),
            "summary ctx leaked `{canary}`; only ids, denial codes, counts and durations may travel: {found:?}"
        );
    }
    // Provider keys: the `sk-` prefix only counts when it starts a token. A bare
    // substring match would fire on legitimate ids such as `task-<id>`, which
    // both masks a real leak (everything trips) and makes the guard useless.
    let leaked_key = found.iter().any(|text| {
        text.match_indices("sk-").any(|(index, _)| {
            index == 0
                || !text[..index]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
        })
    });
    assert!(
        !leaked_key,
        "summary ctx leaked a provider key shape; only ids, denial codes, counts and durations may travel: {found:?}"
    );

    let serialized = serde_json::to_value(&summary).expect("SessionCostSummary must serialise");
    let mut closed: BTreeSet<String> = [
        "event",
        "schema_version",
        "event_id",
        "session_id",
        "task_id",
        "sequence",
        "phase",
        "outcome",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    closed.extend(
        serialized
            .as_object()
            .expect("SessionCostSummary serialises as an object")
            .keys()
            .cloned(),
    );
    for key in ctx
        .as_object()
        .expect("summary ctx must serialise as a JSON object")
        .keys()
    {
        assert!(
            closed.contains(key),
            "summary ctx grew the unvetted key `{key}`; new fields must be reviewed for privacy before they ship"
        );
    }
}

#[test]
fn shell_summary_event_name_is_bound_to_the_cf_log_vocabulary() {
    // Costs are only queryable if both halves of the boundary agree on the name and
    // cf-log accepts it as known; otherwise the row lands in the store unnamed.
    assert_eq!(
        SUMMARY_EVENT, COST_SUMMARY_EVENT,
        "the shell and cf-log summary names must not drift"
    );
    assert!(
        KNOWN_EVENT_NAMES.contains(&SUMMARY_EVENT),
        "cf-log does not know `{SUMMARY_EVENT}`; summary rows would be unqueryable"
    );
}
