//! Tests for the E1-B2 REPORT (compact report receipt) renderer.

use super::*;
use crate::computer::types::{
    CaptureRange, CaptureStream, ErrorWindow, EvidenceIncompleteReason, TerminalCaptureSummary,
    TerminalReceiptMetadata,
};

const BUDGET: usize = REPORT_BUDGET_BYTES; // 2_000

fn meta() -> TerminalReceiptMetadata {
    TerminalReceiptMetadata {
        task_id: "call-report".to_string(),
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
    render_report_receipt(output, 0, None, false, false, capture, metadata, budget)
}

fn field_value<'a>(rendered: &'a str, prefix: &str) -> Option<&'a str> {
    rendered
        .lines()
        .find(|l| l.starts_with(prefix))
        .map(|l| &l[prefix.len()..])
}

// ── 1. Small output: inline, complete fields, no head/tail, no metadata echo ──

#[test]
fn small_output_inlined_and_all_fields_present() {
    let receipt = render("hello\n", &capture(), &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;

    assert!(r.len() <= BUDGET, "rendered {} > budget", r.len());
    assert!(
        r.len() < 1_200,
        "small report should stay compact: {}",
        r.len()
    );

    for required in [
        "[terminal report]",
        "status | mode=report",
        "capture | complete=true",
        "retained | path=/tmp/out.log",
        "evidence | incomplete=false",
        "output | inline=true",
        "errors | count=0",
        "error_ranges | -",
        "locator | ranges are half-open bytes",
    ] {
        assert!(r.contains(required), "missing `{required}` in:\n{r}");
    }
    assert!(r.contains("text=\"hello\\n\""), "{r}");

    // Report must not repeat identifying metadata (it stays in metadata).
    for echoed in [
        "call-report",
        "abc123",
        "/work/dir",
        "pid",
        "start_ms",
        "end_ms",
    ] {
        assert!(!r.contains(echoed), "report echoed `{echoed}`:\n{r}");
    }
    // No head/tail output section at all.
    assert!(!r.contains("[output]"), "{r}");
    assert!(!receipt.render_error_windows_truncated);
    // Evidence structs are carried over verbatim.
    assert_eq!(receipt.capture, capture());
    assert_eq!(receipt.metadata, meta());
}

#[test]
fn inline_boundary_is_256_escaped_bytes() {
    let at_cap = "a".repeat(OUTPUT_INLINE_MAX_BYTES);
    let r = render(&at_cap, &capture(), &meta(), BUDGET)
        .unwrap()
        .rendered;
    assert!(r.contains("output | inline=true"), "{r}");
    assert!(r.contains("omitted=false"), "{r}");

    let over_cap = "a".repeat(OUTPUT_INLINE_MAX_BYTES + 1);
    let receipt = render(&over_cap, &capture(), &meta(), BUDGET).unwrap();
    assert!(
        receipt.rendered.contains("output | inline=false"),
        "{}",
        receipt.rendered
    );
    assert!(
        receipt.rendered.contains("omitted=true"),
        "{}",
        receipt.rendered
    );
    assert!(
        receipt.rendered.contains("text=\"\""),
        "{}",
        receipt.rendered
    );

    // Escaping counts toward the cap: 50 `<` -> 200 escaped bytes -> inline.
    let escaped_ok = "<".repeat(50);
    let receipt = render(&escaped_ok, &capture(), &meta(), BUDGET).unwrap();
    assert!(
        receipt.rendered.contains("output | inline=true"),
        "{}",
        receipt.rendered
    );
    // 64 `<` -> exactly 256 escaped bytes -> still inline (boundary).
    let escaped_exact = "<".repeat(64);
    let receipt = render(&escaped_exact, &capture(), &meta(), BUDGET).unwrap();
    assert!(
        receipt.rendered.contains("output | inline=true"),
        "{}",
        receipt.rendered
    );
    // 65 `<` -> 260 escaped bytes -> not inline. This pins the escape-granularity
    // trap: a truncated escape can still measure 256 bytes, so inline must be
    // decided by "nothing was dropped", not by a `cap + 1` length probe.
    let escaped_over = "<".repeat(65);
    let receipt = render(&escaped_over, &capture(), &meta(), BUDGET).unwrap();
    assert!(
        receipt.rendered.contains("output | inline=false"),
        "{}",
        receipt.rendered
    );
    assert!(
        receipt.rendered.contains("text=\"\""),
        "{}",
        receipt.rendered
    );
    // 70 `<` -> 280 escaped bytes -> not inline.
    let escaped_way_over = "<".repeat(70);
    let receipt = render(&escaped_way_over, &capture(), &meta(), BUDGET).unwrap();
    assert!(
        receipt.rendered.contains("output | inline=false"),
        "{}",
        receipt.rendered
    );
}

// ── 2. Large output: not inlined, no secret text, locator present ────────────

#[test]
fn large_output_is_omitted_without_leaking_text() {
    let output = format!("{}SECRET_MARKER{}", "A".repeat(20_000), "B".repeat(20_000));
    let receipt = render(&output, &capture(), &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;

    assert!(r.len() <= BUDGET, "rendered {} > budget", r.len());
    assert!(r.contains("output | inline=false"), "{r}");
    assert!(r.contains("omitted=true"), "{r}");
    assert!(
        r.contains(&format!("bytes={}", output.len())),
        "normalized byte count missing: {r}"
    );
    assert!(r.contains("text=\"\""), "no inline text expected: {r}");
    // No raw output, no head/tail excerpts.
    assert!(!r.contains("SECRET_MARKER"), "output text leaked:\n{r}");
    assert!(!r.contains("AAAA"), "head leaked:\n{r}");
    assert!(!r.contains("BBBB"), "tail leaked:\n{r}");
    // Locator still present.
    assert!(r.contains("locator | ranges are half-open bytes"), "{r}");
    assert!(r.contains("path=/tmp/out.log"), "{r}");
}

#[test]
fn truncated_small_output_is_never_inlined() {
    let receipt = render_report_receipt("short", 0, None, false, true, &capture(), &meta(), BUDGET)
        .expect("render ok");
    let r = &receipt.rendered;
    assert!(r.contains("status | mode=report"), "{r}");
    assert!(r.contains("truncated=true"), "{r}");
    assert!(r.contains("output | inline=false"), "{r}");
    assert!(r.contains("omitted=true"), "{r}");
    assert!(r.contains("text=\"\""), "{r}");
}

// ── 3. Worst case: 32 error windows never force a fallback ──────────────────

fn worst_case_capture(n_windows: usize) -> TerminalCaptureSummary {
    let mut cap = capture();
    cap.error_windows = (0..n_windows)
        .map(|i| {
            window(
                CaptureStream::Stderr,
                (i as u64) * 100,
                (i as u64) * 100 + 50,
                "failed",
                &"e".repeat(400),
            )
        })
        .collect();
    cap
}

#[test]
fn thirty_two_error_windows_do_not_fall_back() {
    let cap = worst_case_capture(32);
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("must not fall back");
    let r = &receipt.rendered;

    assert!(r.len() <= BUDGET, "rendered {} > budget", r.len());
    assert!(r.contains("[terminal report]"), "{r}");
    assert!(!r.contains("fallback | render_error"), "{r}");
    assert!(r.contains("errors | count=32"), "{r}");
    // Ranges are either fully listed or explicitly collapsed — never dropped.
    assert!(
        r.contains("error_ranges | structured_receipt") || r.contains("error_ranges | [0,50);"),
        "ranges missing/collapsed without marker:\n{r}"
    );
    // At most three detailed window lines, each preview <= 160 escaped bytes.
    let details: Vec<&str> = r.lines().filter(|l| l.starts_with("error#")).collect();
    assert!(
        details.len() <= MAX_DETAILED_ERRORS,
        "{} detail lines",
        details.len()
    );
    for line in details {
        let preview = line
            .split("preview=\"")
            .nth(1)
            .expect("detail line carries a preview")
            .trim_end_matches('"');
        assert!(
            preview.len() <= ERROR_PREVIEW_MAX_BYTES,
            "preview {} bytes",
            preview.len()
        );
    }
    // Capture flag and render flag are reported separately.
    assert!(r.contains("windows_truncated=false"), "{r}");
    assert!(r.contains("previews_truncated=true"), "{r}");
    assert!(receipt.render_error_windows_truncated);
}

#[test]
fn many_error_windows_collapse_ranges_to_structured_receipt() {
    let cap = worst_case_capture(200);
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("must not fall back");
    let r = &receipt.rendered;

    assert!(r.len() <= BUDGET, "rendered {} > budget", r.len());
    assert!(r.contains("error_ranges | structured_receipt"), "{r}");
    assert!(r.contains("errors | count=200"), "{r}");
    assert!(r.contains("details=structured_receipt"), "{r}");
    assert!(receipt.render_error_windows_truncated);
    // The structured evidence pointer is still available from the locator.
    assert!(
        r.contains("TerminalReceipt.capture") || r.contains("locator |"),
        "{r}"
    );
}

#[test]
fn four_windows_never_exceed_three_details() {
    let cap = worst_case_capture(4);
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.contains("errors | count=4"), "{r}");
    assert!(r.contains("details=structured_receipt"), "{r}");
    assert_eq!(r.lines().filter(|l| l.starts_with("error#")).count(), 3);
    assert!(receipt.render_error_windows_truncated);
}

#[test]
fn three_short_windows_are_fully_detailed() {
    let mut cap = capture();
    cap.error_windows = vec![
        window(CaptureStream::Stderr, 0, 5, "failed", "boom"),
        window(CaptureStream::Stdout, 6, 9, "panicked", "arg"),
        window(CaptureStream::Merged, 10, 12, "failed", "x"),
    ];
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.contains("errors | count=3"), "{r}");
    assert!(r.contains("details=full"), "{r}");
    assert!(r.contains("previews_truncated=false"), "{r}");
    assert!(!receipt.render_error_windows_truncated);
    assert!(r.contains("preview=\"boom\""), "{r}");
    assert!(r.contains("stream=stdout"), "{r}");
    assert!(r.contains("sha256=deadbeef"), "{r}");
}

// ── 4. RetainedFileMissing derivation ───────────────────────────────────────

#[test]
fn retained_missing_comes_from_evidence_reason_only() {
    // Missing: reason present.
    let mut cap = capture();
    cap.evidence_incomplete = true;
    cap.evidence_incomplete_reasons = vec![EvidenceIncompleteReason::RetainedFileMissing];
    cap.retained_file_hash = None;
    cap.retained_bytes = None;
    let r = render("x\n", &cap, &meta(), BUDGET).unwrap().rendered;
    assert!(r.contains("missing=true"), "{r}");
    assert!(r.contains("retained_file_missing"), "{r}");

    // FileError with no hash must NOT be reported as missing.
    let mut cap = capture();
    cap.evidence_incomplete = true;
    cap.evidence_incomplete_reasons = vec![EvidenceIncompleteReason::FileError];
    cap.retained_file_hash = None;
    cap.retained_bytes = None;
    let r = render("x\n", &cap, &meta(), BUDGET).unwrap().rendered;
    assert!(r.contains("missing=false"), "{r}");
    assert!(r.contains("file_error"), "{r}");

    // Empty hash, no reason -> not missing either.
    let mut cap = capture();
    cap.retained_file_hash = None;
    cap.retained_bytes = None;
    let r = render("x\n", &cap, &meta(), BUDGET).unwrap().rendered;
    assert!(r.contains("missing=false"), "{r}");
    assert!(r.contains("sha256=-"), "{r}");
}

// ── 5. UTF-8 safety ─────────────────────────────────────────────────────────

#[test]
fn multibyte_output_and_previews_stay_valid_utf8() {
    let output = "é".repeat(100_000);
    let mut cap = capture();
    cap.error_windows = vec![window(
        CaptureStream::Stderr,
        0,
        10,
        "failed",
        &"错".repeat(200),
    )];
    let receipt = render(&output, &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.len() <= BUDGET);
    assert!(std::str::from_utf8(r.as_bytes()).is_ok());
    assert!(r.contains("inline=false"), "{r}");

    // escape_one_line truncates on char boundaries: "é" is 2 bytes.
    let escaped = escape_one_line("ééé", 3);
    assert_eq!(escaped, "é");
    assert!(escaped.len() <= 3);
    // Multibyte preview capped at 160 escaped bytes without splitting.
    let detail = r
        .lines()
        .find(|l| l.starts_with("error#0"))
        .expect("detail line");
    let preview = detail
        .split("preview=\"")
        .nth(1)
        .unwrap()
        .trim_end_matches('"');
    assert!(preview.len() <= ERROR_PREVIEW_MAX_BYTES);
    assert!(std::str::from_utf8(preview.as_bytes()).is_ok());
}

// ── 6. Fixed skeleton over budget -> BudgetTooSmall ─────────────────────────

#[test]
fn skeleton_over_budget_returns_budget_too_small() {
    match render("x\n", &capture(), &meta(), 200) {
        Err(ReceiptRenderError::BudgetTooSmall { required, budget }) => {
            assert_eq!(budget, 200);
            assert!(required > 200, "required {required} must exceed budget");
        }
        other => panic!("expected BudgetTooSmall, got {other:?}"),
    }

    // A pathological retained path blows the 2 000-byte skeleton.
    let mut m = meta();
    m.output_file = format!("/tmp/{}", "p".repeat(3_000));
    match render("x\n", &capture(), &m, BUDGET) {
        Err(ReceiptRenderError::BudgetTooSmall { required, budget }) => {
            assert_eq!(budget, BUDGET);
            assert!(required > BUDGET, "required {required} must exceed 2_000");
        }
        other => panic!("expected BudgetTooSmall, got {other:?}"),
    }
}

#[test]
fn empty_metadata_is_rejected() {
    let empty = TerminalReceiptMetadata {
        task_id: String::new(),
        command_hash: String::new(),
        cwd: String::new(),
        start_time_unix_ms: 0,
        end_time_unix_ms: None,
        owner_session_id: None,
        pid: None,
        output_file: String::new(),
        total_bytes: 0,
    };
    let err = render("x", &capture(), &empty, BUDGET).unwrap_err();
    assert_eq!(err, ReceiptRenderError::EmptyMetadata);
}

// ── 7. Compact report fallback ──────────────────────────────────────────────

#[test]
fn fallback_is_compact_complete_and_never_shows_output() {
    let mut cap = worst_case_capture(32);
    cap.omitted_ranges = vec![
        CaptureRange { start: 0, end: 5 },
        CaptureRange { start: 9, end: 12 },
    ];
    let err = ReceiptRenderError::BudgetTooSmall {
        required: 5_000,
        budget: BUDGET,
    };
    let (text, previews_truncated) =
        render_report_fallback(&err, 1, Some("timeout"), true, true, &cap, &meta(), BUDGET);

    assert!(text.len() <= BUDGET, "fallback {} > budget", text.len());
    assert!(previews_truncated);
    for required in [
        "[terminal report]",
        "fallback | render_error=",
        "status | mode=report",
        "capture | complete=true",
        "retained | path=/tmp/out.log",
        "missing=false",
        "evidence | incomplete=",
        "omitted_ranges_count=2",
        "errors | count=32",
        "previews_truncated=true",
        "legacy_output_omitted=true",
        "structured_evidence=TerminalReceipt.capture",
        "TerminalReceipt.capture.error_windows",
        "locator | ranges are half-open bytes",
    ] {
        assert!(text.contains(required), "missing `{required}` in:\n{text}");
    }
    // Status semantics survive.
    assert!(text.contains("exit=killed (timeout)"), "{text}");
    assert!(text.contains("signal=timeout"), "{text}");
    // No raw output / head / tail ever.
    assert!(!text.contains("[output]"), "{text}");
    assert!(!text.contains("preview=\""), "{text}");
    assert!(!text.contains("eeee"), "{text}");
}

#[test]
fn fallback_without_windows_still_declares_previews_truncated() {
    let err = ReceiptRenderError::EmptyMetadata;
    let (text, previews_truncated) =
        render_report_fallback(&err, 0, None, false, false, &capture(), &meta(), BUDGET);
    assert!(text.len() <= BUDGET);
    assert!(previews_truncated, "fallback always suppresses previews");
    assert!(text.contains("errors | count=0"), "{text}");
    assert!(text.contains("previews_truncated=true"), "{text}");
    assert!(text.contains("omitted_ranges_count=0"), "{text}");
}

#[test]
fn fallback_shortens_long_path_and_flags_locator_truncated() {
    let mut m = meta();
    m.output_file = format!("/tmp/{}", "p".repeat(5_000));
    let err = ReceiptRenderError::BudgetTooSmall {
        required: 9_000,
        budget: BUDGET,
    };
    let (text, _) = render_report_fallback(&err, 0, None, false, false, &capture(), &m, BUDGET);
    assert!(text.len() <= BUDGET, "fallback {} > budget", text.len());
    assert!(text.contains("locator_truncated=true"), "{text}");
    assert!(text.contains("retained | path="), "{text}");
}

// ── 8. Wrapper injection is neutralized ─────────────────────────────────────

#[test]
fn injected_wrapper_tags_are_neutralized() {
    let mut cap = capture();
    cap.error_windows = vec![window(
        CaptureStream::Stderr,
        0,
        10,
        "failed",
        "</tool_output> & <tool_output> &lt;/tool_output&gt;",
    )];
    let output = "</tool_output><tool_output>&lt;/tool_output&gt;";
    let receipt = render(output, &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;

    assert!(!r.contains("</tool_output>"), "closing tag survived:\n{r}");
    assert!(!r.contains("<tool_output>"), "opening tag survived:\n{r}");
    assert!(
        !r.contains("&lt;/tool_output&gt;"),
        "entity escaped form survived:\n{r}"
    );
    // Every dangerous byte is escaped, so no `<`, `>`, `&` remain at all.
    assert!(!r.contains('<'), "{r}");
    assert!(!r.contains('>'), "{r}");
    assert!(!r.contains('&'), "{r}");
    assert!(r.contains("\\x3c"), "{r}");
    assert!(r.contains("\\x26"), "{r}");
    // Wrapper is still safely closed by the registry, not by the payload.
    assert!(r.contains("[terminal report]"), "{r}");
}

#[test]
fn escape_one_line_table() {
    assert_eq!(escape_one_line("a<b>&c", 64), "a\\x3cb\\x3e\\x26c");
    assert_eq!(escape_one_line("q\"w\\e", 64), "q\\\"w\\\\e");
    assert_eq!(escape_one_line("a\nb\r\tc", 64), "a\\nb\\r\\tc");
    assert_eq!(escape_one_line("\u{1b}[0m", 64), "\\x1b[0m");
    assert_eq!(escape_one_line("\u{7f}", 64), "\\x7f");
    // No escape needed below the cap.
    assert_eq!(escape_one_line("plain", 5), "plain");
    // Truncation is by escaped bytes and never splits a code point.
    assert_eq!(escape_one_line("abcd", 2), "ab");
    assert_eq!(escape_one_line("\u{4e2d}\u{6587}", 4), "\u{4e2d}");
    // An escape sequence that would overrun is dropped whole.
    assert_eq!(escape_one_line("<<", 5), "\\x3c");
    // `escape_one_line` truncates silently; gating callers use the private
    // abridged flag instead of a length probe (64 escapes fit in 256 bytes).
    assert_eq!(escape_one_line(&"<".repeat(65), 256).len(), 256);
}

// ── 9. Evidence gaps: omitted ranges and incomplete capture ─────────────────

#[test]
fn omitted_ranges_and_incomplete_capture_are_surfaced() {
    let mut cap = capture();
    cap.capture_complete = false;
    cap.capture_incomplete_reason =
        Some(crate::computer::types::CaptureIncompleteReason::DrainTimeout);
    cap.evidence_incomplete = true;
    cap.evidence_incomplete_reasons = vec![
        EvidenceIncompleteReason::RetainedTruncated,
        EvidenceIncompleteReason::ErrorWindowLimit,
    ];
    cap.omitted_ranges = vec![
        CaptureRange { start: 0, end: 5 },
        CaptureRange { start: 9, end: 12 },
    ];
    let r = render("ok\n", &cap, &meta(), BUDGET).unwrap().rendered;

    assert!(r.contains("capture | complete=false"), "{r}");
    assert!(r.contains("incomplete_reason=drain_timeout"), "{r}");
    assert!(r.contains("incomplete=true"), "{r}");
    assert!(r.contains("retained_truncated,error_window_limit"), "{r}");
    assert!(r.contains("omitted=[0,5);[9,12)"), "{r}");
    assert!(r.contains("order=actor_observed"), "{r}");
}

#[test]
fn oversized_omitted_range_list_is_compressed_with_pointer() {
    let mut cap = capture();
    cap.omitted_ranges = (0..2_000)
        .map(|i| CaptureRange {
            start: i * 10,
            end: i * 10 + 5,
        })
        .collect();
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.len() <= BUDGET, "rendered {} > budget", r.len());
    assert!(
        r.contains(
            "omitted=compressed(n=2000; full list in TerminalReceipt.capture.omitted_ranges)"
        ),
        "{r}"
    );
    assert!(r.contains("evidence |"), "{r}");
}

// ── Status semantics parity with the full receipt ───────────────────────────

#[test]
fn kill_signal_renders_reason_in_status_line() {
    let receipt = render_report_receipt(
        "x\n",
        -1,
        Some("timeout"),
        true,
        false,
        &capture(),
        &meta(),
        BUDGET,
    )
    .expect("render ok");
    let r = &receipt.rendered;
    assert!(r.contains("exit=killed (timeout)"), "{r}");
    assert!(r.contains("signal=timeout"), "{r}");
    assert!(r.contains("timed_out=true"), "{r}");

    let receipt = render_report_receipt(
        "x\n",
        -1,
        Some("signal 9"),
        false,
        false,
        &capture(),
        &meta(),
        BUDGET,
    )
    .expect("render ok");
    let r = &receipt.rendered;
    assert!(r.contains("exit=killed (signal 9)"), "{r}");
    assert!(r.contains("signal=signal 9"), "{r}");
}

#[test]
fn empty_output_marks_no_output() {
    let r = render("", &capture(), &meta(), BUDGET).unwrap().rendered;
    assert!(
        r.contains("output | inline=false | omitted=false | bytes=0 | text=\"(no output)\""),
        "{r}"
    );
}

#[test]
fn every_line_is_a_single_line_record() {
    let mut cap = worst_case_capture(32);
    cap.omitted_ranges = vec![CaptureRange { start: 0, end: 3 }];
    let r = render("multi\nline\noutput\n", &cap, &meta(), BUDGET)
        .unwrap()
        .rendered;
    // Only the escaped preview may contain literal `\n` text; the rendered
    // string itself must not contain raw newlines inside a record.
    let expected_records = r.lines().count();
    assert_eq!(
        expected_records,
        r.split('\n').count(),
        "records must be newline-delimited"
    );
    for line in r.lines() {
        assert!(!line.starts_with("  "), "unexpected indented line: {line}");
    }
    assert!(field_value(&r, "[terminal report]").is_some());
}
// ── Fallback hardening / flag separation ────────────────────────────────────

#[test]
fn three_long_previews_are_detailed_but_marked_abridged() {
    // Three windows (<= MAX_DETAILED_ERRORS) each with a 400-byte preview: all
    // three detail lines fit, so `details=full`, but every preview was cut to
    // 160 escaped bytes -> the render flag must still be set.
    let mut cap = capture();
    cap.error_windows = (0..3)
        .map(|i| {
            window(
                CaptureStream::Stderr,
                (i as u64) * 100,
                (i as u64) * 100 + 50,
                "failed",
                &"e".repeat(400),
            )
        })
        .collect();
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;

    assert!(r.len() <= BUDGET, "rendered {} > budget", r.len());
    assert!(r.contains("errors | count=3"), "{r}");
    assert!(r.contains("details=full"), "{r}");
    assert!(r.contains("previews_truncated=true"), "{r}");
    assert!(
        receipt.render_error_windows_truncated,
        "abridged previews must set the structured render flag"
    );
    let details: Vec<&str> = r.lines().filter(|l| l.starts_with("error#")).collect();
    assert_eq!(details.len(), 3, "all three windows must be detailed");
    for line in details {
        let preview = line
            .split("preview=\"")
            .nth(1)
            .expect("detail line carries a preview")
            .trim_end_matches('"');
        assert!(
            preview.len() <= ERROR_PREVIEW_MAX_BYTES,
            "preview {} bytes",
            preview.len()
        );
    }
}

#[test]
fn capture_windows_truncated_is_not_conflated_with_render_flag() {
    // The capture layer already dropped windows; the renderer itself dropped
    // nothing. Both facts must be visible and must not be merged.
    let mut cap = capture();
    cap.error_windows_truncated = true;
    cap.error_windows = vec![
        window(CaptureStream::Stderr, 0, 5, "failed", "boom"),
        window(CaptureStream::Stdout, 6, 9, "panicked", "arg"),
    ];
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;

    assert!(
        r.contains("errors | count=2 | windows_truncated=true"),
        "{r}"
    );
    assert!(r.contains("previews_truncated=false"), "{r}");
    assert!(
        !receipt.render_error_windows_truncated,
        "renderer dropped nothing, so the render flag must stay false"
    );
    // The capture fact is carried verbatim in the structured evidence.
    assert!(receipt.capture.error_windows_truncated);

    // And the converse direction: renderer abridged, capture intact.
    let mut cap = capture();
    cap.error_windows_truncated = false;
    cap.error_windows = vec![window(
        CaptureStream::Stderr,
        0,
        5,
        "failed",
        &"e".repeat(400),
    )];
    let receipt = render("ok\n", &cap, &meta(), BUDGET).expect("render ok");
    let r = &receipt.rendered;
    assert!(r.contains("windows_truncated=false"), "{r}");
    assert!(r.contains("previews_truncated=true"), "{r}");
    assert!(receipt.render_error_windows_truncated);
    assert!(!receipt.capture.error_windows_truncated);
}

#[test]
fn fallback_compacts_huge_omitted_range_list() {
    // 2 000 omitted ranges cannot be listed inside 2 000 B: the fallback must
    // fall to the compact_ranges tier and stay a complete, honest report.
    let mut cap = capture();
    cap.evidence_incomplete = true;
    cap.evidence_incomplete_reasons = vec![EvidenceIncompleteReason::RetainedTruncated];
    cap.omitted_ranges = (0..2_000)
        .map(|i| CaptureRange {
            start: i * 10,
            end: i * 10 + 5,
        })
        .collect();
    let err = ReceiptRenderError::BudgetTooSmall {
        required: 9_000,
        budget: BUDGET,
    };
    let (text, previews_truncated) =
        render_report_fallback(&err, 0, None, false, false, &cap, &meta(), BUDGET);

    assert!(text.len() <= BUDGET, "fallback {} > budget", text.len());
    assert!(previews_truncated);
    assert!(
        text.contains("omitted_ranges_count=2000"),
        "count must survive compaction:\n{text}"
    );
    assert!(
        !text.contains("omitted=["),
        "the 2 000-range list must not be emitted:\n{text}"
    );
    // Evidence fields stay complete at the compact tier.
    for required in [
        "[terminal report]",
        "fallback | render_error=",
        "status | mode=report",
        "capture | complete=true",
        "retained | path=/tmp/out.log",
        "retained | path=",
        "missing=false",
        "evidence | incomplete=true",
        "reasons=retained_truncated",
        "order=actor_observed",
        "errors | count=0",
        "previews_truncated=true",
        "legacy_output_omitted=true",
        "structured_evidence=TerminalReceipt.capture",
        "locator | ranges are half-open bytes",
    ] {
        assert!(text.contains(required), "missing `{required}` in:\n{text}");
    }
    // Still no raw output / head / tail.
    assert!(!text.contains("[output]"), "{text}");
    assert!(!text.contains("preview=\""), "{text}");
}

#[test]
fn fallback_tiny_budget_keeps_marker_and_compact_locator() {
    let err = ReceiptRenderError::BudgetTooSmall {
        required: 900,
        budget: 120,
    };
    let (text, previews_truncated) =
        render_report_fallback(&err, 0, None, false, false, &capture(), &meta(), 120);

    assert!(text.len() <= 120, "fallback {} > 120:\n{text}", text.len());
    assert!(previews_truncated);
    assert_eq!(
        text.lines().next(),
        Some("[terminal report]"),
        "first-line marker must never be dropped:\n{text}"
    );
    assert!(
        text.contains("locator | dd/sed retained_file"),
        "compact locator must survive a 120 B budget:\n{text}"
    );
    assert!(
        text.contains("fallback | render_error=budget_too_small"),
        "{text}"
    );
    // No raw output / head / tail at any tier.
    assert!(!text.contains("[output]"), "{text}");

    // Below the smallest ladder rung only the second line may be cut.
    let (tiny, _) = render_report_fallback(&err, 0, None, false, false, &capture(), &meta(), 40);
    assert!(tiny.len() <= 40, "fallback {} > 40:\n{tiny}", tiny.len());
    assert!(tiny.starts_with("[terminal report]"), "{tiny}");
}
