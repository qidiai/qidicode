//! Verified-progress tests (child of `cost_events_progress`).
//!
//! Split alongside the emitter code: the three-way classification, the
//! verification-command heuristic, the tracker's dedupe / cross-session /
//! capacity rules, the event contract and the fail-closed attribution rules
//! are tested next to their definitions.

use super::*;
use cf_tools::types::output::{BashOutput, TextOutput, ToolOutput, ToolRunResult};
use sha2::{Digest, Sha256};

fn bash_result(command: &str, exit_code: i32) -> ToolRunResult {
    ToolRunResult {
        output: ToolOutput::Bash(BashOutput {
            output: Vec::new(),
            output_for_prompt: String::new(),
            exit_code,
            command: command.to_string(),
            truncated: false,
            signal: None,
            timed_out: false,
            description: None,
            current_dir: String::new(),
            output_file: String::new(),
            total_bytes: 0,
            output_delta: None,
            was_bare_echo: false,
            capture: None,
        }),
        prompt_text: "receipt".to_string(),
        effective_tool_name: None,
    }
}

fn text_result(receipt: &str) -> ToolRunResult {
    ToolRunResult {
        output: ToolOutput::Text(TextOutput {
            text: receipt.to_string(),
            consumed_completion_task_id: None,
        }),
        prompt_text: receipt.to_string(),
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

fn progress_event_value(
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    kind: ProgressKind,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> Option<serde_json::Value> {
    progress_event(
        "s",
        task_id,
        tool_call_id,
        tool_name,
        kind,
        "hash-abc",
        7,
        interaction_round_id,
        parent_request_id,
    )
}

/// The three kinds come from three different kinds of real evidence: a
/// verification command's exit code, a write tool's success, and any other
/// successful receipt.
#[test]
fn three_kinds_are_classified_from_tool_evidence() {
    let verification = bash_result("cargo test -p cf-shell", 0);
    assert_eq!(
        classify_progress("run_terminal_command", &verification.output),
        ProgressKind::VerificationPassed
    );

    for write_tool in [
        "search_replace",
        "write",
        "write_file",
        "create_file",
        "edit",
        "apply_patch",
        "hashline_edit",
    ] {
        assert_eq!(
            classify_progress(write_tool, &text_result("applied").output),
            ProgressKind::ArtifactWrite,
            "{write_tool} is a write-class tool"
        );
    }

    for other_tool in [
        "read_file",
        "grep",
        "list_dir",
        "web_search",
        "spawn_subagent",
    ] {
        assert_eq!(
            classify_progress(other_tool, &text_result("ok").output),
            ProgressKind::NovelReceipt,
            "{other_tool} is not a write-class tool"
        );
    }
}

/// A bash receipt only counts as verification when the command's *tail* was
/// a verification command. The exit code is what makes it evidence, so the
/// heuristic may be liberal about spelling — but it may only look at the
/// last segment: a pipeline or chain reports the exit code of its tail.
#[test]
fn verification_heuristic_covers_the_documented_runners() {
    for command in [
        "cargo test",
        "cargo test -p cf-shell --lib",
        "cargo check --workspace",
        "pytest",
        "pytest tests/test_x.py",
        "python -m pytest",
        "poetry run pytest",
        "npm test",
        "pnpm test",
        "yarn test",
        "go test ./...",
        "dotnet test",
        "mvn test",
        "mvn -B test",
        "gradle test",
        "./gradlew test",
        "cd /repo && cargo test",
        // The tail is the suite, so the suite owns the exit code.
        "cd /repo\ncargo test",
        // Redirection is not a control operator: one segment, suite included.
        "cargo test > test.log",
        // Trailing whitespace / newline is inert.
        "cargo test\n",
        "CARGO_TARGET_DIR=C:\\tmp cargo test -j 4",
        "sudo env FOO=bar cargo test",
    ] {
        assert!(
            is_verification_command(command),
            "`{command}` must be recognized as a verification command"
        );
    }

    for command in [
        "cargo build --release",
        "cargo run --bin qidi",
        "npm run build",
        "echo cargo test",
        "ls -la",
        "git status",
        "",
        // Tail-only: the tail is not the suite, so its exit 0 says nothing
        // about the suite.
        "cargo test | tail -20",
        "cargo test || true",
        "cargo test; echo done",
        "cargo test && echo ok",
        // Trailing control operator: empty tail, no verification claim.
        "cargo test &",
        "cargo test |",
        "cargo test;",
    ] {
        assert!(
            !is_verification_command(command),
            "`{command}` must not be recognized as a verification command"
        );
    }
}

/// A non-zero bash run is not verification evidence — and it is a logical
/// error, so the dispatch-site gate never lets it reach the emitter either.
#[test]
fn bash_nonzero_exit_is_not_verification() {
    let failed = bash_result("cargo test", 3);
    assert!(
        failed.output.is_error(),
        "a non-zero bash exit is a logical tool failure"
    );
    assert_eq!(
        classify_progress("run_terminal_command", &failed.output),
        ProgressKind::NovelReceipt
    );
}

/// The classifier inherits the heuristic's tail-only rule: an exit-0 pipeline
/// or chain whose tail is not the suite is a novel receipt, never
/// verification — the exit 0 belongs to `tail`/`true`/`echo`, not to the
/// suite that ran inside the pipeline.
#[test]
fn bash_pipeline_exit_zero_is_novel_receipt_not_verification() {
    for command in [
        "cargo test | tail -20",
        "cargo test || true",
        "cargo test; echo done",
        "cargo test && echo ok",
        "cargo test &",
        "cargo test |",
    ] {
        let result = bash_result(command, 0);
        assert!(
            !result.output.is_error(),
            "`{command}` exits 0 — that is exactly the false positive"
        );
        assert_eq!(
            classify_progress("run_terminal_command", &result.output),
            ProgressKind::NovelReceipt,
            "`{command}` exits 0 through its tail, not through the suite"
        );
    }

    // The tail may still be the suite: redirection keeps one segment.
    let redirected = bash_result("cargo test > test.log", 0);
    assert_eq!(
        classify_progress("run_terminal_command", &redirected.output),
        ProgressKind::VerificationPassed
    );
}

/// An unrecognized tool name never upgrades to artifact write: the whitelist
/// is closed, so a future write tool starts as a novel receipt.
#[test]
fn unknown_write_tool_falls_to_novel_receipt() {
    assert_eq!(
        classify_progress("future_write_tool", &text_result("ok").output),
        ProgressKind::NovelReceipt
    );
    assert_eq!(
        classify_progress("", &text_result("ok").output),
        ProgressKind::NovelReceipt
    );
}

/// Same tool + same arguments + same receipt is one fact: it registers
/// progress once. Any difference is new evidence.
#[test]
fn tracker_dedupes_identical_evidence_within_one_session() {
    let tracker = ProgressTracker::new();
    let hash = evidence_hash("read_file", r#"{"path":"a.rs"}"#, b"receipt");
    assert!(tracker.insert_if_new("s1", &hash));
    assert!(!tracker.insert_if_new("s1", &hash));
    assert_eq!(tracker.len(), 1);

    let other_receipt = evidence_hash("read_file", r#"{"path":"a.rs"}"#, b"other receipt");
    assert!(tracker.insert_if_new("s1", &other_receipt));
    assert_eq!(tracker.len(), 2);

    let other_args = evidence_hash("read_file", r#"{"path":"b.rs"}"#, b"receipt");
    assert!(tracker.insert_if_new("s1", &other_args));
    assert_eq!(tracker.len(), 3);
}

/// Two sessions never dedupe against each other: the session id is part of
/// the key, so an identical receipt in another session is that session's own
/// progress.
#[test]
fn tracker_does_not_dedupe_across_sessions() {
    let tracker = ProgressTracker::new();
    let hash = evidence_hash("read_file", "{}", b"receipt");
    assert!(tracker.insert_if_new("s1", &hash));
    assert!(tracker.insert_if_new("s2", &hash));
    assert_eq!(tracker.len(), 2);
}

/// The tracker never grows without bound: at capacity the set is cleared and
/// the clear is counted. The degraded mode may re-count old evidence, but the
/// memory stays capped.
#[test]
fn tracker_stays_bounded_at_capacity() {
    let tracker = ProgressTracker::new();
    for i in 0..PROGRESS_CAPACITY {
        assert!(tracker.insert_if_new("s", &format!("evidence-{i}")));
    }
    assert_eq!(tracker.len(), PROGRESS_CAPACITY);
    assert_eq!(tracker.capacity_clears(), 0);

    assert!(tracker.insert_if_new("s", "evidence-new"));
    assert_eq!(tracker.len(), 1);
    assert_eq!(tracker.capacity_clears(), 1);

    // Fail-closed degrade: cleared evidence counts as new again, and the set
    // is still bounded afterwards.
    assert!(tracker.insert_if_new("s", "evidence-0"));
    assert_eq!(tracker.len(), 2);
    assert_eq!(tracker.capacity_clears(), 1);
}

/// The evidence hash is a digest only: the command, arguments and receipt
/// text are not recoverable from it.
#[test]
fn evidence_hash_is_a_digest_without_plaintext() {
    let tool_name = "run_terminal_command";
    let raw_arguments = r#"{"command":"cargo test"}"#;
    let receipt = b"test result: ok. 3 passed";
    let hash = evidence_hash(tool_name, raw_arguments, receipt);

    let mut hasher = Sha256::new();
    for bytes in [
        tool_name.as_bytes(),
        raw_arguments.as_bytes(),
        receipt.as_slice(),
    ] {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    assert_eq!(hash, format!("{:x}", hasher.finalize()));
    assert_eq!(hash.len(), 64);
    assert!(
        hash.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );

    // A different receipt with the same tool/arguments is different evidence.
    assert_ne!(
        hash,
        evidence_hash(tool_name, raw_arguments, b"test result: FAILED")
    );
}

/// The hash frames every field with its length, so a shifted field boundary
/// cannot impersonate another input: ("ab","c") and ("a","bc") differ.
#[test]
fn evidence_hash_length_prefixes_each_field() {
    let receipt = b"receipt";
    assert_ne!(
        evidence_hash("ab", "c", receipt),
        evidence_hash("a", "bc", receipt),
        "a shifted field boundary must not collide"
    );
    // Same fields under the same framing stay stable.
    assert_eq!(
        evidence_hash("ab", "c", receipt),
        evidence_hash("ab", "c", receipt),
    );
}

/// One contract for every progress event: kind selects `progress_kind`,
/// `verification_level` and the event id; the ids and the outcome are
/// mandatory; nothing but a hash describes the evidence.
#[test]
fn progress_event_matches_contract() {
    let cases = [
        (ProgressKind::VerificationPassed, "command_exit"),
        (ProgressKind::ArtifactWrite, "tool_success"),
        (ProgressKind::NovelReceipt, "tool_receipt"),
    ];
    for (kind, verification_level) in cases {
        let event = progress_event_value(
            Some("t"),
            "call-1",
            "search_replace",
            kind,
            Some("round:req-1"),
            Some("req-1"),
        )
        .expect("full attribution must build an event");

        // The ctx `event` field is closed to the same dotted shape as the
        // unified-log message key, so both name the same payload kind.
        assert_eq!(event["event"], "harness.task.progress");
        assert_eq!(event["event"], PROGRESS_EVENT_KIND);
        assert_eq!(PROGRESS_EVENT, "harness.task.progress");
        assert_eq!(event["schema_version"], 1);
        assert_eq!(
            event["event_id"],
            format!("progress:call-1:{}:7", kind.as_str())
        );
        assert_eq!(event["session_id"], "s");
        assert_eq!(event["task_id"], "t");
        assert_eq!(event["tool_call_id"], "call-1");
        assert_eq!(event["tool_name"], "search_replace");

        // Round/parent linkage: the signal joins the round of the model
        // response that produced the call and names that request.
        assert_eq!(event["interaction_round_id"], "round:req-1");
        assert_eq!(event["parent_request_id"], "req-1");

        assert_eq!(event["sequence"], 7);
        assert_eq!(event["progress_kind"], kind.as_str());
        assert_eq!(event["verification_level"], verification_level);
        assert_eq!(event["evidence_hash"], "hash-abc");
        assert_eq!(event["outcome"], "ok");
        assert_eq!(kind.verification_level(), verification_level);

        assert_eq!(
            sorted_keys(&event),
            vec![
                "event",
                "event_id",
                "evidence_hash",
                "interaction_round_id",
                "outcome",
                "parent_request_id",
                "phase",
                "progress_kind",
                "schema_version",
                "sequence",
                "session_id",
                "task_id",
                "tool_call_id",
                "tool_name",
                "verification_level",
            ]
        );
        // The phase discriminator keeps the progress payload inside the
        // cf-log phase vocabulary.
        assert_eq!(event["phase"], "progress");
    }
}

/// No command, path, argument, content or receipt text ever enters the event:
/// only the digest survives.
#[test]
fn progress_event_carries_no_raw_evidence() {
    let command = "cargo test --features secret-token";
    let raw_arguments = r#"{"command":"cargo test --features secret-token"}"#;
    let result = bash_result(command, 0);
    let hash = evidence_hash(
        "run_terminal_command",
        raw_arguments,
        result.prompt_text.as_bytes(),
    );
    let event = progress_event(
        "s",
        Some("t"),
        "call-1",
        "run_terminal_command",
        ProgressKind::VerificationPassed,
        &hash,
        7,
        Some("round:req-1"),
        Some("req-1"),
    )
    .expect("full attribution must build an event");

    let serialized = event.to_string();
    for secret in [
        "secret-token",
        command,
        raw_arguments,
        "cargo test",
        "receipt",
    ] {
        assert!(
            !serialized.contains(secret),
            "the event must not carry `{secret}`"
        );
    }
    assert_eq!(event["evidence_hash"], hash.as_str());
}

/// A progress signal that cannot name its task, its round, the model request
/// that produced it, or its tool identity is skipped — never synthesized with
/// null association fields.
#[test]
fn progress_event_requires_full_attribution() {
    // Missing task id.
    assert!(
        progress_event_value(
            None,
            "call-1",
            "read_file",
            ProgressKind::NovelReceipt,
            Some("round:req-1"),
            Some("req-1")
        )
        .is_none()
    );
    // Missing interaction round.
    assert!(
        progress_event_value(
            Some("t"),
            "call-1",
            "read_file",
            ProgressKind::NovelReceipt,
            None,
            Some("req-1")
        )
        .is_none()
    );
    // Missing parent model request.
    assert!(
        progress_event_value(
            Some("t"),
            "call-1",
            "read_file",
            ProgressKind::NovelReceipt,
            Some("round:req-1"),
            None
        )
        .is_none()
    );
    // Empty tool identities.
    assert!(
        progress_event_value(
            Some("t"),
            "",
            "read_file",
            ProgressKind::NovelReceipt,
            Some("round:req-1"),
            Some("req-1")
        )
        .is_none()
    );
    assert!(
        progress_event_value(
            Some("t"),
            "call-1",
            "",
            ProgressKind::NovelReceipt,
            Some("round:req-1"),
            Some("req-1")
        )
        .is_none()
    );
}

/// End to end through the emitter: one successful receipt emits once, the
/// identical receipt is deduped, and a changed receipt is new progress.
#[test]
fn emit_verified_progress_dedupes_identical_receipts() {
    let tracker = ProgressTracker::new();
    let result = bash_result("cargo test", 0);
    let args = r#"{"command":"cargo test"}"#;

    assert!(
        emit_verified_progress(
            &tracker,
            "s",
            Some("t"),
            "call-1",
            "run_terminal_command",
            args,
            &result,
            Some("round:req-1"),
            Some("req-1"),
            &SessionCostAggregator::new(),
        ),
        "a fresh successful verification receipt is progress"
    );
    assert!(
        !emit_verified_progress(
            &tracker,
            "s",
            Some("t"),
            "call-1",
            "run_terminal_command",
            args,
            &result,
            Some("round:req-1"),
            Some("req-1"),
            &SessionCostAggregator::new(),
        ),
        "the same tool, arguments and receipt is not new progress"
    );
    assert_eq!(tracker.len(), 1);

    let mut changed = bash_result("cargo test", 0);
    changed.prompt_text = "test result: ok. 5 passed".to_string();
    assert!(
        emit_verified_progress(
            &tracker,
            "s",
            Some("t"),
            "call-1",
            "run_terminal_command",
            args,
            &changed,
            Some("round:req-1"),
            Some("req-1"),
            &SessionCostAggregator::new(),
        ),
        "a different receipt is new evidence"
    );
    assert_eq!(tracker.len(), 2);
}

/// A skipped signal must not burn its evidence key: once the missing
/// attribution arrives, the same receipt still emits.
#[test]
fn emit_verified_progress_skips_without_attribution() {
    let tracker = ProgressTracker::new();
    let result = text_result("applied");

    assert!(
        !emit_verified_progress(
            &tracker,
            "s",
            None,
            "call-1",
            "search_replace",
            "{}",
            &result,
            Some("round:req-1"),
            Some("req-1"),
            &SessionCostAggregator::new(),
        ),
        "a missing task id skips the signal"
    );
    assert!(
        !emit_verified_progress(
            &tracker,
            "s",
            Some("t"),
            "call-1",
            "search_replace",
            "{}",
            &result,
            None,
            Some("req-1"),
            &SessionCostAggregator::new(),
        ),
        "a missing interaction round skips the signal"
    );
    assert!(
        !emit_verified_progress(
            &tracker,
            "s",
            Some("t"),
            "call-1",
            "search_replace",
            "{}",
            &result,
            Some("round:req-1"),
            None,
            &SessionCostAggregator::new(),
        ),
        "a missing parent request skips the signal"
    );
    assert_eq!(
        tracker.len(),
        0,
        "a skipped signal must not remember its evidence"
    );

    assert!(
        emit_verified_progress(
            &tracker,
            "s",
            Some("t"),
            "call-1",
            "search_replace",
            "{}",
            &result,
            Some("round:req-1"),
            Some("req-1"),
            &SessionCostAggregator::new(),
        ),
        "the same receipt still emits once attribution is complete"
    );
    assert_eq!(tracker.len(), 1);
}
