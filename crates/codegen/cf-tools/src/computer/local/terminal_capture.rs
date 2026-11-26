//! Streaming capture evidence for the local terminal backend (E1-B1).
//!
//! [`CaptureEvidence`] sits beside the terminal's output plumbing and records:
//!
//! 1. a streaming SHA-256 over **every** ingested byte (the whole captured
//!    module — before any in-memory truncation),
//! 2. the captured byte count (the same merged-offset space as
//!    `capture_bytes` / `omitted_ranges` / `error_windows`),
//! 3. an [`ErrorExtractor`] that pulls structured error windows out of the raw
//!    byte stream at ingest time (bounded pending, cross-chunk, EOF flush),
//! 4. a [`CaptureStatus`] describing whether the capture reached a clean EOF,
//! 5. retained-artifact evidence gaps (omitted ranges, retained hash/bytes).
//!
//! The one ordering rule: `ingest` mutates capture state **before** the
//! terminal appends the same bytes to its own buffers (`output_buffer` /
//! `total_bytes`) or truncates them, so capture evidence is never derived
//! from an already-truncated tail.
//!
//! Stream order: stdout/stderr are read per tick and concatenated in the
//! order the actor observed them (`stream_order = "actor_observed"`). True
//! cross-stream chronology is NOT claimed.

use std::collections::HashSet;

use cf_file_utils::StreamingSha256;

use crate::computer::types::{
    CaptureIncompleteReason, CaptureRange, CaptureStatus, CaptureStream, ErrorWindow,
    EvidenceIncompleteReason, TerminalCaptureSummary,
};

/// Max error windows kept in a summary.
pub const MAX_ERROR_WINDOWS: usize = 32;
/// Max preview bytes per window (bounded lossy rendering of the raw window).
pub const MAX_ERROR_PREVIEW_BYTES: usize = 512;
/// Max bytes of a single unterminated line retained before it is force-closed.
/// Bounds memory for "no newline, huge output" streams (`yes`, raw binary).
const MAX_PENDING_LINE_BYTES: usize = 64 * 1024;
/// Upper bound for the emitted-window dedupe set. Windows are emitted once
/// per line, so exact duplicate keys are impossible in practice; the set is a
/// safety net and is cleared when it grows past this bound.
const EMITTED_DEDUPE_CAP: usize = 1024;

const STREAM_ORDER_ACTOR_OBSERVED: &str = "actor_observed";

// ── Rule priorities ──────────────────────────────────────────────────────────

const PRIO_LOW: u8 = 0;
const PRIO_MEDIUM: u8 = 1;
const PRIO_HIGH: u8 = 2;

#[derive(Debug, Clone, Copy)]
struct LineMatch {
    rule: &'static str,
    prio: u8,
    /// Byte index of the match start within the line.
    start: usize,
}

/// A match found on the current (possibly unterminated) line, not yet closed
/// into a window.
#[derive(Debug, Clone, Copy)]
struct OpenMatch {
    rule: &'static str,
    prio: u8,
    /// Index into the scanner's line buffer where the match starts.
    line_idx: usize,
    /// Absolute merged offset of the match start.
    start_abs: u64,
}

/// One appended piece of the current line, tagged with the true merged offset
/// where the piece began.
///
/// Bytes of the OTHER stream that were ingested in between are absent from the
/// line buffer, so a line index cannot be translated to a merged offset by
/// `line_start_abs + index` — each segment remembers its own starting offset
/// and the mapping is piecewise linear.
#[derive(Debug, Clone, Copy)]
struct LineSegment {
    /// Index in the line buffer where this piece starts.
    line_idx: usize,
    /// Merged absolute offset of this piece's first byte.
    merged_abs: u64,
}

/// Per-stream incremental line assembler + matcher.
#[derive(Debug, Default)]
struct StreamScanner {
    /// Bytes of the current unterminated line (line content kept whole so
    /// cross-chunk matches are found naturally, bounded by
    /// [`MAX_PENDING_LINE_BYTES`]).
    line: Vec<u8>,
    /// Pieces of the current line in line order; merged offsets may be
    /// non-contiguous (the other stream was ingested in between).
    segments: Vec<LineSegment>,
    /// Best match seen so far on the current line.
    open: Option<OpenMatch>,
}

impl StreamScanner {
    /// Append `piece` (observed at merged offset `piece_abs_start`) and
    /// refresh the best-match candidate for the current line.
    fn push_piece(&mut self, piece: &[u8], piece_abs_start: u64) {
        self.segments.push(LineSegment {
            line_idx: self.line.len(),
            merged_abs: piece_abs_start,
        });
        self.line.extend_from_slice(piece);
        self.refresh_open();
    }

    /// Translate an index in the line buffer to its true merged offset using
    /// the piecewise mapping. Falls back to 0 only for a lined-up-invariant
    /// scanner (never happens while a line exists).
    fn line_index_to_merged(&self, line_idx: usize) -> u64 {
        let Some(seg) = self.segments.iter().rev().find(|s| s.line_idx <= line_idx) else {
            return 0;
        };
        seg.merged_abs + (line_idx - seg.line_idx) as u64
    }

    /// True merged end (exclusive) of the current line: the merged offset of
    /// its LAST byte plus one — never `line_start_abs + line.len()`, which
    /// drifts when the other stream interleaves.
    fn line_end_merged(&self) -> u64 {
        debug_assert!(!self.line.is_empty(), "line end requested for empty line");
        match self.line.len() {
            0 => 0,
            len => self.line_index_to_merged(len - 1) + 1,
        }
    }

    fn clear_line(&mut self) {
        self.line.clear();
        self.segments.clear();
        self.open = None;
    }

    /// Recompute the best match for the current line and upgrade `open` when a
    /// higher-priority (or earlier same-priority) match appears.
    fn refresh_open(&mut self) {
        let Some(m) = best_line_match(&self.line) else {
            return;
        };
        let cand = OpenMatch {
            rule: m.rule,
            prio: m.prio,
            line_idx: m.start,
            start_abs: self.line_index_to_merged(m.start),
        };
        let keep = match self.open {
            None => true,
            Some(cur) => {
                cand.prio > cur.prio || (cand.prio == cur.prio && cand.start_abs < cur.start_abs)
            }
        };
        if keep {
            self.open = Some(cand);
        }
    }
}

/// Dedupe key for emitted windows: `(stream, start, end, rule)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct WindowKey {
    stream_tag: u8,
    start: u64,
    end: u64,
    rule_tag: u8,
}

fn stream_tag(stream: CaptureStream) -> u8 {
    match stream {
        CaptureStream::Stdout => 0,
        CaptureStream::Stderr => 1,
        CaptureStream::Merged => 2,
    }
}

fn rule_tag(rule: &str) -> u8 {
    match rule {
        "failed" => 1,
        "panicked" => 2,
        "rust_test_stdout_header" => 3,
        "test_result_failed" => 4,
        "failures" => 5,
        "pytest_failed" => 6,
        "source_diagnostic" => 7,
        "error_token" => 8,
        _ => 0,
    }
}

/// Streaming capture evidence for one process.
pub struct CaptureEvidence {
    hasher: StreamingSha256,
    /// Hash of all bytes ingested *so far*, cached by [`Self::finalize`].
    /// `to_summary` uses this when present; otherwise it takes a live
    /// non-consuming snapshot (`hasher.clone().finalize()`), so EVERY receipt
    /// carries a valid capture hash — finalized or not.
    capture_hash: Option<String>,
    capture_bytes: u64,
    status: CaptureStatus,
    scanners: [StreamScanner; 2],
    windows: Vec<(u8, ErrorWindow)>,
    error_windows_truncated: bool,
    emitted: HashSet<WindowKey>,
    omitted_ranges: Vec<CaptureRange>,
    retained_file_hash: Option<String>,
    retained_bytes: Option<u64>,
}

impl Default for CaptureEvidence {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureEvidence {
    pub fn new() -> Self {
        Self {
            hasher: StreamingSha256::new(),
            capture_hash: None,
            capture_bytes: 0,
            status: CaptureStatus::Capturing,
            scanners: [StreamScanner::default(), StreamScanner::default()],
            windows: Vec::new(),
            error_windows_truncated: false,
            emitted: HashSet::new(),
            omitted_ranges: Vec::new(),
            retained_file_hash: None,
            retained_bytes: None,
        }
    }

    pub fn capture_bytes(&self) -> u64 {
        self.capture_bytes
    }

    pub fn status(&self) -> CaptureStatus {
        self.status.clone()
    }

    pub fn set_status(&mut self, status: CaptureStatus) {
        // Genuine capture gaps are sticky: later lifecycle transitions or a
        // clean drain must not erase evidence that bytes were missed.
        if matches!(
            self.status,
            CaptureStatus::Incomplete {
                reason: CaptureIncompleteReason::ReadError | CaptureIncompleteReason::DrainTimeout
            }
        ) {
            return;
        }
        self.status = status;
    }

    /// Record a pipe read error. `ReadError` / `DrainTimeout` are sticky;
    /// every other state (including lifecycle markers such as timeout,
    /// cancel, and backgrounded) is replaced by the real read failure.
    pub fn mark_read_error(&mut self) {
        if !matches!(
            self.status,
            CaptureStatus::Incomplete {
                reason: CaptureIncompleteReason::ReadError | CaptureIncompleteReason::DrainTimeout
            }
        ) {
            self.status = CaptureStatus::Incomplete {
                reason: CaptureIncompleteReason::ReadError,
            };
        }
    }

    pub fn set_retained_hash(&mut self, hash: Option<String>) {
        self.retained_file_hash = hash;
    }

    pub fn set_retained_bytes(&mut self, bytes: Option<u64>) {
        self.retained_bytes = bytes;
    }

    /// Record that captured bytes `[start, end)` were omitted from the retained
    /// file. Repeated flushes keep the maximum end per start (no double count).
    pub fn note_omitted(&mut self, start: u64, end: u64) {
        if let Some(range) = self.omitted_ranges.iter_mut().find(|r| r.start == start) {
            if end > range.end {
                range.end = end;
            }
            return;
        }
        self.omitted_ranges.push(CaptureRange { start, end });
        self.omitted_ranges.sort_by_key(|r| r.start);
    }

    /// Ingest one chunk exactly once, in the spec order:
    /// hash → count → error extractor feed. The caller then continues its own
    /// buffer/file bookkeeping with the same bytes.
    pub fn ingest(&mut self, stream: CaptureStream, bytes: &[u8]) {
        let abs_start = self.capture_bytes;
        self.hasher.update(bytes);
        self.capture_bytes += bytes.len() as u64;
        self.hash_precomputed_invalidate();
        self.feed_stream(stream, bytes, abs_start);
    }

    fn hash_precomputed_invalidate(&mut self) {
        self.capture_hash = None;
    }

    fn feed_stream(&mut self, stream: CaptureStream, bytes: &[u8], abs_start: u64) {
        let idx = match stream {
            CaptureStream::Stderr => 1,
            CaptureStream::Stdout | CaptureStream::Merged => 0,
        };
        let mut consumed = 0usize;
        while consumed < bytes.len() {
            match memchr_newline(bytes, consumed) {
                Some(nl) => {
                    let piece = &bytes[consumed..=nl];
                    self.scanners[idx].push_piece(piece, abs_start + consumed as u64);
                    self.close_scanner_line(idx, stream);
                    consumed = nl + 1;
                }
                None => {
                    let piece = &bytes[consumed..];
                    self.scanners[idx].push_piece(piece, abs_start + consumed as u64);
                    consumed = bytes.len();
                }
            }
        }
        // Bound the pending line: a huge unterminated line is force-closed at
        // the cap (window end = what we observed), then the line resets.
        if self.scanners[idx].line.len() > MAX_PENDING_LINE_BYTES {
            self.close_scanner_line(idx, stream);
        }
    }

    /// Emit the current line's open match (if any) as a window, then clear it.
    fn close_scanner_line(&mut self, idx: usize, stream: CaptureStream) {
        let Some(open) = self.scanners[idx].open.take() else {
            self.scanners[idx].clear_line();
            return;
        };
        let end_abs = self.scanners[idx].line_end_merged();
        let raw_start = open.line_idx;
        let raw: Vec<u8> = self.scanners[idx]
            .line
            .get(raw_start..)
            .unwrap_or(&[])
            .to_vec();
        self.scanners[idx].clear_line();
        self.emit_window(stream, open.rule, open.prio, open.start_abs, end_abs, &raw);
    }

    fn emit_window(
        &mut self,
        stream: CaptureStream,
        rule: &'static str,
        prio: u8,
        start: u64,
        end: u64,
        raw: &[u8],
    ) {
        let key = WindowKey {
            stream_tag: stream_tag(stream),
            start,
            end,
            rule_tag: rule_tag(rule),
        };
        if !self.emitted.insert(key) {
            return;
        }
        if self.emitted.len() > EMITTED_DEDUPE_CAP {
            self.emitted.clear();
            self.emitted.insert(key);
        }

        let window = ErrorWindow {
            stream,
            start,
            end,
            rule: rule.to_string(),
            window_sha256: cf_file_utils::sha256_hex(raw),
            preview: bounded_preview(raw),
        };

        if self.windows.len() < MAX_ERROR_WINDOWS {
            self.windows.push((prio, window));
            return;
        }

        // Cap reached: evict the lowest-priority (earliest) window if the new
        // one outranks it; otherwise drop the new one. Either way the summary
        // reports truncation.
        let lowest = self
            .windows
            .iter()
            .enumerate()
            .min_by_key(|(i, (p, _))| (*p, *i))
            .map(|(i, (p, _))| (i, *p));
        match lowest {
            Some((idx, min_prio)) if prio > min_prio => {
                self.windows.remove(idx);
                self.windows.push((prio, window));
                self.error_windows_truncated = true;
            }
            _ => {
                self.error_windows_truncated = true;
            }
        }
    }

    /// The ONLY EOF flush entry point for the error extractor: closes trailing
    /// unterminated lines and caches the hash of everything ingested so far
    /// (hasher clone — non-destructive).
    ///
    /// `finalize` does NOT gate hash availability: `to_summary` produces a
    /// valid "as captured so far" hash on every receipt, including an
    /// unfinalized timeout/cancel/backgrounded first receipt. Only the error
    /// windows' EOF half-line flush depends on this call.
    /// Call only on final drain completion / kill_task finalization.
    pub fn finalize(&mut self) {
        for (idx, stream) in [CaptureStream::Stdout, CaptureStream::Stderr]
            .into_iter()
            .enumerate()
        {
            if !self.scanners[idx].line.is_empty() || self.scanners[idx].open.is_some() {
                self.close_scanner_line(idx, stream);
            }
        }
        self.capture_hash = Some(self.hasher.clone().finalize());
    }

    /// Build the terminal-facing summary. `file_error` is the terminal's
    /// recorded flush/size/read error (`None` when clean); it contributes
    /// [`EvidenceIncompleteReason::FileError`] and never touches the capture
    /// incompleteness reason.
    ///
    /// `capture_hash` here is ALWAYS `Some`: when `finalize` has cached it we
    /// clone the String; otherwise we take a non-consuming snapshot of the
    /// running hasher (`hasher.clone().finalize()`), so unfinalized receipts
    /// (timeout / cancel / backgrounded first receipts) still describe their
    /// captured bytes exactly.
    pub fn to_summary(&self, file_error: Option<&str>) -> TerminalCaptureSummary {
        let capture_complete = matches!(self.status, CaptureStatus::Complete);
        let capture_incomplete_reason = match &self.status {
            CaptureStatus::Incomplete { reason } => Some(*reason),
            _ => None,
        };

        let mut reasons: Vec<EvidenceIncompleteReason> = Vec::new();
        if file_error.is_some() {
            reasons.push(EvidenceIncompleteReason::FileError);
        }
        if !self.omitted_ranges.is_empty() {
            reasons.push(EvidenceIncompleteReason::RetainedTruncated);
        }
        if self.error_windows_truncated {
            reasons.push(EvidenceIncompleteReason::ErrorWindowLimit);
        }
        if self.retained_file_hash.is_none() {
            reasons.push(EvidenceIncompleteReason::RetainedFileMissing);
        }

        let evidence_incomplete = !capture_complete
            || !self.omitted_ranges.is_empty()
            || file_error.is_some()
            || self.error_windows_truncated
            || self.retained_file_hash.is_none();

        TerminalCaptureSummary {
            capture_hash: Some(match &self.capture_hash {
                Some(h) => h.clone(),
                None => self.hasher.clone().finalize(),
            }),
            capture_bytes: self.capture_bytes,
            capture_complete,
            capture_incomplete_reason,
            retained_file_hash: self.retained_file_hash.clone(),
            retained_bytes: self.retained_bytes,
            evidence_incomplete,
            evidence_incomplete_reasons: reasons,
            omitted_ranges: self.omitted_ranges.clone(),
            error_windows: self.windows.iter().map(|(_, w)| w.clone()).collect(),
            error_windows_truncated: self.error_windows_truncated,
            stream_order: STREAM_ORDER_ACTOR_OBSERVED.to_string(),
        }
    }
}

// ── Error extraction: per-line matcher ───────────────────────────────────────

fn memchr_newline(bytes: &[u8], from: usize) -> Option<usize> {
    bytes[from..]
        .iter()
        .position(|b| *b == b'\n')
        .map(|i| from + i)
}

fn find_all<'a>(hay: &'a [u8], needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    hay.windows(needle.len())
        .enumerate()
        .filter(move |(_, w)| *w == needle)
        .map(|(i, _)| i)
}

fn bounded_preview(raw: &[u8]) -> String {
    let end = raw.len().min(MAX_ERROR_PREVIEW_BYTES);
    // Bounded lossy: only the retained raw slice is rendered, never a whole
    // non-UTF-8 buffer.
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

/// Find the single best error match on one line: highest priority wins; at
/// equal priority the earliest match wins. One window per line per stream.
fn best_line_match(line: &[u8]) -> Option<LineMatch> {
    let mut best: Option<LineMatch> = None;
    let mut consider = |rule: &'static str, prio: u8, start: usize| {
        let better = match best {
            None => true,
            Some(cur) => prio > cur.prio || (prio == cur.prio && start < cur.start),
        };
        if better {
            best = Some(LineMatch { rule, prio, start });
        }
    };

    // ── High priority ──
    if let Some(i) = find_all(line, b"test result: FAILED").next() {
        consider("test_result_failed", PRIO_HIGH, i);
    }
    if let Some(i) = find_all(line, b" stdout ----").next() {
        consider("rust_test_stdout_header", PRIO_HIGH, i);
    }
    if let Some(i) = find_all(line, b"panicked at").next() {
        consider("panicked", PRIO_HIGH, i);
    }
    if let Some(i) = find_all(line, b"failures:").next() {
        consider("failures", PRIO_HIGH, i);
    }
    // pytest summary lines: `FAILED path::test ...`
    if line.starts_with(b"FAILED ") && find_all(line, b"::").next().is_some() {
        consider("pytest_failed", PRIO_HIGH, 0);
    }
    // Bare FAILED marker. Skip when it already belongs to a higher rule on the
    // same line (e.g. `test result: FAILED.`, `FAILED path::test`) so a line
    // yields exactly one window.
    if let Some(i) = find_all(line, b"FAILED").next()
        && !line[..i].windows(8).any(|w| w == b"result: ")
        && !(line.starts_with(b"FAILED ") && line[i..].windows(2).any(|w| w == b"::"))
    {
        consider("failed", PRIO_HIGH, i);
    }

    // ── Medium priority ──
    if let Some(i) = find_source_diagnostic(line) {
        consider("source_diagnostic", PRIO_MEDIUM, i);
    }

    // ── Low priority ──
    if let Some(i) = find_error_token(line) {
        consider("error_token", PRIO_LOW, i);
    }

    best
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `\berror\b`, ASCII case-insensitive, with explicit-negation exclusion
/// (`no error`, `0 errors`, `without error`, `not error`, ...).
fn find_error_token(line: &[u8]) -> Option<usize> {
    let needle = b"error";
    let mut i = 0usize;
    while i + needle.len() <= line.len() {
        let candidate = &line[i..i + needle.len()];
        if candidate.eq_ignore_ascii_case(needle) {
            let boundary_before = i == 0 || !is_word_byte(line[i - 1]);
            let after = i + needle.len();
            let boundary_after = after == line.len() || !is_word_byte(line[after]);
            if boundary_before && boundary_after && !is_negated_error(line, i) {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn is_negated_error(line: &[u8], match_start: usize) -> bool {
    // Walk back over separators, then collect the preceding word (≤ 8 bytes).
    let mut end = match_start;
    while end > 0
        && matches!(
            line[end - 1],
            b' ' | b'\t' | b'-' | b'"' | b'\'' | b'(' | b':'
        )
    {
        end -= 1;
    }
    let start = end.saturating_sub(8);
    let word: Vec<u8> = line[start..end]
        .iter()
        .copied()
        .filter(|b| is_word_byte(*b))
        .map(|b| b.to_ascii_lowercase())
        .collect();
    matches!(
        word.as_slice(),
        b"no" | b"zero" | b"without" | b"not" | b"never" | b"0" | b"none"
    )
}

fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'/' | b'\\' | b'.' | b'_' | b'-' | b'~')
}

fn looks_like_source_path(token: &[u8]) -> bool {
    if token.is_empty() {
        return false;
    }
    let Some(dot) = token.iter().rposition(|b| *b == b'.') else {
        return false;
    };
    let ext = &token[dot + 1..];
    const EXTS: &[&[u8]] = &[
        b"rs", b"py", b"ts", b"tsx", b"js", b"jsx", b"go", b"c", b"cc", b"cpp", b"h", b"hpp",
        b"java", b"rb", b"sh", b"toml", b"yaml", b"yml", b"json", b"md", b"kt", b"swift", b"zig",
        b"lua",
    ];
    EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e))
}

/// Common `file:line[:col]` source diagnostic, located by raw bytes.
fn find_source_diagnostic(line: &[u8]) -> Option<usize> {
    let mut i = 0usize;
    while i + 1 < line.len() {
        if line[i] == b':' && line[i + 1].is_ascii_digit() {
            let mut token_start = i;
            while token_start > 0 && is_path_byte(line[token_start - 1]) {
                token_start -= 1;
            }
            if token_start < i {
                let token = &line[token_start..i];
                let mut j = i + 1;
                while j < line.len() && line[j].is_ascii_digit() {
                    j += 1;
                }
                // Optional `:col`.
                if j + 1 < line.len() && line[j] == b':' && line[j + 1].is_ascii_digit() {
                    j += 1;
                    while j < line.len() && line[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                let terminated = j == line.len() || !line[j].is_ascii_alphanumeric();
                if looks_like_source_path(token) && terminated {
                    return Some(token_start);
                }
            }
            // Not a `file:line` diagnostic (e.g. an `ls -la` clock time
            // `01:06`, a ratio, or a Windows drive path): advance past the
            // colon and its digit run. The previous loop tested `line[i]`
            // (always `:`) for a digit and never advanced, so any such
            // `:<digit>` wedged the scan — and with it `ingest` and the
            // terminal actor — in an infinite loop.
            i += 1;
            while i < line.len() && line[i].is_ascii_digit() {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    None
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests;
