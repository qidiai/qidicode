//! Tests for the E1-B2 receipt renderer.

use super::*;
use crate::computer::types::{
    CaptureRange, ErrorWindow, TerminalCaptureSummary, TerminalReceiptMetadata,
};

const BUDGET: usize = crate::DEFAULT_TOOL_OUTPUT_BYTES; // 40_000

fn meta() -> TerminalReceiptMetadata {
    TerminalReceiptMetadata {
        task_id: "call-1".to_string(),
        command_hash: "abc123".to_string(),
        cwd: "/work/dir".to_string(),
        start_time_unix_ms: 1_000,
        end_time_unix_ms: Some(2_000),
        owner_session_id: Some("sess-9".to_string()),
        pid: Some(42),
        output_file: "/tmp/out.log".to_string(),
        total_bytes: 1_234,
    }
}

fn capture() -> TerminalCaptureSummary {
    TerminalCaptureSummary {
        capture_hash: Some("capthash".to_string()),
        capture_bytes: 10,
        capture_complete: true,
        capture_incomplete_reason: None,
        retained_file_hash: Some("retainedhash".to_string()),
        retained_bytes: Some(10),
        evidence_incomplete: false,
        evidence_incomplete_reasons: vec![],
        omitted_ranges: vec![],
        error_windows: vec![],
        error_windows_truncated: false,
        stream_order: "actor_observed".to_string(),
    }
}

fn window(stream: CaptureStream, start: u64, end: u64, rule: &str, preview: &str) -> ErrorWindow {
    ErrorWindow {
        stream,
        start,
        end,
        rule: rule.to_string(),
        window_sha256: "deadbeef".to_string(),
        preview: preview.to_string(),
    }
}

fn render(
    output: &str,
    capture: &TerminalCaptureSummary,
    metadata: &TerminalReceiptMetadata,
    budget: usize,
) -> Result<TerminalReceipt, ReceiptRenderError> {
    render_receipt(output, 0, None, false, false, capture, metadata, budget)
}

#[test]
fn renders_status_capture_and_output() {
    let receipt = render("hello\n", &capture(), &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.len() <= BUDGET);
    assert!(r.contains("[terminal receipt]"), "{r}");
    assert!(r.contains("exit: 0"), "{r}");
    assert!(r.contains("task_id: call-1"), "{r}");
    assert!(r.contains("command_hash: abc123"), "{r}");
    assert!(r.contains("cwd: /work/dir"), "{r}");
    assert!(r.contains("start_ms: 1000"), "{r}");
    assert!(r.contains("end_ms: 2000"), "{r}");
    assert!(r.contains("pid: 42"), "{r}");
    assert!(r.contains("owner_session_id: sess-9"), "{r}");
    assert!(r.contains("output_file: /tmp/out.log"), "{r}");
    assert!(r.contains("total_bytes: 1234"), "{r}");
    assert!(r.contains("[capture evidence]"), "{r}");
    assert!(r.contains("capture_hash: capthash"), "{r}");
    assert!(r.contains("retained_file_hash: retainedhash"), "{r}");
    assert!(r.contains("[output]"), "{r}");
    assert!(r.contains("hello"), "{r}");
}

#[test]
fn capture_and_retained_hashes_are_layered() {
    // The two evidence layers must be distinct and both surfaced.
    let mut cap = capture();
    cap.capture_hash = Some("CAPTURE_LAYER".to_string());
    cap.retained_file_hash = Some("RETAINED_LAYER".to_string());
    let r = render("x\n", &cap, &meta(), BUDGET).unwrap().rendered;
    assert!(r.contains("capture_hash: CAPTURE_LAYER"), "{r}");
    assert!(r.contains("retained_file_hash: RETAINED_LAYER"), "{r}");
}

#[test]
fn budget_is_a_hard_upper_bound_head_and_tail_present() {
    let output = format!("HEAD{}\nTAIL", "x".repeat(200_000));
    let receipt = render(&output, &capture(), &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.len() <= BUDGET, "rendered {} > budget", r.len());
    assert!(r.contains("HEAD"), "head must survive");
    assert!(r.contains("TAIL"), "tail must survive");
    assert!(r.contains("omitted"), "omitted marker required");
    // Status header must survive truncation (highest priority).
    assert!(r.contains("[terminal receipt]"));
    assert!(r.contains("task_id: call-1"));
}

#[test]
fn long_single_line_no_newline_is_utf8_safe() {
    let output = "é".repeat(60_000); // 2 bytes each -> 120k bytes, no newline
    let receipt = render(&output, &capture(), &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.len() <= BUDGET);
    // Valid UTF-8 by construction; confirm char boundary safety by re-encoding.
    assert!(std::str::from_utf8(r.as_bytes()).is_ok());
    assert!(r.contains("omitted"));
}

#[test]
fn non_utf8_lossy_replacement_char_is_preserved_and_safe() {
    // Non-UTF-8 bytes are lossy-decoded upstream; simulate the replacement char.
    let output = format!("{}", "\u{FFFD}".repeat(50_000));
    let receipt = render(&output, &capture(), &meta(), BUDGET).expect("render ok");
    assert!(receipt.rendered.len() <= BUDGET);
    assert!(std::str::from_utf8(receipt.rendered.as_bytes()).is_ok());
}

#[test]
fn ansi_is_expected_already_stripped_normalized_input() {
    // The renderer only truncates; ANSI stripping happens in make_output_for_prompt.
    let raw = "\u{1b}[31mred\u{1b}[0m\n";
    let normalized = crate::types::output::BashOutput::make_output_for_prompt(raw);
    let receipt = render(&normalized, &capture(), &meta(), BUDGET).expect("render ok");
    assert!(receipt.rendered.contains("red"));
    assert!(!receipt.rendered.contains('\u{1b}'), "ANSI must be gone");
}

#[test]
fn error_windows_metadata_and_preview_rendered() {
    let mut cap = capture();
    cap.error_windows = vec![
        window(CaptureStream::Stderr, 100, 200, "failed", "fatal: boom"),
        window(
            CaptureStream::Stdout,
            300,
            350,
            "panicked",
            "thread 'x' panicked",
        ),
    ];
    let r = render("ok\n", &cap, &meta(), BUDGET).unwrap().rendered;
    assert!(r.contains("[error windows] count=2"), "{r}");
    assert!(
        r.contains("#0 rule=failed stream=stderr range=[100,200) sha256=deadbeef"),
        "{r}"
    );
    assert!(
        r.contains("#1 rule=panicked stream=stdout range=[300,350)"),
        "{r}"
    );
    assert!(r.contains("#0 preview: fatal: boom"), "{r}");
    assert!(r.contains("#1 preview: thread 'x' panicked"), "{r}");
}

#[test]
fn error_windows_prioritized_over_ordinary_output_and_never_removed() {
    let mut cap = capture();
    cap.error_windows = vec![window(
        CaptureStream::Stderr,
        10,
        20,
        "failed",
        "CRITICAL ERROR CONTENT",
    )];
    let output = "y".repeat(200_000);
    let receipt = render(&output, &cap, &meta(), BUDGET).unwrap();
    let r = &receipt.rendered;
    assert!(r.len() <= BUDGET);
    // The window + preview survive even though the ordinary output is huge.
    assert!(
        r.contains("rule=failed"),
        "window metadata must not be removed"
    );
    assert!(
        r.contains("CRITICAL ERROR CONTENT"),
        "preview must survive when it fits"
    );
}

#[test]
fn render_error_windows_truncated_sets_flag_and_keeps_metadata() {
    let mut cap = capture();
    // Large previews that cannot fit the tight budget.
    cap.error_windows = vec![
        window(CaptureStream::Stderr, 0, 10, "failed", &"A".repeat(4_000)),
        window(
            CaptureStream::Stdout,
            10,
            20,
            "panicked",
            &"B".repeat(4_000),
        ),
    ];
    // Budget large enough for the fixed skeleton but far smaller than previews.
    let receipt = render("z\n", &cap, &meta(), 1_500).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.len() <= 1_500, "rendered {} exceeds budget", r.len());
    assert!(receipt.render_error_windows_truncated, "flag must be set");
    // Metadata preserved; explicit marker + retained locator present.
    assert!(r.contains("[error windows] count=2"), "{r}");
    assert!(r.contains("rule=failed"), "window metadata must survive");
    assert!(r.contains("rule=panicked"), "window metadata must survive");
    assert!(
        r.contains("render warning"),
        "explicit truncation marker required"
    );
    assert!(
        r.contains("retained_file: /tmp/out.log"),
        "retained locator required"
    );
}

#[test]
fn small_output_still_structured_receipt() {
    // Even tiny output uses the structured receipt (capture evidence visible).
    let receipt = render("", &capture(), &meta(), BUDGET).unwrap();
    assert!(receipt.rendered.contains("[capture evidence]"));
    assert!(receipt.rendered.contains("(no output)"));
}

#[test]
fn budget_too_small_errors() {
    let err = render("x", &capture(), &meta(), 16).unwrap_err();
    match err {
        ReceiptRenderError::BudgetTooSmall { required, budget } => {
            assert_eq!(budget, 16);
            assert!(required > 16);
        }
        other => panic!("expected BudgetTooSmall, got {other:?}"),
    }
}

#[test]
fn empty_metadata_errors() {
    let mut m = meta();
    m.task_id.clear();
    m.command_hash.clear();
    m.cwd.clear();
    m.output_file.clear();
    let err = render("x", &capture(), &m, BUDGET).unwrap_err();
    assert_eq!(err, ReceiptRenderError::EmptyMetadata);
}

#[test]
fn timeout_without_exit_code_renders_killed_reason() {
    let receipt = render_receipt(
        "partial\n",
        -1,
        Some("timeout"),
        true,
        false,
        &capture(),
        &meta(),
        BUDGET,
    )
    .unwrap();
    let r = &receipt.rendered;
    assert!(r.contains("exit: killed (timeout)"), "{r}");
    assert!(r.contains("timed_out: true"), "{r}");
    assert!(r.contains("signal: timeout"), "{r}");
}

#[test]
fn non_empty_signal_rendered() {
    let receipt = render_receipt(
        "x\n",
        -1,
        Some("signal 9"),
        false,
        false,
        &capture(),
        &meta(),
        BUDGET,
    )
    .unwrap();
    let r = &receipt.rendered;
    assert!(r.contains("exit: killed (signal 9)"), "{r}");
    assert!(r.contains("signal: signal 9"), "{r}");
}

#[test]
fn output_file_missing_does_not_error() {
    // An empty output_file is still renderable (requires other metadata).
    let mut m = meta();
    m.output_file.clear();
    let receipt = render("x\n", &capture(), &m, BUDGET).expect("render ok");
    assert!(
        receipt.rendered.contains("output_file: \n") || receipt.rendered.contains("output_file:")
    );
}

#[test]
fn evidence_incomplete_outputs_locator_and_omitted_ranges() {
    let mut cap = capture();
    cap.capture_complete = false;
    cap.capture_incomplete_reason = Some(CaptureIncompleteReason::DrainTimeout);
    cap.evidence_incomplete = true;
    cap.evidence_incomplete_reasons = vec![EvidenceIncompleteReason::RetainedTruncated];
    cap.omitted_ranges = vec![CaptureRange { start: 0, end: 5 }];
    let r = render("x\n", &cap, &meta(), BUDGET).unwrap().rendered;
    assert!(r.contains("capture_complete: false"), "{r}");
    assert!(
        r.contains("capture_incomplete_reason: drain_timeout"),
        "{r}"
    );
    assert!(r.contains("evidence_incomplete: true"), "{r}");
    assert!(r.contains("retained_truncated"), "{r}");
    assert!(r.contains("omitted_ranges: [0,5)"), "{r}");
    assert!(r.contains("retained_file: /tmp/out.log"), "{r}");
}

#[test]
fn capture_hash_and_metadata_match_inputs() {
    let cap = capture();
    let m = meta();
    let receipt = render("x\n", &cap, &m, BUDGET).unwrap();
    // The struct fields are carried over verbatim (prompt/CCO share this).
    assert_eq!(receipt.capture, cap);
    assert_eq!(receipt.metadata, m);
}

// ─── R1: build_output never silently truncates/drops ───────────────────────

#[test]
fn build_output_full_output_fits_tiny_budget_is_not_rejected() {
    // R2 N1: a small, fully-fitting output must be returned verbatim even when
    // the budget is too small to also hold any omission marker.
    let output = "hi";
    let head_len = "[output]\n".len();
    let budget = head_len + output.len();
    let section = build_output(output, budget).expect("full output must fit");
    assert_eq!(
        section,
        format!("[output]\n{output}"),
        "full output must be returned verbatim"
    );
    assert!(
        !section.contains("omitted"),
        "no omission marker when nothing is omitted: {section}"
    );
}

#[test]
fn build_output_avail_below_marker_len_is_budget_too_small() {
    // Complete output does not fit and there is not even room for the
    // worst-case omission marker: must be BudgetTooSmall, never a silent slice.
    let output = "payload".repeat(64);
    let head_len = "[output]\n".len();
    let marker_len = omitted_marker(output.len()).len();
    let budget = head_len + marker_len - 1;
    match build_output(&output, budget) {
        Err(ReceiptRenderError::BudgetTooSmall {
            required,
            budget: b,
        }) => {
            assert_eq!(b, budget, "reported budget must equal input");
            assert!(
                required > budget,
                "required {required} must exceed budget {budget}"
            );
        }
        Ok(section) => panic!("expected BudgetTooSmall, got section: {section}"),
        Err(other) => panic!("expected BudgetTooSmall, got {other:?}"),
    }
}

#[test]
fn build_output_avail_at_marker_len_is_explicit_not_silent() {
    let output = "y".repeat(400);
    let head_len = "[output]\n".len();
    let marker_len = omitted_marker(output.len()).len();

    // Exactly at the marker boundary: an explicit omission marker is emitted.
    let at = build_output(&output, head_len + marker_len).expect("must render at boundary");
    assert!(at.contains("omitted"), "missing omission marker: {at}");
    assert!(
        at.len() <= head_len + marker_len,
        "section {} exceeds budget {}",
        at.len(),
        head_len + marker_len
    );
}

#[test]
fn build_output_whole_cannot_fit_is_never_silent_empty() {
    let output = "z".repeat(100_000);
    // Budget far too small for any legal output section.
    assert!(
        matches!(
            build_output(&output, 4),
            Err(ReceiptRenderError::BudgetTooSmall { .. })
        ),
        "a 4-byte budget must not silently produce a section"
    );
    // The smallest budget that fits HEAD + marker renders a marker, not empty.
    let head_len = "[output]\n".len();
    let marker_len = omitted_marker(output.len()).len();
    let section = build_output(&output, head_len + marker_len).expect("marker section");
    assert!(
        section.contains("omitted"),
        "missing omission marker: {section}"
    );
    assert!(!section.is_empty(), "section must not be empty");
}

// ─── R1: error windows at head / tail / across the split boundary ──────────

#[test]
fn error_window_at_head_is_preserved_when_output_truncated() {
    let mut cap = capture();
    cap.error_windows = vec![window(
        CaptureStream::Stderr,
        0,
        50,
        "failed",
        "HEAD WINDOW ERROR",
    )];
    let output = "h".repeat(100_000);
    let receipt = render(&output, &cap, &meta(), BUDGET).unwrap();
    let r = &receipt.rendered;
    assert!(
        r.len() <= BUDGET,
        "rendered {} exceeds budget {BUDGET}",
        r.len()
    );
    assert!(
        r.contains("rule=failed"),
        "window metadata must survive: {r}"
    );
    assert!(r.contains("range=[0,50)"), "{r}");
    assert!(
        r.contains("#0 preview: HEAD WINDOW ERROR"),
        "preview must survive: {r}"
    );
    assert!(
        !receipt.render_error_windows_truncated,
        "previews fit, so the truncated flag must stay false: {r}"
    );
    assert!(r.contains("omitted"), "ordinary output must be marked: {r}");
}

#[test]
fn error_window_at_tail_is_preserved_when_output_truncated() {
    let mut cap = capture();
    cap.error_windows = vec![window(
        CaptureStream::Stderr,
        99_000,
        99_050,
        "panicked",
        "TAIL WINDOW ERROR",
    )];
    let output = "t".repeat(100_000);
    let receipt = render(&output, &cap, &meta(), BUDGET).unwrap();
    let r = &receipt.rendered;
    assert!(
        r.len() <= BUDGET,
        "rendered {} exceeds budget {BUDGET}",
        r.len()
    );
    assert!(
        r.contains("rule=panicked"),
        "window metadata must survive: {r}"
    );
    assert!(r.contains("range=[99000,99050)"), "{r}");
    assert!(
        r.contains("#0 preview: TAIL WINDOW ERROR"),
        "preview must survive: {r}"
    );
    assert!(r.contains("omitted"), "ordinary output must be marked: {r}");
}

#[test]
fn error_window_spanning_head_tail_boundary_is_preserved() {
    let mut cap = capture();
    // Range spans the whole omitted middle (head/tail split region).
    cap.error_windows = vec![window(
        CaptureStream::Stderr,
        10,
        95_000,
        "failed",
        "SPANNING WINDOW ERROR",
    )];
    let output = "s".repeat(100_000);
    let receipt = render(&output, &cap, &meta(), BUDGET).unwrap();
    let r = &receipt.rendered;
    assert!(
        r.len() <= BUDGET,
        "rendered {} exceeds budget {BUDGET}",
        r.len()
    );
    assert!(
        r.contains("rule=failed"),
        "window metadata must survive: {r}"
    );
    assert!(
        r.contains("range=[10,95000)"),
        "cross-boundary range must survive: {r}"
    );
    assert!(
        r.contains("#0 preview: SPANNING WINDOW ERROR"),
        "preview must survive even when it spans the omitted middle: {r}"
    );
    assert!(r.contains("omitted"), "ordinary output must be marked: {r}");
}

// ─── R1: RetainedFileMissing evidence ──────────────────────────────────────

#[test]
fn retained_file_missing_is_visible_with_locator_and_incomplete_marker() {
    let mut cap = capture();
    cap.capture_complete = false;
    cap.evidence_incomplete = true;
    cap.evidence_incomplete_reasons = vec![EvidenceIncompleteReason::RetainedFileMissing];
    let r = render("x\n", &cap, &meta(), BUDGET).unwrap().rendered;
    assert!(r.contains("retained_file_missing"), "{r}");
    assert!(r.contains("evidence_incomplete: true"), "{r}");
    assert!(
        r.contains("retained_file: /tmp/out.log"),
        "retained locator required: {r}"
    );
}

// ─── R2 N3/N6: fallback stays consistent with structured windows field ─────

#[test]
fn fallback_with_error_windows_flags_and_states_omission() {
    let mut cap = capture();
    cap.error_windows = vec![window(CaptureStream::Stderr, 0, 10, "failed", "boom")];
    let err = ReceiptRenderError::EmptyMetadata;
    let (rendered, windows_truncated) =
        render_fallback("exit: 1\nbody\n", &err, &cap, &meta(), false, BUDGET);
    assert!(
        windows_truncated,
        "fallback with windows must set render_error_windows_truncated: {rendered}"
    );
    assert!(
        rendered.contains("error_windows=1"),
        "marker must state the window count: {rendered}"
    );
    assert!(
        rendered.contains("error_window_previews=omitted"),
        "marker must state previews were omitted: {rendered}"
    );
    assert!(
        rendered.len() <= BUDGET,
        "fallback {} exceeds budget {BUDGET}",
        rendered.len()
    );
}

// ─── R2 N8: non-KillReason signals are not synthetic kill reasons ──────────

#[test]
fn non_kill_reason_signal_is_not_treated_as_synthetic_kill() {
    // `SIGTERM` does not parse as a `KillReason`; the exit code must stay `-1`
    // and the raw signal string must be visible (not `killed (...)`).
    let receipt = render_receipt(
        "x\n",
        -1,
        Some("SIGTERM"),
        false,
        false,
        &capture(),
        &meta(),
        BUDGET,
    )
    .unwrap();
    let r = &receipt.rendered;
    assert!(
        r.contains("exit: -1"),
        "non-KillReason signal must keep exit: -1: {r}"
    );
    assert!(
        r.contains("signal: SIGTERM"),
        "raw signal must be visible: {r}"
    );
    assert!(
        !r.contains("killed ("),
        "must not be rendered as synthetic kill reason: {r}"
    );
}
