use super::*;
use std::time::Duration;

/// Run `f` on a dedicated OS thread and fail the test if it does not finish
/// within `budget`.
///
/// Regression guard for the `find_source_diagnostic` non-advancing scan: a
/// line containing `:<digit>` whose prefix is not a source path (e.g. an
/// `ls -la` clock time `01:06`) used to re-enter the same index forever, so
/// `CaptureEvidence::ingest` never returned and the terminal actor wedged on
/// its first poll. An in-process infinite loop cannot be interrupted, hence
/// the watchdog thread: the test fails deterministically while the leaked
/// thread dies with the test process.
fn with_watchdog<T, F>(budget: Duration, f: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(budget) {
        Ok(v) => v,
        Err(_) => panic!(
            "line matcher did not terminate within {budget:?} — the colon-digit \
             scan no longer guarantees forward progress"
        ),
    }
}

/// `ls -la` prints clock times like `01:06`. The `:`-followed-by-digit scan
/// must not treat them as `file:line` diagnostics, and must terminate.
#[test]
fn ls_timestamp_colon_digit_terminates_and_is_not_a_source_diagnostic() {
    let line: &'static [u8] = b"-rw-r--r-- 1 ASUS 197609 155 Nov 24 01:06 Cargo.toml";
    let m = with_watchdog(Duration::from_secs(2), move || best_line_match(line));
    assert!(m.is_none(), "a clock time must not match: {m:?}");
}

/// End-to-end capture guard: ingesting real `ls -la` output must terminate and
/// keep the capture evidence (bytes + hash) intact.
#[test]
fn ingest_ls_la_timestamp_output_terminates_and_keeps_evidence() {
    let raw: &'static [u8] = b"-rw-r--r-- 1 ASUS 197609 155 Nov 24 01:06 Cargo.lock\n\
-rw-r--r-- 1 ASUS 197609  79 Nov 26 20:13 Cargo.toml\n";
    let summary = with_watchdog(Duration::from_secs(2), move || {
        let mut ev = CaptureEvidence::new();
        ev.ingest(CaptureStream::Stdout, raw);
        ev.finalize();
        ev.to_summary(None)
    });
    assert_eq!(summary.capture_bytes, raw.len() as u64);
    assert_eq!(
        summary.capture_hash.as_deref(),
        Some(cf_file_utils::sha256_hex(raw).as_str())
    );
    assert!(
        summary.error_windows.is_empty(),
        "timestamps are not errors: {:?}",
        summary.error_windows
    );
}

/// Skipping a clock time must not swallow a real diagnostic later on the line.
#[test]
fn clock_time_before_real_diagnostic_still_finds_the_diagnostic() {
    let line: &'static [u8] = b"at 01:06 src/lib.rs:3:1: error[E0308]: mismatched types";
    let m = with_watchdog(Duration::from_secs(2), move || best_line_match(line))
        .expect("the real `file:line:col` diagnostic must still match");
    assert_eq!(m.rule, "source_diagnostic");
    assert_eq!(
        m.start, 9,
        "`at 01:06 ` is 9 bytes; `src/lib.rs` starts at 9"
    );
}

fn summary_of(ev: &CaptureEvidence) -> TerminalCaptureSummary {
    ev.to_summary(None)
}

fn ingest_lines(ev: &mut CaptureEvidence, stream: CaptureStream, text: &str) {
    ev.ingest(stream, text.as_bytes());
}

#[test]
fn high_priority_rules_detected() {
    let mut ev = CaptureEvidence::new();
    ingest_lines(
        &mut ev,
        CaptureStream::Stdout,
        "thread 'main' panicked at src/x.rs:1\n",
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), 1);
    assert_eq!(s.error_windows[0].rule, "panicked");
    // "thread 'main' " is 14 bytes; "panicked at" starts there.
    assert_eq!(s.error_windows[0].start, 14);
}

#[test]
fn rust_test_header_and_test_result_detected() {
    let mut ev = CaptureEvidence::new();
    ingest_lines(
        &mut ev,
        CaptureStream::Stdout,
        "---- foo stdout ----\nassert failed\ntest result: FAILED. 1 passed; 1 failed\n",
    );
    ev.finalize();
    let s = summary_of(&ev);
    let rules: Vec<&str> = s.error_windows.iter().map(|w| w.rule.as_str()).collect();
    assert!(rules.contains(&"rust_test_stdout_header"));
    assert!(rules.contains(&"test_result_failed"));
}

#[test]
fn pytest_failed_line_detected_once() {
    let mut ev = CaptureEvidence::new();
    ingest_lines(
        &mut ev,
        CaptureStream::Stdout,
        "FAILED tests/test_a.py::test_x - AssertionError\n",
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), 1, "one window per line");
    assert_eq!(s.error_windows[0].rule, "pytest_failed");
}

#[test]
fn failures_colon_cross_chunk() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"error: something\nfailur");
    assert!(
        !summary_of(&ev)
            .error_windows
            .iter()
            .any(|w| w.rule == "failures"),
        "the cross-chunk fixture must not match before its second half arrives"
    );
    ev.ingest(CaptureStream::Stdout, b"es:\n  - test_a\n");
    ev.finalize();
    let s = summary_of(&ev);
    assert!(
        s.error_windows.iter().any(|w| w.rule == "failures"),
        "cross-chunk match must be found: {:?}",
        s.error_windows
    );
}

#[test]
fn window_offsets_are_merged_absolute() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"0123456789");
    ev.ingest(CaptureStream::Stderr, b"\n");
    ev.ingest(CaptureStream::Stderr, b"boom error now\n");
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.capture_bytes, 26);
    let w = s
        .error_windows
        .iter()
        .find(|w| w.rule == "error_token")
        .expect("error token window");
    assert_eq!(w.stream, CaptureStream::Stderr);
    // "boom error now\n" starts at merged offset 11; "error" at +5.
    assert_eq!(w.start, 16);
    assert_eq!(w.end, 26);
}

#[test]
fn interleaved_stream_segments_keep_merged_offsets() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"FAILED ");
    ev.ingest(CaptureStream::Stderr, b"\n");
    ev.ingest(CaptureStream::Stdout, b"y\n");
    ev.finalize();

    let s = summary_of(&ev);
    assert_eq!(s.capture_bytes, 10);
    assert_eq!(s.error_windows.len(), 1);
    let w = &s.error_windows[0];
    assert_eq!(w.rule, "failed");
    assert_eq!(w.start, 0, "match begins in the first stdout segment");
    assert_eq!(
        w.end, 10,
        "line end must include the interleaved stderr byte in merged offsets"
    );
}

#[test]
fn interleaved_stream_match_in_later_segment_uses_merged_start() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"lead ");
    ev.ingest(CaptureStream::Stderr, b"\n");
    ev.ingest(CaptureStream::Stdout, b"FAILED x\n");
    ev.finalize();

    let s = summary_of(&ev);
    assert_eq!(s.capture_bytes, 15);
    assert_eq!(s.error_windows.len(), 1);
    let w = &s.error_windows[0];
    assert_eq!(w.rule, "failed");
    assert_eq!(
        w.start, 6,
        "match in the second stdout segment must skip the interleaved stderr byte"
    );
    assert_eq!(w.end, 15);
}

#[test]
fn read_error_overrides_lifecycle_markers_and_is_sticky() {
    for reason in [
        CaptureIncompleteReason::CancelledBeforeDrain,
        CaptureIncompleteReason::TimeoutBeforeDrain,
        CaptureIncompleteReason::BackgroundedBeforeDrain,
        CaptureIncompleteReason::Unknown,
    ] {
        let mut ev = CaptureEvidence::new();
        ev.set_status(CaptureStatus::Incomplete { reason });
        ev.mark_read_error();
        assert_eq!(
            ev.status(),
            CaptureStatus::Incomplete {
                reason: CaptureIncompleteReason::ReadError
            },
            "read error must replace lifecycle marker {reason:?}"
        );
        ev.set_status(CaptureStatus::Complete);
        assert_eq!(
            ev.status(),
            CaptureStatus::Incomplete {
                reason: CaptureIncompleteReason::ReadError
            },
            "read error must remain sticky"
        );
    }
}

#[test]
fn drain_timeout_is_sticky_against_later_read_error_and_complete() {
    let mut ev = CaptureEvidence::new();
    ev.set_status(CaptureStatus::Incomplete {
        reason: CaptureIncompleteReason::DrainTimeout,
    });
    ev.mark_read_error();
    assert_eq!(
        ev.status(),
        CaptureStatus::Incomplete {
            reason: CaptureIncompleteReason::DrainTimeout
        }
    );
    ev.set_status(CaptureStatus::Complete);
    assert_eq!(
        ev.status(),
        CaptureStatus::Incomplete {
            reason: CaptureIncompleteReason::DrainTimeout
        }
    );
}

#[test]
fn negation_excluded() {
    let mut ev = CaptureEvidence::new();
    ingest_lines(
        &mut ev,
        CaptureStream::Stdout,
        "no error here\n0 errors\nwithout error\nan error occurred\n",
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(
        s.error_windows.len(),
        1,
        "only the non-negated line: {:?}",
        s.error_windows
    );
    // The window starts at the match, not the line start.
    assert!(s.error_windows[0].preview.contains("error occurred"));
}

#[test]
fn error_token_case_insensitive() {
    let mut ev = CaptureEvidence::new();
    ingest_lines(&mut ev, CaptureStream::Stderr, "ERROR: bad\n");
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), 1);
    assert_eq!(s.error_windows[0].rule, "error_token");
}

#[test]
fn medium_source_diagnostic() {
    let mut ev = CaptureEvidence::new();
    ingest_lines(
        &mut ev,
        CaptureStream::Stderr,
        "error: expected value at src/main.rs:12:5\n",
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), 1, "one window per line");
    // Medium priority source diagnostic outranks the low error token on
    // the same line (one window per line, highest rule wins).
    assert_eq!(s.error_windows[0].rule, "source_diagnostic");

    let mut ev2 = CaptureEvidence::new();
    ingest_lines(
        &mut ev2,
        CaptureStream::Stderr,
        "found problem at src/main.rs:12:5\n",
    );
    ev2.finalize();
    let s2 = summary_of(&ev2);
    assert_eq!(s2.error_windows.len(), 1);
    assert_eq!(s2.error_windows[0].rule, "source_diagnostic");
    assert_eq!(s2.error_windows[0].start, 17);
}

#[test]
fn non_utf8_bytes_not_lossy_whole_buffer() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(
        CaptureStream::Stderr,
        b"\xff\xfe\x00 held raw: error \xff\xfe\n",
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), 1);
    let w = &s.error_windows[0];
    assert_eq!(w.rule, "error_token");
    // Hash covers raw bytes; preview is a bounded lossy rendering.
    assert!(!w.window_sha256.is_empty());
    assert!(w.preview.contains("error"));
}

#[test]
fn overlong_unterminated_line_bounded() {
    let mut ev = CaptureEvidence::new();
    let mut chunk = vec![b'x'; 8192];
    chunk[0] = b'F'; // start marker that will not be matched
    for _ in 0..10 {
        // 80 KiB total, no newline, contains "FAILED" at the start only.
        let mut c = chunk.clone();
        c.extend_from_slice(b"FAILED payload ");
        ev.ingest(CaptureStream::Stdout, &c);
    }
    ev.finalize();
    let s = summary_of(&ev);
    // Bounded pending: at least one window emitted from the capped line;
    // end offsets are bounded near the cap, not the whole 800 KiB stream.
    assert!(!s.error_windows.is_empty());
    let w = &s.error_windows[0];
    assert!(
        w.end - w.start <= MAX_PENDING_LINE_BYTES as u64 + 16,
        "window bounded by pending cap, got {}",
        w.end - w.start
    );
    assert_eq!(
        s.capture_bytes,
        10 * (8192 + b"FAILED payload ".len()) as u64
    );
}

#[test]
fn eof_flush_of_unterminated_line() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"panicked at end-of-stream");
    assert!(
        summary_of(&ev).error_windows.is_empty(),
        "no window before finalize"
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), 1);
    assert_eq!(s.error_windows[0].rule, "panicked");
    assert_eq!(s.error_windows[0].end, 25);
}

#[test]
fn error_window_cap_keeps_high_priority() {
    let mut ev = CaptureEvidence::new();
    // 40 low-priority error lines, then 2 high-priority failures.
    let mut low = String::new();
    for i in 0..40 {
        low.push_str(&format!("an error happened {i}\n"));
    }
    ingest_lines(&mut ev, CaptureStream::Stdout, &low);
    ingest_lines(
        &mut ev,
        CaptureStream::Stdout,
        "FAILED alpha\nFAILED beta\n",
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), MAX_ERROR_WINDOWS);
    assert!(s.error_windows_truncated);
    assert!(s.evidence_incomplete);
    assert!(
        s.evidence_incomplete_reasons
            .contains(&EvidenceIncompleteReason::ErrorWindowLimit)
    );
    let failed_count = s
        .error_windows
        .iter()
        .filter(|w| w.rule == "failed")
        .count();
    assert_eq!(
        failed_count, 2,
        "high-priority windows retained: {:?}",
        s.error_windows
    );
}

#[test]
fn emission_key_dedupes_same_window() {
    let mut ev = CaptureEvidence::new();
    ev.emit_window(
        CaptureStream::Stdout,
        "failed",
        PRIO_HIGH,
        0,
        10,
        b"FAILED x\n",
    );
    ev.emit_window(
        CaptureStream::Stdout,
        "failed",
        PRIO_HIGH,
        0,
        10,
        b"FAILED x\n",
    );
    assert_eq!(ev.windows.len(), 1);
}

#[test]
fn preview_bounded_to_512() {
    let mut ev = CaptureEvidence::new();
    let mut line = b"FAILED ".to_vec();
    line.extend(std::iter::repeat(b'y').take(4096));
    line.push(b'\n');
    ev.ingest(CaptureStream::Stdout, &line);
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.error_windows.len(), 1);
    assert_eq!(s.error_windows[0].preview.len(), MAX_ERROR_PREVIEW_BYTES);
}

#[test]
fn omitted_ranges_merge_and_evidence_reasons() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"hello\n");
    ev.finalize();
    ev.set_retained_bytes(Some(6));
    ev.set_retained_hash(Some("deadbeef".to_string()));
    ev.note_omitted(64, 100);
    ev.note_omitted(64, 120); // later flush with a bigger end — merged
    ev.note_omitted(64, 90); // smaller end — no change
    ev.set_status(CaptureStatus::Complete);
    let s = ev.to_summary(None);
    assert_eq!(s.omitted_ranges.len(), 1);
    assert_eq!(
        s.omitted_ranges[0],
        CaptureRange {
            start: 64,
            end: 120
        }
    );
    assert!(s.evidence_incomplete);
    assert!(
        s.evidence_incomplete_reasons
            .contains(&EvidenceIncompleteReason::RetainedTruncated)
    );

    let s_err = ev.to_summary(Some("flush failed"));
    assert!(
        s_err
            .evidence_incomplete_reasons
            .contains(&EvidenceIncompleteReason::FileError)
    );
}

#[test]
fn missing_retained_marks_evidence_incomplete_only() {
    let mut ev = CaptureEvidence::new();
    ev.set_status(CaptureStatus::Complete);
    let s = ev.to_summary(None);
    assert!(s.capture_complete);
    assert_eq!(s.capture_incomplete_reason, None);
    assert!(s.evidence_incomplete);
    assert_eq!(
        s.evidence_incomplete_reasons,
        vec![EvidenceIncompleteReason::RetainedFileMissing]
    );
}

#[test]
fn capture_hash_available_before_and_after_finalize() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"hello ");
    ev.ingest(CaptureStream::Stderr, b"world\n");
    let expected = cf_file_utils::sha256_hex(b"hello world\n");
    // Unfinalized receipts still carry a valid "captured so far" snapshot.
    assert_eq!(
        summary_of(&ev).capture_hash.as_deref(),
        Some(expected.as_str()),
        "unfinalized receipt must still snapshot the hasher"
    );
    ev.finalize();
    let s = summary_of(&ev);
    assert_eq!(s.capture_hash.as_deref(), Some(expected.as_str()));
    assert_eq!(s.capture_bytes, 12);
    assert_eq!(s.stream_order, "actor_observed");
}

#[test]
fn capture_hash_tracks_live_ingest_without_finalize() {
    let mut ev = CaptureEvidence::new();
    ev.ingest(CaptureStream::Stdout, b"one");
    assert_eq!(
        summary_of(&ev).capture_hash.as_deref(),
        Some(cf_file_utils::sha256_hex(b"one").as_str())
    );
    // More bytes arrive without any finalize: the snapshot must move.
    ev.ingest(CaptureStream::Stdout, b" two");
    assert_eq!(
        summary_of(&ev).capture_hash.as_deref(),
        Some(cf_file_utils::sha256_hex(b"one two").as_str())
    );
}
