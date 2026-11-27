//! Compact "agent report" receipt renderer (E1-B2 REPORT experiment variant).
//!
//! The full receipt ([`super::render_receipt`]) prints raw output head/tail,
//! which dominated the measured receipt size (median 2 604 B, max 32 104 B).
//! This variant instead renders an agent-style fact table inside a hard
//! `rendered` budget of [`REPORT_BUDGET_BYTES`] (2 000 B; the registry
//! `<tool_output>` wrapper is *not* counted):
//!
//! - status (exit / signal / timeout / truncation),
//! - capture evidence (completeness, bytes, SHA-256, incomplete reason),
//! - retained-file evidence (path, bytes, SHA-256, missing flag),
//! - evidence gaps (reasons, omitted byte ranges, stream order),
//! - the output **only** when the whole, untruncated output fits in one escaped
//!   line of at most 256 B (no head/tail excerpts, ever),
//! - compact error-window ranges (all of them when they fit) and at most three
//!   bounded previews,
//! - a locator line that tells the model how to read `retained_file`.
//!
//! Design rules (see the `B2-REPORT` spec):
//! - The **number of error windows never forces the fallback.** Ranges may be
//!   collapsed to the `structured_receipt` marker and previews may be dropped,
//!   but the report always renders.
//! - Only an oversized *fixed skeleton* (status + capture + retained + evidence
//!   + errors header + locator) yields
//!   [`super::ReceiptRenderError::BudgetTooSmall`], which routes the caller to
//!   [`render_report_fallback`] — the compact fallback that also never shows
//!   raw output.
//! - Every model-visible fragment passes through [`escape_one_line`], so an
//!   injected `</tool_output>` can never close the registry wrapper.
//! - Nothing in this module changes the full renderer's behaviour; it is a
//!   separate entry point reached only through
//!   `bash::apply_receipt_tracks` (→ `render_for_mode`) under the explicit
//!   `QIDI_TERMINAL_RECEIPT_MODE=report` opt-in (the default is `off`).
//!
//! Report line grammar (one line per record, `|`-separated fields):
//!
//! ```text
//! [terminal report]
//! status | mode=report | exit=.. | signal=.. | timed_out=.. | truncated=..
//! capture | complete=.. | bytes=.. | sha256=.. | incomplete_reason=..
//! retained | path=.. | bytes=.. | sha256=.. | missing=..
//! evidence | incomplete=.. | reasons=.. | omitted=.. | order=..
//! output | inline=.. | omitted=.. | bytes=.. | text=".."
//! errors | count=.. | windows_truncated=.. | previews_truncated=.. | details=..
//! error_ranges | <[start,end);...|structured_receipt|->
//! error#<i> | rule=.. | stream=.. | range=[start,end) | sha256=.. | preview=".."
//! locator | ranges are half-open bytes in the merged captured stream; ...
//! ```
//!
//! `text=""` accompanies `inline=false, omitted=true`: the output exists but is
//! deliberately not inlined (its bytes remain in `retained_file` and its size is
//! in `bytes=`). Task id, command hash, cwd, pid, owner and timestamps are
//! intentionally **not** repeated — they stay in `TerminalReceipt.metadata`.

use crate::computer::types::{
    CaptureRange, ErrorWindow, TerminalCaptureSummary, TerminalReceipt, TerminalReceiptMetadata,
};

use super::super::KillReason;
use super::{
    ReceiptRenderError, capture_reason_str, evidence_reason_str, metadata_is_empty, stream_str,
    truncate_prefix, truncate_suffix,
};

/// Hard `rendered` budget for the report variant (registry wrapper excluded).
pub(crate) const REPORT_BUDGET_BYTES: usize = 2_000;

/// Maximum bytes of the single-line output preview, measured **after**
/// escaping.
const OUTPUT_INLINE_MAX_BYTES: usize = 256;

/// Maximum bytes of one error-window preview, measured **after** escaping.
const ERROR_PREVIEW_MAX_BYTES: usize = 160;

/// Detailed `error#<i>` lines are capped at this count.
const MAX_DETAILED_ERRORS: usize = 3;

/// Maximum bytes of the escaped render-error text inside a fallback report.
const FALLBACK_ERROR_MAX_BYTES: usize = 400;

const REPORT_HEADER: &str = "[terminal report]";
const ERROR_RANGES_STRUCTURED: &str = "error_ranges | structured_receipt";
const REPORT_LOCATOR: &str = "locator | ranges are half-open bytes in the merged captured stream; \
use dd/sed on retained_file, read_file only as full-file fallback; \
structured detail: TerminalReceipt.capture (error_windows, omitted_ranges)";

/// Compact locator used by [`minimal_report_fallback`] when the full locator
/// prose is unaffordable. Still names both retrieval entry points.
const REPORT_LOCATOR_COMPACT: &str = "locator | dd/sed retained_file; see TerminalReceipt.capture";

/// Path tail kept by the minimal fallback (a whole long path cannot fit a
/// three-digit budget).
const MINIMAL_PATH_MAX_BYTES: usize = 64;

/// Escape `s` into a single line of at most `max_bytes` bytes.
///
/// This is the **only** escaper used by the report renderer (spec: unique
/// `escape_one_line`). Rules:
///
/// - `\` → `\\`, `"` → `\"`, `\n` → `\n`, `\r` → `\r`, `\t` → `\t`
/// - `&` → `\x26`, `<` → `\x3c`, `>` → `\x3e` (neutralizes `<tool_output>`,
///   `</tool_output>`, `&lt;/tool_output&gt;` for the registry wrapper)
/// - any other ASCII control character → `\xNN` (lowercase hex)
/// - everything else is copied verbatim
///
/// Truncation happens on **escaped** bytes and is UTF-8 safe: whole code points
/// (or whole escape sequences) are emitted until the next one would exceed
/// `max_bytes`, then escaping stops.
///
/// Returns only the escaped text; use [`escape_one_line_upto`] when the caller
/// must know whether anything was dropped.
pub(crate) fn escape_one_line(s: &str, max_bytes: usize) -> String {
    escape_one_line_upto(s, max_bytes).0
}

/// Escaping core: `(escaped, abridged)`.
///
/// `abridged` is `true` iff at least one character was dropped to honour
/// `max_bytes`. Callers that gate on "the whole value fits" **must** use this
/// flag rather than comparing lengths: inlining an escape produced by an
/// over-large cap can measure exactly `max_bytes` while still having dropped
/// input (escape sequences are up to 4 bytes wide, so the probe
/// `escape_one_line(s, cap + 1).len() <= cap` is unsound).
fn escape_one_line_upto(s: &str, max_bytes: usize) -> (String, bool) {
    use std::borrow::Cow;

    let mut out = String::with_capacity(s.len().min(max_bytes) + 8);
    for ch in s.chars() {
        let mut buf = [0u8; 4];
        let piece: Cow<'_, str> = match ch {
            '\\' => Cow::Borrowed("\\\\"),
            '"' => Cow::Borrowed("\\\""),
            '\n' => Cow::Borrowed("\\n"),
            '\r' => Cow::Borrowed("\\r"),
            '\t' => Cow::Borrowed("\\t"),
            '&' => Cow::Borrowed("\\x26"),
            '<' => Cow::Borrowed("\\x3c"),
            '>' => Cow::Borrowed("\\x3e"),
            c if c.is_ascii_control() => Cow::Owned(format!("\\x{:02x}", c as u32)),
            c => Cow::Borrowed(c.encode_utf8(&mut buf) as &str),
        };
        // Never exceed the cap: the remaining tail is dropped, not split.
        if out.len() + piece.len() > max_bytes {
            return (out, true);
        }
        out.push_str(piece.as_ref());
    }
    (out, false)
}

/// Render a compact report receipt.
///
/// Same inputs as [`super::render_receipt`]; `budget` is normally
/// [`REPORT_BUDGET_BYTES`]. Returns a [`TerminalReceipt`] whose `rendered` is
/// `<= budget` and whose `render_error_windows_truncated` mirrors the
/// `previews_truncated=` field of the `errors` line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_report_receipt(
    normalized_output: &str,
    exit_code: i32,
    signal: Option<&str>,
    timed_out: bool,
    truncated: bool,
    capture: &TerminalCaptureSummary,
    metadata: &TerminalReceiptMetadata,
    budget: usize,
) -> Result<TerminalReceipt, ReceiptRenderError> {
    if metadata_is_empty(metadata) {
        return Err(ReceiptRenderError::EmptyMetadata);
    }

    // ── Fixed pieces (built once) ───────────────────────────────────────────
    let status = status_line(exit_code, signal, timed_out, truncated);
    let capture_line = capture_line(capture);
    let retained = retained_line(capture, &escape_one_line(&metadata.output_file, usize::MAX));
    let output = output_line(normalized_output, truncated);

    let windows = &capture.error_windows;
    let n = windows.len();
    let detailed_max = n.min(MAX_DETAILED_ERRORS);

    // Detail lines are budget-independent apart from their own 160-byte cap.
    let detail_lines: Vec<(String, bool)> = windows
        .iter()
        .take(detailed_max)
        .enumerate()
        .map(|(i, w)| error_detail_line(i, w))
        .collect();
    let any_preview_abridged = detail_lines.iter().any(|(_, abridged)| *abridged);

    let omitted_full = omitted_field(&capture.omitted_ranges, true);
    let omitted_compact = omitted_field(&capture.omitted_ranges, false);
    let evidence_full = evidence_line(capture, &omitted_full);
    let evidence_compact = evidence_line(capture, &omitted_compact);

    let ranges_list = error_ranges_list(windows);
    let ranges_full_line = format!("error_ranges | {ranges_list}");

    let assemble = |evidence: &str,
                    ranges_line: &str,
                    detailed: usize,
                    detail_full: bool,
                    previews_truncated: bool| {
        let errors_line = format!(
            "errors | count={n} | windows_truncated={} | previews_truncated={previews_truncated} | details={}",
            capture.error_windows_truncated,
            if detail_full {
                "full"
            } else {
                "structured_receipt"
            }
        );
        let mut text = String::with_capacity(1_024);
        text.push_str(REPORT_HEADER);
        text.push('\n');
        text.push_str(&status);
        text.push('\n');
        text.push_str(&capture_line);
        text.push('\n');
        text.push_str(&retained);
        text.push('\n');
        text.push_str(evidence);
        text.push('\n');
        text.push_str(&output);
        text.push('\n');
        text.push_str(&errors_line);
        text.push('\n');
        text.push_str(ranges_line);
        for (line, _) in detail_lines.iter().take(detailed) {
            text.push('\n');
            text.push_str(line);
        }
        text.push('\n');
        text.push_str(REPORT_LOCATOR);
        text
    };

    // ── Compression ladder (never triggered by window *count*) ──────────────
    // Preference order: full omitted ranges → compact ranges; full error ranges
    // → `structured_receipt`; detailed lines max → 0. The last candidate is the
    // fixed skeleton, so `required` on failure is the skeleton length.
    let mut last_len = 0usize;
    for (index, evidence) in [&evidence_full, &evidence_compact].into_iter().enumerate() {
        // Skip the full omitted-range candidate when it alone cannot fit.
        if index == 0 && omitted_full.len() > budget {
            continue;
        }
        for ranges_full in [true, false] {
            // With no windows there is nothing to compress.
            let ranges_full = ranges_full || n == 0;
            if ranges_full && ranges_list.len() > budget {
                continue;
            }
            for detailed in (0..=detailed_max).rev() {
                let detail_full = detailed == n;
                let previews_truncated = !detail_full || !ranges_full || any_preview_abridged;
                let ranges_line = if ranges_full {
                    &ranges_full_line
                } else {
                    ERROR_RANGES_STRUCTURED
                };
                let text = assemble(
                    evidence,
                    ranges_line,
                    detailed,
                    detail_full,
                    previews_truncated,
                );
                last_len = text.len();
                if text.len() <= budget {
                    return Ok(TerminalReceipt {
                        capture: capture.clone(),
                        metadata: metadata.clone(),
                        rendered: text,
                        render_error_windows_truncated: previews_truncated,
                    });
                }
            }
        }
    }

    Err(ReceiptRenderError::BudgetTooSmall {
        required: last_len,
        budget,
    })
}

/// Compact fallback used when [`render_report_receipt`] fails.
///
/// The fallback never carries raw output/head/tail. Fields survive in priority
/// order: header + `fallback | render_error=` + status, capture evidence,
/// retained evidence, evidence gaps, error counts, then the closing
/// `fallback_detail` / `locator` lines. When the retained path is too long it is
/// shortened (tail kept, so the file name survives) and the locator gets
/// `locator_truncated=true`; the untouched path stays in
/// `TerminalReceipt.metadata.output_file`.
///
/// Returns `(rendered, render_error_windows_truncated)`. The flag is always
/// `true`: the fallback never renders window previews (spec B2-REPORT, fallback
/// field 5), and the text says so via `previews_truncated=true`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_report_fallback(
    err: &ReceiptRenderError,
    exit_code: i32,
    signal: Option<&str>,
    timed_out: bool,
    truncated: bool,
    capture: &TerminalCaptureSummary,
    metadata: &TerminalReceiptMetadata,
    budget: usize,
) -> (String, bool) {
    let status = status_line(exit_code, signal, timed_out, truncated);
    let capture_line = capture_line(capture);
    let path = escape_one_line(&metadata.output_file, usize::MAX);
    let render_error = escape_one_line(&err.to_string(), FALLBACK_ERROR_MAX_BYTES);
    let n = capture.error_windows.len();

    let build = |path: &str, locator_truncated: bool, list_ranges: bool| -> String {
        let mut text = String::with_capacity(1_024);
        text.push_str(REPORT_HEADER);
        text.push('\n');
        text.push_str("fallback | render_error=");
        text.push_str(&render_error);
        text.push('\n');
        text.push_str(&status);
        text.push('\n');
        text.push_str(&capture_line);
        text.push('\n');
        text.push_str(&retained_line(capture, path));
        text.push('\n');
        text.push_str(&evidence_fallback_line(capture, list_ranges));
        text.push('\n');
        text.push_str(&format!(
            "errors | count={n} | windows_truncated={} | previews_truncated=true",
            capture.error_windows_truncated
        ));
        text.push('\n');
        text.push_str(
            "fallback_detail | legacy_output_omitted=true | \
structured_evidence=TerminalReceipt.capture | \
error_windows_detail=TerminalReceipt.capture.error_windows",
        );
        text.push('\n');
        text.push_str(REPORT_LOCATOR);
        if locator_truncated {
            text.push_str("; locator_truncated=true");
        }
        text
    };

    let full = build(&path, false, true);
    if full.len() <= budget {
        return (full, true);
    }
    let compact_ranges = build(&path, false, false);
    if compact_ranges.len() <= budget {
        return (compact_ranges, true);
    }

    // The path itself is what overflows: keep the tail (file name) and flag it.
    let without_path = build("", true, false);
    if without_path.len() >= budget {
        // Even the empty-path body is over budget: fall through to the minimal
        // ladder instead of blind-truncating (which could cut the locator).
        return minimal_report_fallback(err, &path, budget);
    }
    let path_budget = budget - without_path.len();
    let short_path = truncate_suffix(&path, path_budget);
    let shortened = build(short_path, true, false);
    if shortened.len() <= budget {
        return (shortened, true);
    }
    minimal_report_fallback(err, &path, budget)
}

/// Last-resort fallback for budgets too small to hold the full field set.
///
/// Priority (spec B2-REPORT, "Report fallback"):
/// `[terminal report]` (never dropped) > `fallback | render_error=` >
/// compact `locator` naming `retained_file` + `TerminalReceipt.capture` >
/// `retained_file=<short path>` > `legacy_output_omitted=true |
/// structured_evidence=TerminalReceipt.capture`.
///
/// Lines are dropped from the tail of that order until one candidate fits, so
/// the locator survives much further down than a blind prefix truncation would
/// allow. Only when even `[terminal report]` + the fallback line exceed the
/// budget is text truncated — and then only the second line, so the report
/// marker always stays intact.
fn minimal_report_fallback(
    err: &ReceiptRenderError,
    escaped_path: &str,
    budget: usize,
) -> (String, bool) {
    let header = REPORT_HEADER;
    let fallback_line = format!("fallback | render_error={}", error_code(err));
    let locator = REPORT_LOCATOR_COMPACT;
    let closing = "legacy_output_omitted=true | structured_evidence=TerminalReceipt.capture";

    // A shortened path is flagged, exactly like the longer tiers do.
    let short = truncate_suffix(escaped_path, MINIMAL_PATH_MAX_BYTES);
    let retained_file = if short.is_empty() {
        "retained_file=-".to_string()
    } else if short.len() < escaped_path.len() {
        format!("retained_file={short} | locator_truncated=true")
    } else {
        format!("retained_file={short}")
    };

    let candidates: [&[&str]; 4] = [
        &[header, &fallback_line, &retained_file, locator, closing],
        &[header, &fallback_line, &retained_file, locator],
        &[header, &fallback_line, locator],
        &[header, &fallback_line],
    ];
    for candidate in candidates {
        let text = candidate.join("\n");
        if text.len() <= budget {
            return (text, true);
        }
    }

    // Nothing above fits: keep the marker line and truncate only the fallback
    // line so the `[terminal report]` header is never lost.
    let head = format!("{header}\n");
    if head.len() >= budget {
        return (truncate_prefix(&head, budget).to_string(), true);
    }
    let body = truncate_prefix(&fallback_line, budget - head.len()).to_string();
    (format!("{head}{body}"), true)
}

/// Compact `render_error` code for the minimal fallback (the full `Display`
/// text does not fit a three-digit byte budget).
fn error_code(err: &ReceiptRenderError) -> &'static str {
    match err {
        ReceiptRenderError::BudgetTooSmall { .. } => "budget_too_small",
        ReceiptRenderError::EmptyMetadata => "empty_metadata",
    }
}

fn status_line(exit_code: i32, signal: Option<&str>, timed_out: bool, truncated: bool) -> String {
    // Same synthetic-kill semantics as the full receipt: a kill reason renders
    // as `killed (reason)` rather than the misleading `-1` sentinel.
    let exit_repr = match signal.and_then(|s| s.parse::<KillReason>().ok()) {
        Some(reason) => format!("killed ({reason})"),
        None => exit_code.to_string(),
    };
    format!(
        "status | mode=report | exit={exit_repr} | signal={} | timed_out={timed_out} | truncated={truncated}",
        signal.unwrap_or("-")
    )
}

fn capture_line(c: &TerminalCaptureSummary) -> String {
    format!(
        "capture | complete={} | bytes={} | sha256={} | incomplete_reason={}",
        c.capture_complete,
        c.capture_bytes,
        c.capture_hash.as_deref().unwrap_or("-"),
        c.capture_incomplete_reason
            .map(capture_reason_str)
            .unwrap_or("-"),
    )
}

/// `missing` is derived from the evidence reason, never from an empty hash:
/// `retained_file_hash == None` alone means "not flushed yet", not "missing".
fn retained_missing(c: &TerminalCaptureSummary) -> bool {
    use crate::computer::types::EvidenceIncompleteReason;
    c.evidence_incomplete_reasons
        .contains(&EvidenceIncompleteReason::RetainedFileMissing)
}

fn retained_line(c: &TerminalCaptureSummary, escaped_path: &str) -> String {
    let path = if escaped_path.is_empty() {
        "-"
    } else {
        escaped_path
    };
    let bytes = c
        .retained_bytes
        .map(|b| b.to_string())
        .unwrap_or_else(|| "-".to_string());
    format!(
        "retained | path={path} | bytes={bytes} | sha256={} | missing={}",
        c.retained_file_hash.as_deref().unwrap_or("-"),
        retained_missing(c),
    )
}

fn reasons_csv(c: &TerminalCaptureSummary) -> String {
    if c.evidence_incomplete_reasons.is_empty() {
        "-".to_string()
    } else {
        c.evidence_incomplete_reasons
            .iter()
            .map(|r| evidence_reason_str(*r))
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn evidence_line(c: &TerminalCaptureSummary, omitted: &str) -> String {
    format!(
        "evidence | incomplete={} | reasons={} | omitted={omitted} | order={}",
        c.evidence_incomplete,
        reasons_csv(c),
        c.stream_order,
    )
}

fn evidence_fallback_line(c: &TerminalCaptureSummary, list_ranges: bool) -> String {
    let base = format!(
        "evidence | incomplete={} | reasons={} | omitted_ranges_count={} | order={}",
        c.evidence_incomplete,
        reasons_csv(c),
        c.omitted_ranges.len(),
        c.stream_order,
    );
    if list_ranges && !c.omitted_ranges.is_empty() {
        format!(
            "{base} | omitted={}",
            omitted_field(&c.omitted_ranges, true)
        )
    } else {
        base
    }
}

/// Render the `omitted=` field: the full `[start,end);...` list when it is
/// allowed, otherwise an explicit compression marker pointing at the structured
/// evidence (`TerminalReceipt.capture`).
fn omitted_field(ranges: &[CaptureRange], full: bool) -> String {
    if ranges.is_empty() {
        return "-".to_string();
    }
    if full {
        return ranges
            .iter()
            .map(|r| format!("[{},{})", r.start, r.end))
            .collect::<Vec<_>>()
            .join(";");
    }
    format!(
        "compressed(n={}; full list in TerminalReceipt.capture.omitted_ranges)",
        ranges.len()
    )
}

/// `[start,end);...` for every window, or `-` when there are none.
fn error_ranges_list(windows: &[ErrorWindow]) -> String {
    if windows.is_empty() {
        return "-".to_string();
    }
    windows
        .iter()
        .map(|w| format!("[{},{})", w.start, w.end))
        .collect::<Vec<_>>()
        .join(";")
}

fn output_line(output: &str, truncated: bool) -> String {
    let bytes = output.len();
    let (inline, text) = if output.is_empty() {
        (false, "(no output)".to_string())
    } else {
        // `abridged == false` proves the *whole* escaped output fits in 256 B.
        let (escaped, abridged) = escape_one_line_upto(output, OUTPUT_INLINE_MAX_BYTES);
        if !truncated && !abridged {
            (true, escaped)
        } else {
            (false, String::new())
        }
    };
    let omitted = truncated || (!inline && !output.is_empty());
    format!("output | inline={inline} | omitted={omitted} | bytes={bytes} | text=\"{text}\"")
}

/// Returns `(line, preview_abridged)`.
fn error_detail_line(index: usize, w: &ErrorWindow) -> (String, bool) {
    let (preview, abridged) = escape_one_line_upto(&w.preview, ERROR_PREVIEW_MAX_BYTES);
    let line = format!(
        "error#{index} | rule={} | stream={} | range=[{},{}) | sha256={} | preview=\"{preview}\"",
        escape_one_line(&w.rule, 64),
        stream_str(w.stream),
        w.start,
        w.end,
        escape_one_line(&w.window_sha256, 64),
    );
    (line, abridged)
}

#[cfg(test)]
mod tests;
