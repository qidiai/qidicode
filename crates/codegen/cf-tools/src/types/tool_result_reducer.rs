//! Phase 2A tool-result reducer: bounded `grep` summaries + a local evidence
//! archive with a `read_evidence` expansion tool.
//!
//! Opt-in via `QIDI_TOOL_RESULT_REDUCER=off|grep|1` (default `off`). When the
//! flag is off — and for every output that is not a qualifying `grep`
//! `GrepSearch` result — the model-visible prompt text is returned unchanged.
//!
//! Touches only the model-visible prompt text and a private on-disk archive
//! (mode `0600`, 7-day / 256 MB oldest-first) exposed via `read_evidence`.
//! Cost-event schemas are untouched.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::types::output::{GrepSearchOutput, ToolOutput};

/// Environment switch for the reducer.
pub const REDUCER_ENV: &str = "QIDI_TOOL_RESULT_REDUCER";
/// Environment variable that overrides the qidi home root.
pub const QIDI_HOME_ENV: &str = "QIDI_HOME";
/// Evidence directory relative to the qidi home root.
pub const EVIDENCE_REL_DIR: &str = "evidence/tool-results";
/// Prefix on every evidence id (`ev_<sha256>`).
pub const EVIDENCE_ID_PREFIX: &str = "ev_";
/// Rendered prompt text must be strictly larger than this to be eligible.
pub const MIN_REDUCE_BYTES: usize = 2048;
/// Number of files listed in the summary.
pub const MAX_TOP_FILES: usize = 10;
/// Number of matching lines listed in the summary.
pub const MAX_FIRST_MATCH_LINES: usize = 20;
/// Minimum saving (percent of raw bytes) required to apply the summary.
pub const MIN_SAVINGS_PERCENT: usize = 10;
/// Retention window for archived evidence.
pub const EVIDENCE_RETENTION_DAYS: u64 = 7;
/// Retention byte cap for archived evidence.
pub const EVIDENCE_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Default `read_evidence` window.
pub const READ_EVIDENCE_DEFAULT_BYTES: usize = 8 * 1024;
/// Hard `read_evidence` window cap.
pub const READ_EVIDENCE_MAX_BYTES: usize = 32 * 1024;

// ---------------------------------------------------------------------------
// Flag
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReducerMode {
    Off,
    Grep,
}

impl ReducerMode {
    /// Parse the raw flag value. Only `grep` and `1` enable the reducer.
    pub fn parse(raw: Option<&str>) -> Self {
        match raw {
            Some("grep") | Some("1") => Self::Grep,
            _ => Self::Off,
        }
    }
}

/// Resolve the live flag from the environment (default `off`).
pub fn reducer_mode_from_env() -> ReducerMode {
    ReducerMode::parse(std::env::var(REDUCER_ENV).ok().as_deref())
}

/// Effective reducer mode (test override wins over the environment).
pub fn reducer_mode() -> ReducerMode {
    #[cfg(test)]
    if let Some(mode) = *tests::TEST_MODE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
    {
        return mode;
    }
    reducer_mode_from_env()
}

// ---------------------------------------------------------------------------
// Decision + outcome
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReducerDecision {
    FlagOff,
    ToolNotGrep,
    OutputNotGrepSearch,
    OutputTooSmall,
    ErrorStatus,
    LowSavings,
    EvidenceWriteFailed,
    Applied,
}

impl ReducerDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FlagOff => "flag_off",
            Self::ToolNotGrep => "tool_not_grep",
            Self::OutputNotGrepSearch => "output_not_grep_search",
            Self::OutputTooSmall => "output_too_small",
            Self::ErrorStatus => "error_status",
            Self::LowSavings => "low_savings",
            Self::EvidenceWriteFailed => "evidence_write_failed",
            Self::Applied => "applied",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReductionOutcome {
    /// Model-visible prompt text (legacy text unless `Applied`).
    pub prompt_text: String,
    pub decision: ReducerDecision,
    pub evidence_id: Option<String>,
    pub raw_bytes: usize,
    pub model_visible_bytes: usize,
}

impl ReductionOutcome {
    fn passthrough(legacy_prompt: &str, decision: ReducerDecision) -> Self {
        let len = legacy_prompt.len();
        emit_decision(len, len, decision, None);
        Self {
            prompt_text: legacy_prompt.to_owned(),
            decision,
            evidence_id: None,
            raw_bytes: len,
            model_visible_bytes: len,
        }
    }

    pub fn applied(&self) -> bool {
        self.decision == ReducerDecision::Applied
    }

    pub fn saved_bytes(&self) -> usize {
        self.raw_bytes.saturating_sub(self.model_visible_bytes)
    }
}

fn emit_decision(
    raw_bytes: usize,
    model_visible_bytes: usize,
    decision: ReducerDecision,
    evidence_id: Option<&str>,
) {
    tracing::debug!(
        target: "cf_tools.tool_result_reducer",
        raw_bytes,
        model_visible_bytes,
        saved_bytes = raw_bytes.saturating_sub(model_visible_bytes),
        reducer_decision = decision.as_str(),
        evidence_id = evidence_id.unwrap_or(""),
        "tool_result_reducer decision"
    );
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Reduce a tool result if it qualifies. `legacy_prompt` is the exact text
/// [`ToolOutput::to_prompt_format`] produced, so a passthrough is byte-identical.
pub async fn reduce_tool_output(
    mode: ReducerMode,
    effective_tool_name: &str,
    output: &ToolOutput,
    legacy_prompt: &str,
    session_id: Option<&str>,
) -> ReductionOutcome {
    reduce_tool_output_with_store(
        mode,
        effective_tool_name,
        output,
        legacy_prompt,
        session_id,
        &EvidenceStore::from_env(),
    )
    .await
}

/// Store-injectable variant (tests, and any caller that owns an evidence root).
pub async fn reduce_tool_output_with_store(
    mode: ReducerMode,
    effective_tool_name: &str,
    output: &ToolOutput,
    legacy_prompt: &str,
    session_id: Option<&str>,
    store: &EvidenceStore,
) -> ReductionOutcome {
    if mode == ReducerMode::Off {
        return ReductionOutcome::passthrough(legacy_prompt, ReducerDecision::FlagOff);
    }
    if effective_tool_name != "grep" {
        return ReductionOutcome::passthrough(legacy_prompt, ReducerDecision::ToolNotGrep);
    }
    let ToolOutput::GrepSearch(grep) = output else {
        return ReductionOutcome::passthrough(legacy_prompt, ReducerDecision::OutputNotGrepSearch);
    };
    let raw_bytes = legacy_prompt.len();
    if raw_bytes <= MIN_REDUCE_BYTES {
        return ReductionOutcome::passthrough(legacy_prompt, ReducerDecision::OutputTooSmall);
    }
    if !grep.stderr.is_empty() || (grep.exit_code != 0 && grep.exit_code != 1) {
        return ReductionOutcome::passthrough(legacy_prompt, ReducerDecision::ErrorStatus);
    }

    let summary_data = extract_summary_data(grep);
    let sha256 = cf_file_utils::sha256_hex(&grep.stdout);
    let evidence_id = format!("{EVIDENCE_ID_PREFIX}{sha256}");
    let summary = build_summary(&summary_data, &evidence_id);
    let summary_bytes = summary.len();
    if !savings_sufficient(raw_bytes, summary_bytes) {
        return ReductionOutcome::passthrough(legacy_prompt, ReducerDecision::LowSavings);
    }

    // Archive before handing the summary to the model. A failed write is a
    // passthrough, never a tool failure.
    if let Err(error) = store
        .write(
            &grep.stdout,
            "grep",
            session_id,
            !summary_data.source_truncated,
        )
        .await
    {
        tracing::warn!(
            target: "cf_tools.tool_result_reducer",
            %error,
            "evidence archive failed; falling back to legacy prompt"
        );
        return ReductionOutcome::passthrough(legacy_prompt, ReducerDecision::EvidenceWriteFailed);
    }

    emit_decision(
        raw_bytes,
        summary_bytes,
        ReducerDecision::Applied,
        Some(&evidence_id),
    );
    ReductionOutcome {
        prompt_text: summary,
        decision: ReducerDecision::Applied,
        evidence_id: Some(evidence_id),
        raw_bytes,
        model_visible_bytes: summary_bytes,
    }
}

/// Savings gate: summary must be at most `100 - MIN_SAVINGS_PERCENT`% of raw.
fn savings_sufficient(raw_bytes: usize, summary_bytes: usize) -> bool {
    raw_bytes > 0 && summary_bytes * 100 <= raw_bytes * (100 - MIN_SAVINGS_PERCENT)
}

// ---------------------------------------------------------------------------
// Summary extraction
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrepSummaryData {
    /// Matches retained in the rendered tool output (not necessarily the total).
    pub match_count: usize,
    /// Parsed file count; `None` when the format cannot be inferred reliably.
    pub file_count: Option<usize>,
    pub top_files: Vec<(String, usize)>,
    pub first_lines: Vec<String>,
    /// `None` when the total match count is unknown (source already truncated).
    pub omitted_matches: Option<usize>,
    pub omitted_files: Option<usize>,
    /// True when the grep tool's own output was already truncated.
    pub source_truncated: bool,
}

/// Detect grep/upstream truncation markers (`Found at least N matching lines`,
/// `[N lines truncated]`, `showing first`, `output capped`, `results truncated`).
pub fn detect_source_truncation(stdout_text: &str) -> bool {
    const MARKERS: &[&str] = &[
        "lines truncated]",
        "[truncated:",
        "found at least ",
        "showing first ",
        "output capped",
        "results truncated",
    ];
    stdout_text.lines().any(|line| {
        let line = line.trim().to_ascii_lowercase();
        MARKERS.iter().any(|marker| line.contains(marker))
    })
}

/// Build the deterministic summary data from the structured grep output.
///
/// `file_matches` is populated by the grep tool in `content` mode; the
/// `count` / `files_with_matches` modes carry their counts in stdout instead.
pub fn extract_summary_data(grep: &GrepSearchOutput) -> GrepSummaryData {
    let stdout_text = String::from_utf8_lossy(&grep.stdout);
    let source_truncated = detect_source_truncation(&stdout_text);
    if !grep.file_matches.is_empty() {
        return summary_from_file_matches(grep, source_truncated);
    }
    summary_from_stdout(&stdout_text, grep.match_count, source_truncated)
}

/// Omitted counts are only knowable when the source output was complete.
fn omitted_counts(
    match_count: usize,
    shown_lines: usize,
    file_count: Option<usize>,
    top_files: usize,
    source_truncated: bool,
) -> (Option<usize>, Option<usize>) {
    if source_truncated {
        return (None, None);
    }
    (
        Some(match_count.saturating_sub(shown_lines)),
        file_count.map(|count| count.saturating_sub(top_files)),
    )
}

fn summary_from_file_matches(grep: &GrepSearchOutput, source_truncated: bool) -> GrepSummaryData {
    let mut files: Vec<(String, usize)> = grep
        .file_matches
        .iter()
        .map(|f| (f.path.clone(), f.matches.len()))
        .collect();
    let total_matches: usize = files.iter().map(|(_, c)| *c).sum();
    let match_count = grep.match_count.max(total_matches);
    let file_count = Some(files.len());

    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    files.truncate(MAX_TOP_FILES);

    let mut first_lines = Vec::new();
    'outer: for file in &grep.file_matches {
        for m in &file.matches {
            if first_lines.len() >= MAX_FIRST_MATCH_LINES {
                break 'outer;
            }
            first_lines.push(format!("{}:{}: {}", file.path, m.line_number, m.content));
        }
    }
    let (omitted_matches, omitted_files) = omitted_counts(
        match_count,
        first_lines.len(),
        file_count,
        files.len(),
        source_truncated,
    );

    GrepSummaryData {
        match_count,
        file_count,
        top_files: files,
        first_lines,
        omitted_matches,
        omitted_files,
        source_truncated,
    }
}

fn summary_from_stdout(
    stdout: &str,
    reported_match_count: usize,
    source_truncated: bool,
) -> GrepSummaryData {
    let lines = body_lines(stdout);
    // `content` mode falls back to printed match lines (`12:payload`). If we
    // see those, group by the file-heading lines instead of treating every
    // match line as its own file.
    if lines.iter().any(|line| is_numbered_match_line(line)) {
        return summary_from_content_lines(&lines, reported_match_count, source_truncated);
    }
    summary_from_file_count_lines(&lines, reported_match_count, source_truncated)
}

fn body_lines(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("<workspace_result")
                && *line != "</workspace_result>"
                && !line.starts_with("Found ")
                && !line.starts_with("... [")
        })
        .map(str::to_owned)
        .collect()
}

/// `rg --line-number` match/context lines: `<digits>[:_]`.
fn is_numbered_match_line(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    index > 0 && index < bytes.len() && (bytes[index] == b':' || bytes[index] == b'-')
}

fn summary_from_content_lines(
    lines: &[String],
    reported_match_count: usize,
    source_truncated: bool,
) -> GrepSummaryData {
    let mut files: Vec<(String, usize)> = Vec::new();
    let mut current: Option<usize> = None;
    let mut first_lines: Vec<String> = Vec::new();
    let mut numbered_total = 0usize;
    let mut orphan_matches = false;

    for line in lines {
        if is_numbered_match_line(line) {
            numbered_total += 1;
            if first_lines.len() < MAX_FIRST_MATCH_LINES {
                first_lines.push(line.clone());
            }
            match current {
                Some(index) => files[index].1 += 1,
                None => orphan_matches = true,
            }
        } else {
            files.push((line.clone(), 0));
            current = Some(files.len() - 1);
        }
    }

    let match_count = reported_match_count.max(numbered_total);
    // A match before any heading means the file boundary is unknown; report
    // `None` rather than inventing a per-line file count.
    let file_count = if orphan_matches {
        None
    } else {
        Some(files.len())
    };
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    files.truncate(MAX_TOP_FILES);
    let (omitted_matches, omitted_files) = omitted_counts(
        match_count,
        first_lines.len(),
        file_count,
        files.len(),
        source_truncated,
    );

    GrepSummaryData {
        match_count,
        file_count,
        top_files: files,
        first_lines,
        omitted_matches,
        omitted_files,
        source_truncated,
    }
}

fn summary_from_file_count_lines(
    lines: &[String],
    reported_match_count: usize,
    source_truncated: bool,
) -> GrepSummaryData {
    let mut entries: Vec<(String, usize)> = Vec::new();
    for line in lines {
        // `count` mode lines are `<path>:<count>`; `files_with_matches`
        // lines are bare paths.
        if let Some((path, tail)) = line.rsplit_once(':')
            && !path.is_empty()
            && let Ok(count) = tail.parse::<usize>()
        {
            entries.push((path.to_owned(), count));
        } else {
            entries.push((line.clone(), 1));
        }
    }

    let derived_matches: usize = entries.iter().map(|(_, c)| *c).sum();
    let match_count = reported_match_count.max(derived_matches);
    let file_count = Some(entries.len());
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    entries.truncate(MAX_TOP_FILES);

    let first_lines: Vec<String> = lines.iter().take(MAX_FIRST_MATCH_LINES).cloned().collect();
    let (omitted_matches, omitted_files) = omitted_counts(
        match_count,
        first_lines.len(),
        file_count,
        entries.len(),
        source_truncated,
    );

    GrepSummaryData {
        match_count,
        file_count,
        top_files: entries,
        first_lines,
        omitted_matches,
        omitted_files,
        source_truncated,
    }
}

/// Render the bounded summary with an explicit truncation marker.
pub fn build_summary(data: &GrepSummaryData, evidence_id: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let files_label = match data.file_count {
        Some(count) => format!("{count} files"),
        None => "an unknown number of files".to_string(),
    };
    let _ = writeln!(
        out,
        "[grep summary] retained {} matches in {}",
        data.match_count, files_label
    );
    if data.source_truncated {
        let _ = writeln!(
            out,
            "note: the source tool output was already truncated; the total match count is unknown"
        );
    }
    let _ = writeln!(out, "top files by matches:");
    if data.top_files.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for (index, (path, count)) in data.top_files.iter().enumerate() {
            let _ = writeln!(out, "  {}. {} ({})", index + 1, path, count);
        }
    }
    let _ = writeln!(out, "first {} matching lines:", data.first_lines.len());
    for line in &data.first_lines {
        let _ = writeln!(out, "  {line}");
    }
    let omitted_matches = data
        .omitted_matches
        .map(|count| count.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let omitted_files = data
        .omitted_files
        .map(|count| count.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let _ = writeln!(
        out,
        "[truncated: omitted {omitted_matches} matches and {omitted_files} files; evidence_id={} \
         (raw output archived locally; call read_evidence with this id to expand)]",
        evidence_id
    );
    out
}

// ---------------------------------------------------------------------------
// Evidence store
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvidenceMeta {
    pub evidence_id: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub raw_bytes: usize,
    pub line_count: usize,
    pub complete: bool,
    pub created_at: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidencePage {
    pub evidence_id: String,
    /// Strict UTF-8 window (never lossy); boundaries align to whole characters.
    pub content: String,
    pub shown: usize,
    pub total: usize,
    pub start: usize,
    pub end: usize,
    pub next_range: Option<[usize; 2]>,
    pub truncated: bool,
}

#[derive(Debug)]
pub enum EvidenceError {
    InvalidId(String),
    Range(String),
    InvalidUtf8(String),
    Io(io::Error),
}

impl std::fmt::Display for EvidenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId(msg) => write!(f, "invalid evidence id: {msg}"),
            Self::Range(msg) => write!(f, "invalid evidence range: {msg}"),
            Self::InvalidUtf8(msg) => write!(f, "invalid evidence encoding: {msg}"),
            Self::Io(err) => write!(f, "evidence io error: {err}"),
        }
    }
}

impl std::error::Error for EvidenceError {}

impl From<io::Error> for EvidenceError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Resolve the evidence directory root: `$QIDI_HOME` when set, else `~/.qidi`.
pub fn default_evidence_dir() -> PathBuf {
    let root = match std::env::var_os(QIDI_HOME_ENV) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => dirs::home_dir().unwrap_or_default().join(".qidi"),
    };
    root.join(EVIDENCE_REL_DIR)
}

#[derive(Debug, Clone)]
pub struct EvidenceStore {
    dir: PathBuf,
}

impl EvidenceStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn from_env() -> Self {
        Self::new(default_evidence_dir())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Archive `raw` + metadata sidecar (0600); `complete`=false if source was truncated.
    pub async fn write(
        &self,
        raw: &[u8],
        tool: &str,
        session_id: Option<&str>,
        complete: bool,
    ) -> io::Result<EvidenceMeta> {
        let dir = self.dir.clone();
        let raw = raw.to_vec();
        let tool = tool.to_owned();
        let session_id = session_id.map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            write_evidence_sync(&dir, &raw, &tool, session_id.as_deref(), complete)
        })
        .await
        .map_err(|err| io::Error::other(format!("evidence write task failed: {err}")))?
    }

    /// Read a bounded window of an archived blob. Never silently truncates:
    /// when part of the requested range is left unread, `truncated` is set and
    /// `next_range` carries the remaining `[start, end]`.
    pub async fn read(
        &self,
        evidence_id: &str,
        start: Option<usize>,
        end: Option<usize>,
        max_bytes: Option<usize>,
    ) -> Result<EvidencePage, EvidenceError> {
        let dir = self.dir.clone();
        let evidence_id = evidence_id.to_owned();
        tokio::task::spawn_blocking(move || {
            read_evidence_sync(&dir, &evidence_id, start, end, max_bytes)
        })
        .await
        .map_err(|err| {
            EvidenceError::Io(io::Error::other(format!(
                "evidence read task failed: {err}"
            )))
        })?
    }

    /// Run retention with the production limits (7 days / 256 MB).
    pub async fn cleanup(&self) -> io::Result<()> {
        self.cleanup_with_limits(
            Duration::from_secs(EVIDENCE_RETENTION_DAYS * 24 * 60 * 60),
            EVIDENCE_MAX_BYTES,
        )
        .await
    }

    /// Test/ops hook: run retention with explicit limits at `SystemTime::now()`.
    pub async fn cleanup_with_limits(&self, max_age: Duration, max_bytes: u64) -> io::Result<()> {
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || {
            cleanup_dir_at(&dir, SystemTime::now(), max_age, max_bytes, None)
        })
        .await
        .map_err(|err| io::Error::other(format!("evidence cleanup task failed: {err}")))?
    }
}

fn parse_evidence_hash(evidence_id: &str) -> Result<&str, EvidenceError> {
    let hash = evidence_id
        .strip_prefix(EVIDENCE_ID_PREFIX)
        .ok_or_else(|| {
            EvidenceError::InvalidId(format!(
                "{evidence_id:?} does not start with {EVIDENCE_ID_PREFIX:?}"
            ))
        })?;
    let valid = hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid {
        return Err(EvidenceError::InvalidId(format!(
            "{evidence_id:?} is not ev_<64 lowercase hex chars>"
        )));
    }
    Ok(hash)
}

fn write_evidence_sync(
    dir: &Path,
    raw: &[u8],
    tool: &str,
    session_id: Option<&str>,
    complete: bool,
) -> io::Result<EvidenceMeta> {
    std::fs::create_dir_all(dir)?;
    let sha256 = cf_file_utils::sha256_hex(raw);
    let evidence_id = format!("{EVIDENCE_ID_PREFIX}{sha256}");
    let blob_path = dir.join(format!("{sha256}.txt"));
    let meta_path = dir.join(format!("{sha256}.json"));

    std::fs::write(&blob_path, raw)?;
    set_private_mode(&blob_path)?;

    let meta = EvidenceMeta {
        evidence_id,
        tool: tool.to_owned(),
        session_id: session_id.map(str::to_owned),
        raw_bytes: raw.len(),
        line_count: count_lines(raw),
        complete,
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        sha256,
    };
    let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?;
    std::fs::write(&meta_path, meta_bytes)?;
    set_private_mode(&meta_path)?;

    // Best-effort retention; never let cleanup turn a successful archive into
    // a failure.
    let retention = Duration::from_secs(EVIDENCE_RETENTION_DAYS * 24 * 60 * 60);
    if let Err(err) = cleanup_dir_at(
        dir,
        SystemTime::now(),
        retention,
        EVIDENCE_MAX_BYTES,
        Some(&meta.sha256),
    ) {
        tracing::debug!(
            target: "cf_tools.tool_result_reducer",
            %err,
            "evidence retention cleanup failed (ignored)"
        );
    }
    Ok(meta)
}

fn count_lines(raw: &[u8]) -> usize {
    if raw.is_empty() {
        return 0;
    }
    let newlines = raw.iter().filter(|&&b| b == b'\n').count();
    if raw.ends_with(b"\n") {
        newlines
    } else {
        newlines + 1
    }
}

fn is_utf8_continuation(byte: u8) -> bool {
    byte & 0b1100_0000 == 0b1000_0000
}

/// Character boundary at or after `offset` (bounded probe; used for `next_range`).
fn snap_forward_to_boundary(path: &Path, offset: usize, total: usize) -> io::Result<usize> {
    if offset >= total {
        return Ok(total);
    }
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(offset as u64))?;
    let mut probes = [0u8; 4];
    let read = file.read(&mut probes)?;
    for index in 0..read {
        if !is_utf8_continuation(probes[index]) {
            return Ok((offset + index).min(total));
        }
    }
    Ok(total)
}

/// Read a UTF-8-safe byte window. `start` is advanced to the next character
/// boundary and `end` is retreated to the previous one, so `content` never
/// contains a partial multi-byte character and is never lossy-decoded.
fn read_evidence_sync(
    dir: &Path,
    evidence_id: &str,
    start: Option<usize>,
    end: Option<usize>,
    max_bytes: Option<usize>,
) -> Result<EvidencePage, EvidenceError> {
    let hash = parse_evidence_hash(evidence_id)?;
    let blob_path = dir.join(format!("{hash}.txt"));
    if !blob_path.is_file() {
        return Err(EvidenceError::InvalidId(format!(
            "{evidence_id:?} was not found in the evidence archive"
        )));
    }
    let total = usize::try_from(std::fs::metadata(&blob_path)?.len())
        .map_err(|_| EvidenceError::Range("evidence blob is too large to index".into()))?;
    let start = start.unwrap_or(0);
    if start > total {
        return Err(EvidenceError::Range(format!(
            "start {start} is past end of evidence ({total} bytes)"
        )));
    }
    let requested_end = end.unwrap_or(total).min(total);
    if requested_end < start {
        return Err(EvidenceError::Range(format!(
            "end {requested_end} is before start {start}"
        )));
    }
    let max_bytes = max_bytes.unwrap_or(READ_EVIDENCE_DEFAULT_BYTES);
    if max_bytes == 0 {
        return Err(EvidenceError::Range(
            "max_bytes must be greater than 0".into(),
        ));
    }
    let limit = max_bytes.min(READ_EVIDENCE_MAX_BYTES);

    // Read one byte past `provisional_end` so the end boundary can be classified.
    let provisional_end = requested_end.min(start.saturating_add(limit));
    let read_end = provisional_end.saturating_add(1).min(total);
    let mut buf = vec![0u8; read_end - start];
    if !buf.is_empty() {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(&blob_path)?;
        file.seek(SeekFrom::Start(start as u64))?;
        file.read_exact(&mut buf)?;
    }

    // Advance `start` past continuation bytes of a char that began earlier.
    let mut actual_start = start;
    while actual_start < provisional_end && is_utf8_continuation(buf[actual_start - start]) {
        actual_start += 1;
    }
    // Retreat `end` so the window never ends mid-character.
    let mut actual_end = provisional_end.max(actual_start);
    while actual_end > actual_start
        && actual_end < total
        && is_utf8_continuation(buf[actual_end - start])
    {
        actual_end -= 1;
    }

    if actual_end == actual_start && actual_start < requested_end {
        return Err(EvidenceError::Range(format!(
            "max_bytes {limit} cannot span a UTF-8 character at byte {actual_start}"
        )));
    }

    let slice = &buf[actual_start - start..actual_end - start];
    let content = std::str::from_utf8(slice)
        .map_err(|err| {
            EvidenceError::InvalidUtf8(format!(
                "evidence bytes [{actual_start}, {actual_end}) are not valid UTF-8: {err}"
            ))
        })?
        .to_owned();

    let truncated = actual_end < requested_end;
    let next_range = if truncated {
        let resume_end = snap_forward_to_boundary(&blob_path, requested_end, total)?;
        Some([actual_end, resume_end.max(actual_end)])
    } else {
        None
    };

    Ok(EvidencePage {
        evidence_id: evidence_id.to_owned(),
        content,
        shown: actual_end - actual_start,
        total,
        start: actual_start,
        end: actual_end,
        next_range,
        truncated,
    })
}

#[cfg(unix)]
fn set_private_mode(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_mode(_path: &Path) -> io::Result<()> {
    Ok(())
}

struct RetentionEntry {
    path: PathBuf,
    modified: SystemTime,
    size: u64,
}

/// Oldest-first retention: age cutoff first, then the byte cap. Removes the
/// metadata sidecar alongside every removed blob. `keep_sha256` protects the
/// blob that was just written from being evicted in the same pass.
fn cleanup_dir_at(
    dir: &Path,
    now: SystemTime,
    max_age: Duration,
    max_bytes: u64,
    keep_sha256: Option<&str>,
) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };

    let mut blobs: Vec<RetentionEntry> = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("txt") {
            continue;
        }
        if let Some(keep) = keep_sha256
            && path.file_stem().and_then(|s| s.to_str()) == Some(keep)
        {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        blobs.push(RetentionEntry {
            path,
            modified,
            size: metadata.len(),
        });
    }

    blobs.sort_by(|a, b| {
        a.modified
            .cmp(&b.modified)
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut kept: Vec<RetentionEntry> = Vec::new();
    for entry in blobs {
        let too_old = now
            .duration_since(entry.modified)
            .map(|age| age > max_age)
            .unwrap_or(true);
        if too_old {
            remove_blob_and_meta(&entry.path);
        } else {
            kept.push(entry);
        }
    }

    let mut total: u64 = kept.iter().map(|e| e.size).sum();
    for entry in &kept {
        if total <= max_bytes {
            break;
        }
        remove_blob_and_meta(&entry.path);
        total = total.saturating_sub(entry.size);
    }
    Ok(())
}

fn remove_blob_and_meta(blob: &Path) {
    let _ = std::fs::remove_file(blob);
    let _ = std::fs::remove_file(blob.with_extension("json"));
}

#[cfg(test)]
#[path = "tool_result_reducer_tests.rs"]
pub(crate) mod tests;
