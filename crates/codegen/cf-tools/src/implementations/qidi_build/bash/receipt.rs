//! Model-visible terminal receipt renderer (E1-B2).
//!
//! Turns a [`TerminalCaptureSummary`] plus [`TerminalReceiptMetadata`] and the
//! already-normalized command output into a single compact string that stays
//! under a fixed byte budget. The rendered text is the **single source** for
//! both the model prompt (`BashOutput.output_for_prompt`) and the chat
//! completion output (`BashOutput.receipt.rendered`), so the two tracks can
//! never disagree.
//!
//! Design constraints (see `spec-b2.md`):
//! - Hard byte cap on `rendered` (caller passes
//!   [`crate::DEFAULT_TOOL_OUTPUT_BYTES`]); the cap covers the status header,
//!   capture evidence, error windows and head/tail — not the registry wrapper.
//! - UTF-8 safe truncation (never cut a code point).
//! - Priority: status header > error-window metadata/preview > head > tail.
//! - Error windows are **never removed** at render time; when previews do not
//!   fit they are compressed and `render_error_windows_truncated` is set.
//! - When evidence is incomplete the retained-file locator and omitted ranges
//!   are always present; the receipt never claims full retrievability.

use crate::computer::types::{
    CaptureIncompleteReason, CaptureStream, ErrorWindow, EvidenceIncompleteReason,
    TerminalCaptureSummary, TerminalReceipt, TerminalReceiptMetadata,
};

use super::KillReason;

/// Maximum bytes of a single error-window preview in the receipt. Previews are
/// additionally compressed when the overall budget is tight.
const PREVIEW_MAX_BYTES: usize = 512;

/// Safety head-room for section-separator newlines and clamp rounding. Keeping
/// the accounting conservative guarantees the hard cap even in edge cases.
const SECTION_OVERHEAD: usize = 8;

/// Environment variable selecting the model-visible receipt mode.
pub(crate) const RECEIPT_MODE_ENV: &str = "QIDI_TERMINAL_RECEIPT_MODE";

/// Model-visible receipt mode (E1-B2, opt-in since the default-off decision).
///
/// [`ReceiptMode::Off`] is the production default: no receipt is rendered and
/// the prompt/CCO tracks keep the legacy behaviour byte-for-byte.
/// [`ReceiptMode::Full`] renders the full receipt (output head/tail included);
/// [`ReceiptMode::Report`] renders the compact report variant from
/// [`report::render_report_receipt`]. Both are explicit experiments only.
/// Selection is read once per foreground run from [`RECEIPT_MODE_ENV`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReceiptMode {
    /// Production default (unset / empty / `off`): legacy tracks, no receipt.
    Off,
    /// Opt-in experiment: full structured receipt.
    Full,
    /// Opt-in experiment: compact "agent report" receipt.
    Report,
}

impl ReceiptMode {
    /// Pure classifier (no env access, no logging) so the mapping is testable.
    ///
    /// Returns `(mode, known)`, where `known` says whether the value was one of
    /// the spellings this module accepts on purpose. `None` / empty / `off` →
    /// `(Off, true)`; `full` → `(Full, true)`; `report` → `(Report, true)`;
    /// anything else → `(Off, false)`. Surrounding whitespace is ignored and
    /// matching is case-sensitive, so `FULL` is an invalid spelling.
    pub(crate) fn classify(value: Option<&str>) -> (Self, bool) {
        match value.map(str::trim) {
            None | Some("" | "off") => (Self::Off, true),
            Some("full") => (Self::Full, true),
            Some("report") => (Self::Report, true),
            Some(_) => (Self::Off, false),
        }
    }

    /// Pure parser (no env access, no logging) so the mapping is testable.
    ///
    /// `None` / empty / `off` → [`ReceiptMode::Off`]; `full` →
    /// [`ReceiptMode::Full`]; `report` → [`ReceiptMode::Report`]; any other
    /// value → [`ReceiptMode::Off`] (see [`Self::classify`] for the `known`
    /// flag that drives the [`Self::from_env`] warning).
    ///
    /// Delegates to [`Self::classify`], so there is no second mapping to keep
    /// in sync. Production selection goes through [`Self::from_env`].
    #[allow(dead_code)] // pure parser exercised by tests only
    pub(crate) fn parse(value: Option<&str>) -> Self {
        Self::classify(value).0
    }

    /// Production selection: reads [`RECEIPT_MODE_ENV`].
    ///
    /// An unrecognised raw value disables the receipt ([`ReceiptMode::Off`],
    /// i.e. the legacy tracks) and warns at most once per process (a per-run
    /// warning would be pure noise).
    pub(crate) fn from_env() -> Self {
        static WARN_ONCE: std::sync::Once = std::sync::Once::new();
        let raw = std::env::var(RECEIPT_MODE_ENV).ok();
        let (mode, known) = Self::classify(raw.as_deref());
        if !known {
            let value = raw.as_deref().unwrap_or("").trim();
            WARN_ONCE.call_once(|| {
                tracing::warn!(
                    env = RECEIPT_MODE_ENV,
                    value = value,
                    "invalid terminal receipt mode; terminal receipt disabled"
                );
            });
        }
        mode
    }
}

/// Errors that force the caller onto the fallback-receipt path.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum ReceiptRenderError {
    /// The budget cannot even hold the mandatory status header + capture
    /// evidence + error-window metadata.
    #[error("receipt budget too small: need at least {required} bytes, budget is {budget}")]
    BudgetTooSmall { required: usize, budget: usize },
    /// The metadata carries no identifying information at all.
    #[error("receipt metadata is empty")]
    EmptyMetadata,
}

/// Render a structured terminal receipt.
///
/// `normalized_output` must already be ANSI-stripped and soft-wrapped
/// (`BashOutput::make_output_for_prompt`); this function only performs UTF-8
/// safe truncation.
#[allow(clippy::too_many_arguments)]
pub fn render_receipt(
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

    // ── Section 1: status header ────────────────────────────────────────────
    let header = status_header(exit_code, signal, timed_out, truncated, metadata);

    // ── Section 2: capture evidence ─────────────────────────────────────────
    let capture_block = capture_block(capture, metadata);

    // ── Section 3: error-window metadata (mandatory; previews are separate) ──
    let windows_meta = windows_metadata_block(&capture.error_windows);

    let fixed = join_sections(&[header, capture_block, windows_meta]);

    // The mandatory skeleton must fit; otherwise the caller falls back.
    if budget < fixed.len() + SECTION_OVERHEAD {
        return Err(ReceiptRenderError::BudgetTooSmall {
            required: fixed.len() + SECTION_OVERHEAD,
            budget,
        });
    }
    let rem = budget - fixed.len() - SECTION_OVERHEAD;

    // ── Section 3b: error-window previews (compressible, never removed) ──────
    let (previews_section, render_error_windows_truncated) =
        build_previews(&capture.error_windows, rem);

    let prefix = if previews_section.is_empty() {
        fixed
    } else {
        format!("{fixed}\n{previews_section}")
    };

    // ── Section 4: output head/tail ─────────────────────────────────────────
    // Non-empty output must always carry an explicit omission marker; if it
    // cannot, `build_output` returns `BudgetTooSmall` and the caller falls back
    // rather than silently emitting an empty (or silently truncated) section.
    let output_budget = budget.saturating_sub(prefix.len() + 1);
    // `build_output` never returns an empty section on success.
    let output_section = build_output(normalized_output, output_budget)?;

    let rendered = format!("{prefix}\n{output_section}");
    // R2 (N2): no silent truncation of the assembled receipt. If the accounting
    // above ever exceeds the budget, surface it so the caller uses the marked
    // fallback instead of a receipt whose marker/locator was silently clipped.
    if rendered.len() > budget {
        return Err(ReceiptRenderError::BudgetTooSmall {
            required: rendered.len(),
            budget,
        });
    }

    Ok(TerminalReceipt {
        capture: capture.clone(),
        metadata: metadata.clone(),
        rendered,
        render_error_windows_truncated,
    })
}

/// A metadata struct with no identifying content. Used to reject receipts that
/// would carry no evidence value.
fn metadata_is_empty(m: &TerminalReceiptMetadata) -> bool {
    m.task_id.is_empty()
        && m.command_hash.is_empty()
        && m.cwd.is_empty()
        && m.output_file.is_empty()
}

fn join_sections(parts: &[String]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

fn status_header(
    exit_code: i32,
    signal: Option<&str>,
    timed_out: bool,
    truncated: bool,
    m: &TerminalReceiptMetadata,
) -> String {
    // Mirror `format_default_prompt`: a synthetic kill reason renders as
    // `killed (reason)` instead of the misleading `-1` sentinel.
    let exit_repr = match signal.and_then(|s| s.parse::<KillReason>().ok()) {
        Some(reason) => format!("killed ({reason})"),
        None => exit_code.to_string(),
    };
    let signal_str = signal.unwrap_or("none");
    let pid_str = m
        .pid
        .map(|p| p.to_string())
        .unwrap_or_else(|| "-".to_string());
    let owner = m.owner_session_id.as_deref().unwrap_or("-");
    let end = m
        .end_time_unix_ms
        .map(|e| e.to_string())
        .unwrap_or_else(|| "running".to_string());
    [
        "[terminal receipt]".to_string(),
        format!("exit: {exit_repr}"),
        format!("signal: {signal_str}"),
        format!("timed_out: {timed_out}"),
        format!("truncated: {truncated}"),
        format!("task_id: {}", m.task_id),
        format!("command_hash: {}", m.command_hash),
        format!("cwd: {}", m.cwd),
        format!("start_ms: {}", m.start_time_unix_ms),
        format!("end_ms: {end}"),
        format!("pid: {pid_str}"),
        format!("owner_session_id: {owner}"),
        format!("output_file: {}", m.output_file),
        format!("total_bytes: {}", m.total_bytes),
    ]
    .join("\n")
}

fn capture_block(c: &TerminalCaptureSummary, m: &TerminalReceiptMetadata) -> String {
    let capture_hash = c.capture_hash.as_deref().unwrap_or("-");
    let retained_hash = c.retained_file_hash.as_deref().unwrap_or("-");
    let retained_bytes = c
        .retained_bytes
        .map(|b| b.to_string())
        .unwrap_or_else(|| "-".to_string());
    let incomplete_reason = c
        .capture_incomplete_reason
        .map(capture_reason_str)
        .unwrap_or("-");
    let evidence_reasons = if c.evidence_incomplete_reasons.is_empty() {
        "-".to_string()
    } else {
        c.evidence_incomplete_reasons
            .iter()
            .map(|r| evidence_reason_str(*r))
            .collect::<Vec<_>>()
            .join(",")
    };
    let omitted = if c.omitted_ranges.is_empty() {
        "-".to_string()
    } else {
        c.omitted_ranges
            .iter()
            .map(|r| format!("[{},{})", r.start, r.end))
            .collect::<Vec<_>>()
            .join(",")
    };
    [
        "[capture evidence]".to_string(),
        format!("capture_bytes: {}", c.capture_bytes),
        format!("capture_hash: {capture_hash}"),
        format!("capture_complete: {}", c.capture_complete),
        format!("capture_incomplete_reason: {incomplete_reason}"),
        format!("retained_bytes: {retained_bytes}"),
        format!("retained_file_hash: {retained_hash}"),
        format!("evidence_incomplete: {}", c.evidence_incomplete),
        format!("evidence_incomplete_reasons: {evidence_reasons}"),
        format!("omitted_ranges: {omitted}"),
        format!("error_windows: {}", c.error_windows.len()),
        format!("error_windows_truncated: {}", c.error_windows_truncated),
        format!("stream_order: {}", c.stream_order),
        // Always surface the retained-file locator so evidence gaps are never
        // mistaken for full retrievability.
        format!("retained_file: {}", m.output_file),
    ]
    .join("\n")
}

fn windows_metadata_block(windows: &[ErrorWindow]) -> String {
    if windows.is_empty() {
        return String::new();
    }
    let mut lines = vec![format!("[error windows] count={}", windows.len())];
    for (i, w) in windows.iter().enumerate() {
        lines.push(format!(
            "#{i} rule={} stream={} range=[{},{}) sha256={}",
            w.rule,
            stream_str(w.stream),
            w.start,
            w.end,
            w.window_sha256
        ));
    }
    lines.join("\n")
}

/// Build the preview section. Previews are bounded to [`PREVIEW_MAX_BYTES`]
/// each. If that does not fit in `rem`, previews are compressed (down to empty),
/// `render_error_windows_truncated` is set, and an explicit marker + retained
/// locator is emitted. The window *metadata* is always kept in the fixed block.
fn build_previews(windows: &[ErrorWindow], rem: usize) -> (String, bool) {
    if windows.is_empty() {
        return (String::new(), false);
    }
    let full = render_previews(windows, PREVIEW_MAX_BYTES);
    if full.len() <= rem {
        return (full, false);
    }
    // Doesn't fit: emit a marker (which carries the retained locator) and
    // compress previews into whatever budget remains.
    let marker = render_previews_truncated_marker();
    let avail = rem.saturating_sub(marker.len() + 1);
    // `full` above already proved `PREVIEW_MAX_BYTES` does not fit, so the
    // compression ladder starts at the next smaller cap (N5: no duplicate
    // full-cap recomputation).
    let caps = [256, 128, 64, 32, 16, 8, 4];
    let mut chosen = String::new();
    for cap in caps {
        let candidate = render_previews(windows, cap);
        if candidate.len() <= avail {
            chosen = candidate;
            break;
        }
    }
    let section = if chosen.is_empty() {
        marker
    } else {
        format!("{chosen}\n{marker}")
    };
    (section, true)
}

fn render_previews(windows: &[ErrorWindow], cap: usize) -> String {
    windows
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let preview = truncate_prefix(&w.preview, cap);
            format!("  #{i} preview: {preview}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_previews_truncated_marker() -> String {
    "[render warning: error-window previews compressed to fit the receipt budget; \
     all window metadata above is preserved; use retained_file for full output]"
        .to_string()
}

/// Build the `[output]` section.
///
/// Invariants (E1-B2 R1/R2):
/// - A non-empty output is **never** silently truncated or dropped: whenever it
///   cannot be shown in full, the section carries an explicit `omitted` marker
///   that also names the retained file.
/// - Order (R2 N1): if the complete output fits it is returned immediately —
///   a small but fully-fitting output is never rejected just because a
///   hypothetical omission marker would not fit.
/// - Only when the complete output does not fit do we require room for the
///   worst-case omission marker (the one naming `output.len()` bytes); if that
///   is unavailable, [`ReceiptRenderError::BudgetTooSmall`] is returned instead
///   of an empty/silent section, so the caller falls back to a marked receipt.
fn build_output(output: &str, budget: usize) -> Result<String, ReceiptRenderError> {
    const HEAD: &str = "[output]\n";
    if output.is_empty() {
        let section = format!("{HEAD}(no output)");
        if section.len() <= budget {
            return Ok(section);
        }
        return Err(ReceiptRenderError::BudgetTooSmall {
            required: section.len(),
            budget,
        });
    }
    // R2 N1: the complete output wins. This must be checked *before* the
    // omission-marker reserve, otherwise a fully-fitting small output could be
    // wrongly rejected.
    if HEAD.len() + output.len() <= budget {
        return Ok(format!("{HEAD}{output}"));
    }
    // Complete output does not fit; reserve the longest omission marker we can
    // ever emit (it names `output.len()` bytes). The real marker is never
    // longer, so the assembled section then fits the budget.
    let reserve = omitted_marker(output.len()).len();
    let minimum = HEAD.len() + reserve;
    if budget < minimum {
        return Err(ReceiptRenderError::BudgetTooSmall {
            required: minimum,
            budget,
        });
    }
    // Split head/tail around the omission marker. When `body == 0` the section
    // is the head marker plus the full-output omission marker — still explicit,
    // never an empty/silent section.
    let body = budget - HEAD.len() - reserve;
    let head_budget = body / 2;
    let tail_budget = body - head_budget;
    let head = truncate_prefix(output, head_budget);
    let tail = truncate_suffix(output, tail_budget);
    let omitted = output.len().saturating_sub(head.len() + tail.len());
    Ok(format!("{HEAD}{head}{}{tail}", omitted_marker(omitted)))
}

fn omitted_marker(omitted: usize) -> String {
    format!("\n[... omitted {omitted} bytes; see retained_file for full output ...]\n")
}

/// Build a fallback receipt render (E1-B2 R2 N3/N4/N6).
///
/// Called by [`super::fallback_receipt`] when [`render_receipt`] fails. The
/// fallback is the *single honest exit*: the fallback marker is never truncated,
/// the dropped legacy byte count is always declared as `legacy_omitted_bytes=N`,
/// and when error windows exist the marker states their previews were omitted
/// while the caller sets `render_error_windows_truncated=true` (so the
/// structured field never contradicts the visible text).
///
/// Returns `(rendered, render_error_windows_truncated)`; `rendered` is always
/// `<= budget` except for the pathological marker-only overrun documented
/// below (unreachable under the production 40 000-byte budget).
pub(super) fn render_fallback(
    legacy: &str,
    err: &ReceiptRenderError,
    capture: &TerminalCaptureSummary,
    metadata: &TerminalReceiptMetadata,
    truncated: bool,
    budget: usize,
) -> (String, bool) {
    let windows = capture.error_windows.len();
    let windows_truncated = windows > 0;

    // Worst-case marker (omitted == legacy.len() gives the longest byte count).
    let worst_marker = fallback_marker(
        err,
        capture.capture_complete,
        &metadata.output_file,
        truncated,
        windows,
        false,
        legacy.len(),
    );
    if worst_marker.len() <= budget {
        // Normal path: keep a UTF-8-safe legacy prefix and the full marker.
        let keep = budget - worst_marker.len();
        let prefix = truncate_prefix(legacy, keep);
        let omitted = legacy.len() - prefix.len();
        let marker = fallback_marker(
            err,
            capture.capture_complete,
            &metadata.output_file,
            truncated,
            windows,
            false,
            omitted,
        );
        return (format!("{prefix}{marker}"), windows_truncated);
    }

    // The marker alone (with the full retained path) does not fit: this can
    // only happen with an extreme `retained_file` path. Drop the legacy prompt
    // entirely and shorten the locator, flagging `locator_truncated=true`; the
    // full path remains in `TerminalReceipt.metadata.output_file`.
    let empty_path_marker = fallback_marker(
        err,
        capture.capture_complete,
        "",
        truncated,
        windows,
        true,
        legacy.len(),
    );
    if empty_path_marker.len() >= budget {
        // Pathological: not even the key-only marker fits. Keep the keys intact
        // (never truncate the marker); unreachable at the 40k production budget.
        return (empty_path_marker, windows_truncated);
    }
    let path_budget = budget - empty_path_marker.len();
    let short_path = truncate_suffix(&metadata.output_file, path_budget);
    let compact = fallback_marker(
        err,
        capture.capture_complete,
        short_path,
        truncated,
        windows,
        true,
        legacy.len(),
    );
    (compact, windows_truncated)
}

/// Render the fallback marker. Keys (`receipt fallback`, `retained_file=`,
/// `legacy_omitted_bytes=`, and — when windows exist — `error_windows=` /
/// `error_window_previews=omitted`) are always present; `locator_truncated=true`
/// is added only when `path` was shortened.
#[allow(clippy::too_many_arguments)]
fn fallback_marker(
    err: &ReceiptRenderError,
    capture_complete: bool,
    path: &str,
    truncated: bool,
    windows: usize,
    locator_truncated: bool,
    omitted: usize,
) -> String {
    let mut marker = format!(
        "\n\n[receipt fallback: reason={err}; capture_complete={capture_complete}; \
         retained_file={path}; truncated={truncated}"
    );
    if windows > 0 {
        marker.push_str(&format!(
            "; error_windows={windows}; error_window_previews=omitted"
        ));
    }
    marker.push_str(&format!("; legacy_omitted_bytes={omitted}"));
    if locator_truncated {
        marker.push_str("; locator_truncated=true");
    }
    marker.push(']');
    marker
}

fn capture_reason_str(r: CaptureIncompleteReason) -> &'static str {
    match r {
        CaptureIncompleteReason::DrainTimeout => "drain_timeout",
        CaptureIncompleteReason::ReadError => "read_error",
        CaptureIncompleteReason::CancelledBeforeDrain => "cancelled_before_drain",
        CaptureIncompleteReason::TimeoutBeforeDrain => "timeout_before_drain",
        CaptureIncompleteReason::BackgroundedBeforeDrain => "backgrounded_before_drain",
        CaptureIncompleteReason::Unknown => "unknown",
    }
}

fn evidence_reason_str(r: EvidenceIncompleteReason) -> &'static str {
    match r {
        EvidenceIncompleteReason::FileError => "file_error",
        EvidenceIncompleteReason::RetainedTruncated => "retained_truncated",
        EvidenceIncompleteReason::ErrorWindowLimit => "error_window_limit",
        EvidenceIncompleteReason::RetainedFileMissing => "retained_file_missing",
    }
}

fn stream_str(s: CaptureStream) -> &'static str {
    match s {
        CaptureStream::Stdout => "stdout",
        CaptureStream::Stderr => "stderr",
        CaptureStream::Merged => "merged",
    }
}

/// Longest UTF-8-safe prefix of `s` not exceeding `max_bytes`.
fn truncate_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Longest UTF-8-safe suffix of `s` not exceeding `max_bytes`.
fn truncate_suffix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len() - max_bytes;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

// E1-B2 REPORT experiment variant (compact report receipt). Separate entry
// point; the full renderer above is untouched. Reached through
// `bash::apply_receipt_tracks` → `render_for_mode` only under the explicit
// `QIDI_TERMINAL_RECEIPT_MODE=report` opt-in (default is `off`).
pub(crate) mod report;

#[cfg(test)]
mod tests;
