//! Contract tests for the L0 cf-log surface.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use cf_log::{
    DedupErrorCode, EventKey, InvalidEventRecord, IssueSeverity, KNOWN_EVENT_NAMES, LogEvent,
    LogLevel, LogOutcome, LogPhase, LogSource, ParseIssueKind, ValidationIssue,
    ValidationIssueKind, canonical_payload, deduplicate, parse_line, read_jsonl,
};
use serde_json::{Map, Value, json};

fn base_event() -> LogEvent {
    LogEvent {
        schema_version: 1,
        event_id: "evt-1".to_owned(),
        ts: "2026-11-24T10:00:00Z".to_owned(),
        level: LogLevel::Info,
        source: LogSource::Shell,
        pid: 4242,
        boot_id: "boot-1".to_owned(),
        binary_version: "0.1.220-alpha.4".to_owned(),
        session_id: "sess-1".to_owned(),
        task_id: "task-1".to_owned(),
        request_id: Some("req-1".to_owned()),
        tool_call_id: None,
        observation_id: None,
        parent_request_id: None,
        interaction_round_id: Some("round-1".to_owned()),
        sequence: 1,
        event: "harness.task.cost.detail".to_owned(),
        phase: LogPhase::Sampler,
        outcome: Some(LogOutcome::Ok),
        ctx: json!({"model": "test", "usage": {"input_tokens": 10}}),
        extra: Map::new(),
    }
}

fn base_json() -> Value {
    serde_json::to_value(base_event()).expect("base event serializes")
}

fn issues_of(event: &LogEvent, kind: ValidationIssueKind) -> Vec<ValidationIssue> {
    event
        .validate()
        .into_iter()
        .filter(|issue| issue.kind == kind)
        .collect()
}

#[test]
fn log_event_serde_roundtrip_uses_snake_case_enums() {
    let event = base_event();
    let json = serde_json::to_string(&event).expect("serialize");

    for needle in [
        "\"level\":\"info\"",
        "\"source\":\"shell\"",
        "\"phase\":\"sampler\"",
        "\"outcome\":\"ok\"",
        "\"interaction_round_id\":\"round-1\"",
    ] {
        assert!(json.contains(needle), "missing {needle} in {json}");
    }

    let parsed: LogEvent = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed, event, "parsed must equal event");
    assert!(event.validate().is_empty(), "base event must be valid");
}

#[test]
fn scalar_contract_violations_are_reported() {
    let mut event = base_event();
    event.task_id.clear();
    let issues = issues_of(&event, ValidationIssueKind::EmptyField);
    assert_eq!(issues.len(), 1, "issues.len() must equal 1");
    assert_eq!(
        issues[0].path, "task_id",
        "issues[0].path must equal \"task_id\""
    );

    let mut event = base_event();
    event.sequence = 0;
    assert_eq!(
        issues_of(&event, ValidationIssueKind::InvalidSequence).len(),
        1,
        "issues_of(&event, ValidationIssueKind::Invali... must equal 1"
    );

    let mut event = base_event();
    event.ts = "2026-13-40T99:00:00Z".to_owned();
    assert_eq!(
        issues_of(&event, ValidationIssueKind::InvalidTimestamp).len(),
        1,
        "issues_of(&event, ValidationIssueKind::Invali... must equal 1"
    );

    let mut event = base_event();
    event.pid = 0;
    assert_eq!(
        issues_of(&event, ValidationIssueKind::InvalidPid).len(),
        1,
        "issues_of(&event, ValidationIssueKind::Invali... must equal 1"
    );

    let mut event = base_event();
    event.schema_version = 2;
    assert_eq!(
        issues_of(&event, ValidationIssueKind::SchemaVersion).len(),
        1,
        "issues_of(&event, ValidationIssueKind::Schema... must equal 1"
    );

    let mut event = base_event();
    event.boot_id = "   ".to_owned();
    assert_eq!(
        issues_of(&event, ValidationIssueKind::EmptyField).len(),
        1,
        "issues_of(&event, ValidationIssueKind::EmptyF... must equal 1"
    );
}

#[test]
fn unknown_enum_variants_fail_with_field_path() {
    for (field, bad) in [
        ("level", "fatal"),
        ("source", "web"),
        ("phase", "mystery"),
        ("outcome", "gone"),
    ] {
        let mut value = base_json();
        value[field] = json!(bad);
        let error = parse_line(&value.to_string(), 9).expect_err("unknown variant must fail");
        assert_eq!(error.kind, ParseIssueKind::InvalidEvent, "field {field}");
        assert_eq!(error.line_no, 9, "error.line_no must equal 9");
        let path = error.path.expect("deserializer must report a field path");
        assert!(
            path.contains(field),
            "path {path:?} should mention field {field}"
        );
    }
}

#[test]
fn phase_requires_association_ids_and_outcome() {
    let mut sampler = base_event();
    sampler.request_id = None;
    let issues = issues_of(&sampler, ValidationIssueKind::MissingAssociationId);
    assert_eq!(issues.len(), 1, "issues.len() must equal 1");
    assert_eq!(
        issues[0].path, "request_id",
        "issues[0].path must equal \"request_id\""
    );

    let mut tool = base_event();
    tool.phase = LogPhase::Tool;
    let issues = issues_of(&tool, ValidationIssueKind::MissingAssociationId);
    assert_eq!(issues.len(), 1, "issues.len() must equal 1");
    assert_eq!(
        issues[0].path, "tool_call_id",
        "issues[0].path must equal \"tool_call_id\""
    );

    tool.tool_call_id = Some("call-1".to_owned());
    assert!(
        tool.validate().is_empty(),
        "tool with tool_call_id is valid"
    );

    tool.outcome = None;
    assert_eq!(
        issues_of(&tool, ValidationIssueKind::MissingOutcome).len(),
        1,
        "issues_of(&tool, ValidationIssueKind::Missing... must equal 1"
    );

    let mut compaction = base_event();
    compaction.phase = LogPhase::Compaction;
    let issues = issues_of(&compaction, ValidationIssueKind::MissingAssociationId);
    assert_eq!(issues.len(), 1, "issues.len() must equal 1");
    assert_eq!(
        issues[0].path, "observation_id",
        "issues[0].path must equal \"observation_id\""
    );

    let mut fallback = base_event();
    fallback.phase = LogPhase::Fallback;
    fallback.request_id = None;
    assert_eq!(
        issues_of(&fallback, ValidationIssueKind::MissingAssociationId).len(),
        1,
        "issues_of(&fallback, ValidationIssueKind::Mis... must equal 1"
    );

    let mut retry = base_event();
    retry.phase = LogPhase::Retry;
    retry.request_id = Some(String::new());
    assert_eq!(
        issues_of(&retry, ValidationIssueKind::MissingAssociationId).len(),
        0,
        "a present-but-blank id is reported as EmptyField, not MissingAssociationId"
    );
    assert_eq!(
        issues_of(&retry, ValidationIssueKind::EmptyField).len(),
        1,
        "blank request_id must be an EmptyField error"
    );

    let mut system = base_event();
    system.phase = LogPhase::System;
    system.outcome = None;
    system.request_id = None;
    assert!(
        system.validate().is_empty(),
        "system phase does not require an outcome or association id"
    );
}

#[test]
fn ctx_must_be_object_and_tokens_must_be_non_negative_integers() {
    let mut event = base_event();
    event.ctx = json!([1, 2, 3]);
    assert_eq!(
        issues_of(&event, ValidationIssueKind::CtxNotObject).len(),
        1,
        "issues_of(&event, ValidationIssueKind::CtxNot... must equal 1"
    );

    let mut event = base_event();
    event.ctx = json!({
        "usage": {
            "input_tokens": -1,
            "output_tokens": "12",
            "total_tokens": 1.5,
            "cached_tokens": null,
            "reasoning_tokens": 7
        }
    });
    let issues = issues_of(&event, ValidationIssueKind::InvalidToken);
    assert_eq!(issues.len(), 3, "negative, string and float are rejected");
    let paths: Vec<&str> = issues.iter().map(|issue| issue.path.as_str()).collect();
    assert!(
        paths.contains(&"ctx.usage.input_tokens"),
        "expected: paths.contains(&\"ctx.usage.input_tokens\")"
    );
    assert!(
        paths.contains(&"ctx.usage.output_tokens"),
        "expected: paths.contains(&\"ctx.usage.output_tokens\")"
    );
    assert!(
        paths.contains(&"ctx.usage.total_tokens"),
        "expected: paths.contains(&\"ctx.usage.total_tokens\")"
    );
    assert_eq!(
        issues[0].severity,
        IssueSeverity::Error,
        "issues[0].severity must equal IssueSeverity::Error"
    );
    assert!(
        issues.iter().all(|issue| issue.value.is_some()),
        "expected: issues.iter().all(|issue| issue.value.is_some())"
    );
}

#[test]
fn unknown_top_level_fields_are_preserved_and_flagged() {
    let mut value = base_json();
    value["future_field"] = json!({"nested": true});
    value["unknown_number"] = json!(42);
    let line = value.to_string();

    let event = parse_line(&line, 1).expect("unknown fields must stay readable");
    assert_eq!(
        event.unknown_values().len(),
        2,
        "event.unknown_values().len() must equal 2"
    );
    assert_eq!(
        event.extra["unknown_number"],
        json!(42),
        "event.extra[\"unknown_number\"] must equal json!(42)"
    );
    assert_eq!(
        event.extra["future_field"],
        json!({"nested": true}),
        "event.extra[\"future_field\"] must equal json!({{\"nested\": true}})"
    );

    let issues = issues_of(&event, ValidationIssueKind::UnknownField);
    assert_eq!(issues.len(), 2, "issues.len() must equal 2");
    assert!(
        issues
            .iter()
            .all(|issue| issue.severity == IssueSeverity::Warning),
        "expected: issues .iter() .all(|issue| issue.severity ==..."
    );
}

#[test]
fn read_jsonl_reports_line_numbers_without_skipping() {
    let valid = base_event();
    let valid_line = serde_json::to_string(&valid).expect("serialize");
    let input = format!("{{\"a\":1}}\n\n{{nope}}\n{valid_line}\n");

    let results = read_jsonl(input.as_bytes());
    assert_eq!(results.len(), 4, "every line produces exactly one result");

    let missing_fields = results[0].as_ref().expect_err("missing required fields");
    assert_eq!(
        missing_fields.line_no, 1,
        "first broken line must keep its 1-based line number"
    );
    assert_eq!(
        missing_fields.kind,
        ParseIssueKind::InvalidEvent,
        "schema mismatch must be classified separately from JSON syntax errors"
    );
    assert_eq!(
        missing_fields.line, "{\"a\":1}\n",
        "the raw line (including terminator) must be retained"
    );

    let blank = results[1].as_ref().expect_err("blank line");
    assert_eq!(blank.line_no, 2, "blank line keeps line number 2");
    assert_eq!(
        blank.kind,
        ParseIssueKind::InvalidJson,
        "blank.kind must equal ParseIssueKind::InvalidJson"
    );
    assert_eq!(blank.line, "\n", "blank raw line must be retained");

    let garbage = results[2].as_ref().expect_err("not JSON");
    assert_eq!(garbage.line_no, 3, "garbage keeps line number 3");
    assert_eq!(
        garbage.kind,
        ParseIssueKind::InvalidJson,
        "garbage.kind must equal ParseIssueKind::InvalidJson"
    );
    assert_eq!(
        garbage.line, "{nope}\n",
        "garbage raw line must be retained"
    );

    assert_eq!(
        results[3].as_ref().expect("valid line"),
        &valid,
        "results[3].as_ref().expect(\"valid line\") must equal &valid"
    );
}

#[test]
fn validation_failure_reports_line_and_retains_event() {
    let mut value = base_json();
    value["sequence"] = json!(0);
    let error = parse_line(&value.to_string(), 5).expect_err("sequence zero is invalid");
    assert_eq!(
        error.kind,
        ParseIssueKind::Validation,
        "error.kind must equal ParseIssueKind::Validation"
    );
    assert_eq!(error.line_no, 5, "error.line_no must equal 5");
    assert_eq!(
        error.path.as_deref(),
        Some("sequence"),
        "error.path.as_deref() must equal Some(\"sequence\")"
    );
    assert_eq!(
        error.event.expect("event retained").sequence,
        0,
        "error.event.expect(\"event retained\").sequence must equal 0"
    );
}

#[test]
fn deduplicate_ignores_key_order_and_keeps_first() {
    let mut first = base_event();
    first.extra.insert("z".to_owned(), json!(1));
    first.extra.insert("a".to_owned(), json!(2));

    let mut second = base_event();
    second.extra.insert("a".to_owned(), json!(2));
    second.extra.insert("z".to_owned(), json!(1));

    assert_eq!(
        canonical_payload(&first).expect("canonical"),
        canonical_payload(&second).expect("canonical"),
        "canonical payload must not depend on object key order"
    );

    let result = deduplicate(vec![first.clone(), second.clone()]);
    assert!(result.is_valid(), "expected: result.is_valid()");
    assert!(!result.invalid(), "expected: !result.invalid()");
    assert_eq!(
        result.events,
        vec![first],
        "result.events must equal vec![first]"
    );
    assert_eq!(
        result.duplicates,
        vec![second],
        "result.duplicates must equal vec![second]"
    );
    assert!(
        result.conflicts.is_empty(),
        "expected: result.conflicts.is_empty()"
    );
    assert!(
        result.errors.is_empty(),
        "expected: result.errors.is_empty()"
    );
}

#[test]
fn conflicting_payloads_invalidate_the_run() {
    let first = base_event();
    let mut conflicting = base_event();
    conflicting.sequence = 2;

    let result = deduplicate(vec![first.clone(), conflicting.clone()]);
    assert!(result.invalid(), "expected: result.invalid()");
    assert_eq!(
        result.events,
        vec![first.clone()],
        "result.events must equal vec![first.clone()]"
    );
    assert!(
        result.duplicates.is_empty(),
        "expected: result.duplicates.is_empty()"
    );
    assert_eq!(
        result.conflicts.len(),
        1,
        "result.conflicts.len() must equal 1"
    );
    assert_eq!(
        result.conflicts[0].kept, first,
        "result.conflicts[0].kept must equal first"
    );
    assert_eq!(
        result.conflicts[0].conflicting, conflicting,
        "result.conflicts[0].conflicting must equal conflicting"
    );
    assert_eq!(result.errors.len(), 1, "result.errors.len() must equal 1");
    assert_eq!(
        result.errors[0].code,
        DedupErrorCode::ConflictingPayload,
        "result.errors[0].code must equal DedupErrorCode::ConflictingPayload"
    );
    assert_eq!(
        result.errors[0].key,
        EventKey {
            session_id: "sess-1".to_owned(),
            task_id: "task-1".to_owned(),
            event_id: "evt-1".to_owned(),
        },
        "result.errors[0].key must equal EventKey {{ session_id: \"sess-1\".to_owned(), t..."
    );
}

#[test]
fn distinct_event_ids_are_all_kept() {
    let first = base_event();
    let mut second = base_event();
    second.event_id = "evt-2".to_owned();

    let result = deduplicate(vec![first.clone(), second.clone()]);
    assert!(result.is_valid(), "expected: result.is_valid()");
    assert_eq!(
        result.events,
        vec![first, second],
        "result.events must equal vec![first, second]"
    );
    assert!(
        result.duplicates.is_empty(),
        "expected: result.duplicates.is_empty()"
    );
    assert!(
        result.conflicts.is_empty(),
        "expected: result.conflicts.is_empty()"
    );
}

#[test]
fn dedup_rejects_semantically_invalid_events() {
    let mut empty_task = base_event();
    empty_task.task_id.clear();

    let mut zero_sequence = base_event();
    zero_sequence.event_id = "evt-2".to_owned();
    zero_sequence.sequence = 0;

    let result = deduplicate(vec![empty_task.clone(), zero_sequence.clone()]);

    assert!(result.invalid(), "invalid events must invalidate the run");
    assert!(
        result.events.is_empty(),
        "invalid events never enter events"
    );
    assert!(
        result.duplicates.is_empty(),
        "expected: result.duplicates.is_empty()"
    );
    assert!(
        result.conflicts.is_empty(),
        "expected: result.conflicts.is_empty()"
    );
    assert_eq!(
        result.invalid_events.len(),
        2,
        "result.invalid_events.len() must equal 2"
    );
    assert_eq!(
        result.invalid_events[0].event, empty_task,
        "result.invalid_events[0].event must equal empty_task"
    );
    assert!(
        result.invalid_events[0].issues.iter().any(|issue| {
            issue.kind == ValidationIssueKind::EmptyField && issue.path == "task_id"
        }),
        "expected: result.invalid_events[0].issues.iter().any(|i..."
    );
    assert_eq!(
        result.invalid_events[1].event, zero_sequence,
        "result.invalid_events[1].event must equal zero_sequence"
    );
    assert!(
        result.invalid_events[1]
            .issues
            .iter()
            .any(|issue| issue.kind == ValidationIssueKind::InvalidSequence),
        "expected: result.invalid_events[1] .issues .iter() .any..."
    );
    assert_eq!(result.errors.len(), 2, "result.errors.len() must equal 2");
    assert!(
        result
            .errors
            .iter()
            .all(|error| error.code == DedupErrorCode::InvalidEvent),
        "expected: result .errors .iter() .all(|error| error.cod..."
    );
}

#[test]
fn dedup_accepts_events_with_only_warning_issues() {
    let mut event = base_event();
    event.extra.insert("future_field".to_owned(), json!(1));
    assert!(
        event
            .validate()
            .iter()
            .all(|issue| issue.severity == IssueSeverity::Warning),
        "expected: event .validate() .iter() .all(|issue| issue...."
    );

    let result = deduplicate(vec![event.clone()]);

    assert!(result.is_valid(), "expected: result.is_valid()");
    assert_eq!(
        result.events,
        vec![event],
        "result.events must equal vec![event]"
    );
    assert!(
        result.invalid_events.is_empty(),
        "expected: result.invalid_events.is_empty()"
    );
    assert!(
        result.errors.is_empty(),
        "expected: result.errors.is_empty()"
    );
}

#[test]
fn invalid_event_does_not_block_later_valid_event_with_same_key() {
    let mut invalid = base_event();
    invalid.sequence = 0;
    let valid = base_event();

    let result = deduplicate(vec![invalid.clone(), valid.clone()]);

    assert!(
        result.invalid(),
        "the rejected record must invalidate the run"
    );
    assert_eq!(
        result.events,
        vec![valid],
        "later valid event with the same identity must be kept"
    );
    assert_eq!(
        result.invalid_events.len(),
        1,
        "result.invalid_events.len() must equal 1"
    );
    let record: &InvalidEventRecord = &result.invalid_events[0];
    assert_eq!(record.event, invalid, "record.event must equal invalid");
    assert!(
        record
            .issues
            .iter()
            .any(|issue| issue.kind == ValidationIssueKind::InvalidSequence),
        "expected: record .issues .iter() .any(|issue| issue.kin..."
    );
    assert!(
        result.duplicates.is_empty(),
        "expected: result.duplicates.is_empty()"
    );
    assert!(
        result.conflicts.is_empty(),
        "expected: result.conflicts.is_empty()"
    );
    assert_eq!(result.errors.len(), 1, "result.errors.len() must equal 1");
    assert_eq!(
        result.errors[0].code,
        DedupErrorCode::InvalidEvent,
        "result.errors[0].code must equal DedupErrorCode::InvalidEvent"
    );
    assert_eq!(
        result.errors[0].key,
        EventKey {
            session_id: "sess-1".to_owned(),
            task_id: "task-1".to_owned(),
            event_id: "evt-1".to_owned(),
        },
        "result.errors[0].key must equal EventKey {{ session_id: \"sess-1\".to_owned(), t..."
    );
}

#[test]
fn interaction_round_id_is_required_for_active_phases() {
    for phase in [
        LogPhase::Sampler,
        LogPhase::Tool,
        LogPhase::Retry,
        LogPhase::Fallback,
    ] {
        let mut event = base_event();
        event.phase = phase;
        event.interaction_round_id = None;
        if phase == LogPhase::Tool {
            event.tool_call_id = Some("call-1".to_owned());
        }
        let issues = issues_of(&event, ValidationIssueKind::MissingAssociationId);
        assert_eq!(
            issues.len(),
            1,
            "phase {phase:?} must require interaction_round_id"
        );
        assert_eq!(
            issues[0].path, "interaction_round_id",
            "issues[0].path must equal \"interaction_round_id\""
        );
        assert_eq!(
            issues[0].severity,
            IssueSeverity::Error,
            "issues[0].severity must equal IssueSeverity::Error"
        );
    }

    let mut compaction = base_event();
    compaction.phase = LogPhase::Compaction;
    compaction.observation_id = Some("obs-1".to_owned());
    compaction.interaction_round_id = None;
    assert!(
        compaction.validate().is_empty(),
        "compaction may omit interaction_round_id"
    );

    let mut system = base_event();
    system.phase = LogPhase::System;
    system.outcome = None;
    system.request_id = None;
    system.interaction_round_id = None;
    assert!(
        system.validate().is_empty(),
        "system may omit interaction_round_id"
    );

    for phase in [LogPhase::Sampler, LogPhase::System] {
        let mut event = base_event();
        event.phase = phase;
        event.interaction_round_id = Some("   ".to_owned());
        if phase == LogPhase::System {
            event.outcome = None;
            event.request_id = None;
        }
        let issues = issues_of(&event, ValidationIssueKind::EmptyField);
        assert_eq!(
            issues.len(),
            1,
            "phase {phase:?} must reject a blank interaction_round_id"
        );
        assert_eq!(
            issues[0].path, "interaction_round_id",
            "issues[0].path must equal \"interaction_round_id\""
        );
        assert_eq!(
            issues[0].severity,
            IssueSeverity::Error,
            "issues[0].severity must equal IssueSeverity::Error"
        );
    }
}

#[test]
fn reserved_extra_fields_are_errors_and_invalidate_dedup() {
    for key in ["sequence", "event_id", "ctx"] {
        let mut event = base_event();
        event.extra.insert(key.to_owned(), json!("shadow"));

        let issues = issues_of(&event, ValidationIssueKind::ReservedField);
        assert_eq!(
            issues.len(),
            1,
            "extra[{key:?}] colliding with the envelope must be an error"
        );
        assert_eq!(issues[0].path, key, "issues[0].path must equal key");
        assert_eq!(
            issues[0].severity,
            IssueSeverity::Error,
            "issues[0].severity must equal IssueSeverity::Error"
        );
        assert!(
            issues_of(&event, ValidationIssueKind::UnknownField).is_empty(),
            "reserved keys must not be downgraded to unknown-field warnings"
        );

        let result = deduplicate(vec![event]);
        assert!(result.invalid(), "reserved extra must invalidate dedup");
        assert_eq!(
            result.invalid_events.len(),
            1,
            "result.invalid_events.len() must equal 1"
        );
        assert_eq!(result.errors.len(), 1, "result.errors.len() must equal 1");
        assert_eq!(
            result.errors[0].code,
            DedupErrorCode::InvalidEvent,
            "result.errors[0].code must equal DedupErrorCode::InvalidEvent"
        );
    }
}

#[test]
fn blank_optional_association_ids_are_empty_field_errors() {
    let mut event = base_event();
    event.phase = LogPhase::System;
    event.outcome = None;
    event.request_id = Some(" ".to_owned());
    event.tool_call_id = Some("\t".to_owned());
    event.observation_id = Some(String::new());
    event.parent_request_id = Some(" \n".to_owned());
    event.interaction_round_id = Some("   ".to_owned());

    let issues = issues_of(&event, ValidationIssueKind::EmptyField);
    let paths: Vec<&str> = issues.iter().map(|issue| issue.path.as_str()).collect();
    assert_eq!(
        paths.len(),
        5,
        "every present-but-blank id must be reported"
    );
    for path in [
        "request_id",
        "tool_call_id",
        "observation_id",
        "parent_request_id",
        "interaction_round_id",
    ] {
        assert!(paths.contains(&path), "missing EmptyField issue for {path}");
    }
    assert!(
        issues
            .iter()
            .all(|issue| issue.severity == IssueSeverity::Error),
        "expected: issues .iter() .all(|issue| issue.severity ==..."
    );
}

#[test]
fn read_then_dedup_round_trip() {
    let line = serde_json::to_string(&base_event()).expect("serialize");
    let results = read_jsonl(format!("{line}\n{line}\n").as_bytes());
    assert_eq!(results.len(), 2, "results.len() must equal 2");
    let events: Vec<LogEvent> = results
        .into_iter()
        .map(|result| result.expect("valid line"))
        .collect();

    let result = deduplicate(events);
    assert_eq!(result.events.len(), 1, "result.events.len() must equal 1");
    assert_eq!(
        result.duplicates.len(),
        1,
        "result.duplicates.len() must equal 1"
    );
    assert!(result.is_valid(), "expected: result.is_valid()");
}

#[test]
fn progress_phase_roundtrips_like_every_other_phase() {
    let mut event = base_event();
    event.phase = LogPhase::Progress;
    event.tool_call_id = Some("call-1".to_owned());

    let json = serde_json::to_string(&event).expect("serialize");
    assert!(
        json.contains("\"phase\":\"progress\""),
        "missing \"phase\":\"progress\" in {json}"
    );

    let parsed: LogEvent = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed, event, "parsed must equal event");
    assert!(
        event.validate().is_empty(),
        "a fully attributed progress event must be valid"
    );
}

#[test]
fn progress_phase_requires_the_tool_call_it_reports() {
    let mut event = base_event();
    event.phase = LogPhase::Progress;
    event.tool_call_id = None;
    let issues = issues_of(&event, ValidationIssueKind::MissingAssociationId);
    assert_eq!(issues.len(), 1, "issues.len() must equal 1");
    assert_eq!(
        issues[0].path, "tool_call_id",
        "issues[0].path must equal \"tool_call_id\""
    );

    let mut event = base_event();
    event.phase = LogPhase::Progress;
    event.tool_call_id = Some("call-1".to_owned());
    event.interaction_round_id = None;
    let issues = issues_of(&event, ValidationIssueKind::MissingAssociationId);
    assert_eq!(
        issues.len(),
        1,
        "progress events must name their interaction round"
    );
    assert_eq!(
        issues[0].path, "interaction_round_id",
        "issues[0].path must equal \"interaction_round_id\""
    );
}

#[test]
fn known_event_names_are_the_closed_production_vocabulary() {
    assert_eq!(
        KNOWN_EVENT_NAMES,
        [
            "harness.task.cost.detail",
            "harness.task.cost.sampler_metrics",
            "harness.task.progress",
            "harness.task.cost.summary",
        ]
    );
}

#[test]
fn known_event_names_pass_validation() {
    for name in KNOWN_EVENT_NAMES {
        let mut event = base_event();
        event.event = (*name).to_owned();
        assert!(
            event.validate().is_empty(),
            "`{name}` is a known event name"
        );
    }
}

#[test]
fn unknown_but_well_formed_event_names_are_rejected() {
    for name in ["request.started", "sampler_metrics.attempt_2", "a.b"] {
        let mut event = base_event();
        event.event = name.to_owned();
        let issues = issues_of(&event, ValidationIssueKind::InvalidEventName);
        assert_eq!(
            issues.len(),
            1,
            "`{name}` must produce exactly one InvalidEventName issue"
        );
        assert_eq!(issues[0].path, "event");
        assert_eq!(issues[0].severity, IssueSeverity::Error);
        assert_eq!(issues[0].value, Some(Value::String(name.to_owned())));
        assert!(
            issues[0].message.contains("unknown event name"),
            "unknown names must be distinguishable from malformed names: {}",
            issues[0].message
        );
    }
}

#[test]
fn malformed_event_names_are_rejected() {
    for name in [
        "",
        " ",
        "progress",
        "Progress.started",
        "harness.task.Progress",
        "request started",
        "request..started",
        ".started",
        "started.",
        "request.1st",
        "request.st-arted",
        "request.started ",
        "harness..task",
    ] {
        let mut event = base_event();
        event.event = name.to_owned();
        let issues = issues_of(&event, ValidationIssueKind::InvalidEventName);
        assert_eq!(
            issues.len(),
            1,
            "`{name}` must produce exactly one InvalidEventName issue"
        );
        assert_eq!(
            issues[0].path, "event",
            "issues[0].path must equal \"event\""
        );
        assert_eq!(
            issues[0].severity,
            IssueSeverity::Error,
            "issues[0].severity must equal IssueSeverity::Error"
        );
        assert!(
            issues[0].message.contains("dotted name"),
            "malformed names must be distinguishable from unknown names: {}",
            issues[0].message
        );
        assert_eq!(
            issues[0].value,
            Some(Value::String(name.to_owned())),
            "the offending raw value must be reported"
        );
    }
}
