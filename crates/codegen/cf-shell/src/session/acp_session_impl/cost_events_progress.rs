//! Verified round-progress events (`harness.task.progress`) derived from real
//! tool results — never from the model's self-report.
//!
//! Child module of [`super`] (`cost_events`): it reuses the shared vocabulary
//! ([`CostOutcome`], `next_sequence`, `interaction_round_id`) and its entry
//! point plus [`ProgressTracker`] are re-exported by the parent, so callers
//! keep addressing them as `cost_events::emit_verified_progress` /
//! `cost_events::ProgressTracker`.
//!
//! Scope: one signal per *new* successful tool receipt inside an interaction
//! round. The classification is deliberately evidence-based — a verification
//! command's exit code, a write tool's success, or a receipt hash never seen
//! for this session — because a model narrating "tests pass" without running
//! anything must not register progress.
//!
//! Privacy: the event carries ids, the closed kind vocabulary, the outcome
//! and a sha256 evidence hash only. No command, path, argument, content or
//! receipt text is stored (the tracker keeps the hash, not the bytes) or
//! logged.

use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

use cf_tools::types::output::{ToolOutput, ToolRunResult};

/// Unified-log message key for the verified-progress event.
pub(super) const PROGRESS_EVENT: &str = "harness.task.progress";
/// Ctx discriminator: this event reports verified round progress, not cost.
/// The name is closed to the same vocabulary entry as the message key, so
/// `msg` and the ctx `event` field agree and the pair parses under the cf-log
/// event-name contract.
pub(super) const PROGRESS_EVENT_KIND: &str = "harness.task.progress";
/// Upper bound on remembered `(session_id, evidence_hash)` pairs. At capacity
/// the set is cleared rather than grown without bound (see
/// [`ProgressTracker::insert_if_new`]).
const PROGRESS_CAPACITY: usize = 8192;

/// Closed classification of one successful tool receipt. A new kind of
/// progress must add a variant here (with its `verification_level`) instead
/// of passing free-form strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ProgressKind {
    /// A verification command (`cargo test`/`cargo check`, `pytest`,
    /// `npm`/`pnpm`/`yarn test`, `go test`, `dotnet test`, `mvn test`,
    /// `gradle test`) ran and exited 0.
    VerificationPassed,
    /// A write-class tool (`search_replace` / `write_file` / `apply_patch` /
    /// `edit` / `create_file` / …) succeeded. Success is the tool's own
    /// report — the classifier does not assert the workspace changed on disk.
    ArtifactWrite,
    /// Any other successful tool receipt.
    NovelReceipt,
}

impl ProgressKind {
    pub(in super::super) const fn as_str(self) -> &'static str {
        match self {
            Self::VerificationPassed => "verification_passed",
            Self::ArtifactWrite => "artifact_write",
            Self::NovelReceipt => "novel_receipt",
        }
    }

    /// How strongly the receipt itself evidences progress: the command's own
    /// exit code, the write tool's success, or merely a fresh receipt.
    pub(in super::super) const fn verification_level(self) -> &'static str {
        match self {
            Self::VerificationPassed => "command_exit",
            Self::ArtifactWrite => "tool_success",
            Self::NovelReceipt => "tool_receipt",
        }
    }
}

/// Closed whitelist of write-class tool names across the harnesses this shell
/// drives (`qidi_build`, `qidi_build_hashline`, codex, opencode). An unknown
/// tool name falls through to [`ProgressKind::NovelReceipt`] — the whitelist
/// is conservative on purpose: over-claiming artifact writes would dilute the
/// signal.
const ARTIFACT_WRITE_TOOLS: &[&str] = &[
    "search_replace",
    "write",
    "write_file",
    "create_file",
    "edit",
    "apply_patch",
    "hashline_edit",
];

/// Classify one successful tool receipt. Pure — it reads the tool name and
/// the typed output only, never the model's narration of what happened.
pub(super) fn classify_progress(tool_name: &str, output: &ToolOutput) -> ProgressKind {
    if is_verification_run(output) {
        ProgressKind::VerificationPassed
    } else if ARTIFACT_WRITE_TOOLS.contains(&tool_name) {
        ProgressKind::ArtifactWrite
    } else {
        ProgressKind::NovelReceipt
    }
}

/// A bash receipt is verification evidence only when the command's tail was
/// a verification command *and* it exited 0. `ToolOutput::is_error()` already
/// maps `exit_code != 0` to an error (so non-zero runs never reach the
/// emitter), but the classifier stays correct on its own so a failing run can
/// never be classified as a pass.
fn is_verification_run(output: &ToolOutput) -> bool {
    match output {
        ToolOutput::Bash(bash) => bash.exit_code == 0 && is_verification_command(&bash.command),
        _ => false,
    }
}

/// Leading tokens that may wrap the real command (`FOO=bar sudo cargo test`).
const COMMAND_LAUNCHERS: &[&str] = &["sudo", "env", "time", "command", "exec", "nohup", "nice"];

/// Tokens after which a `pytest` invocation counts (`python -m pytest`,
/// `poetry run pytest`, `uv run pytest`).
const PYTEST_RUNNERS: &[&str] = &["-m", "run", "x", "exec"];

/// Whether `command` runs a verification suite: `cargo test`/`cargo check`,
/// `pytest`, `npm`/`pnpm`/`yarn test`, `go test`, `dotnet test`, `mvn test`,
/// `gradle test`.
///
/// Heuristic by design, and only ever paired with a passing exit code — the
/// command text alone is never trusted as a claim.
///
/// Tail-only semantics: shell control operators (`&&`, `||`, `|`, `;`,
/// newlines) split the line and **only the last segment decides**. The exit
/// code of a chain or pipeline belongs to its last command, so
/// `cd x && cargo test` counts (its tail is the suite) while
/// `cargo test | tail -20`, `cargo test || true` and `cargo test; echo done`
/// do not — their tails (`tail`, `true`, `echo`) exit 0 even when the suite
/// failed. A trailing operator leaves an empty tail (`cargo test &`,
/// `cargo test |`), which never counts either. Trailing whitespace and
/// newlines are inert and trimmed before the split.
fn is_verification_command(command: &str) -> bool {
    command
        .trim_end()
        .split(['&', '|', ';', '\n', '\r'])
        .last()
        .is_some_and(segment_runs_verification)
}

/// One split segment of a command line — the tail, as far as
/// [`is_verification_command`] is concerned.
fn segment_runs_verification(segment: &str) -> bool {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    // Strip `FOO=bar` environment assignments and launcher prefixes so the
    // real command name lands at index 0.
    let start = tokens
        .iter()
        .position(|token| !(is_env_assignment(token) || COMMAND_LAUNCHERS.contains(token)))
        .unwrap_or(tokens.len());
    let tokens = &tokens[start..];
    let Some(head) = tokens.first() else {
        return false;
    };
    match command_basename(head) {
        // `cargo test` / `cargo check`, with any flags or `-p <crate>`.
        "cargo" => tokens[1..].iter().any(|t| matches!(*t, "test" | "check")),
        "go" | "dotnet" | "npm" | "pnpm" | "yarn" | "mvn" | "gradle" | "gradlew" => {
            tokens[1..].iter().any(|t| *t == "test")
        }
        "pytest" | "py.test" => true,
        // `python -m pytest`, `poetry run pytest`, `uv run pytest`, …
        _ => tokens.windows(2).any(|pair| {
            PYTEST_RUNNERS.contains(&pair[0]) && matches!(pair[1], "pytest" | "py.test")
        }),
    }
}

/// Last path segment of a command token (`./gradlew` → `gradlew`).
fn command_basename(token: &str) -> &str {
    token.rsplit(['/', '\\']).next().unwrap_or(token)
}

/// `FOO=bar` / `FOO=` — a bare `=` is not an assignment.
fn is_env_assignment(token: &str) -> bool {
    match token.split_once('=') {
        Some((name, _)) => {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

/// sha256 over length-prefixed `tool_name`, `raw_arguments` and receipt.
///
/// Each field is framed as `u64::to_le_bytes(len) || bytes` before hashing,
/// so no two different field splits can produce the same digest:
/// `("ab", "c")` and `("a", "bc")` are different evidence, not a
/// concatenation artifact.
///
/// The hash is the only artifact the tracker and the event ever keep: the
/// command, the arguments and the receipt text stay out of the dedupe memory
/// and out of the log. Same tool + same arguments + same receipt ⇒ same hash
/// ⇒ not new progress.
pub(super) fn evidence_hash(tool_name: &str, raw_arguments: &str, receipt: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hash_length_prefixed(&mut hasher, tool_name.as_bytes());
    hash_length_prefixed(&mut hasher, raw_arguments.as_bytes());
    hash_length_prefixed(&mut hasher, receipt);
    format!("{:x}", hasher.finalize())
}

/// Frame one field into `hasher` as `u64::to_le_bytes(len) || bytes`.
fn hash_length_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// Bounded, session-scoped dedupe memory for progress evidence.
///
/// The key is `(session_id, evidence_hash)`: the same tool, arguments and
/// receipt inside one session is one fact and must not register progress
/// twice, while two sessions never dedupe against each other.
pub(crate) struct ProgressTracker {
    seen: parking_lot::Mutex<HashSet<(String, String)>>,
    /// How many times the set hit [`PROGRESS_CAPACITY`] and was cleared.
    /// Fail-closed observability: a rising count means the session is
    /// re-emitting evidence the tracker no longer remembers.
    capacity_clears: std::sync::atomic::AtomicU64,
}

impl ProgressTracker {
    pub(crate) fn new() -> Self {
        Self {
            seen: parking_lot::Mutex::new(HashSet::new()),
            capacity_clears: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Record `(session_id, evidence_hash)`; `true` when this exact evidence
    /// has never been seen for the session — i.e. it is new progress.
    ///
    /// At capacity the whole set is cleared instead of growing without bound:
    /// the tracker degrades toward duplicate signals (a repeated receipt may
    /// be counted as progress again) but never toward unbounded memory.
    pub(crate) fn insert_if_new(&self, session_id: &str, evidence_hash: &str) -> bool {
        let key = (session_id.to_owned(), evidence_hash.to_owned());
        let mut seen = self.seen.lock();
        if seen.len() >= PROGRESS_CAPACITY && !seen.contains(&key) {
            seen.clear();
            self.capacity_clears
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tracing::warn!(
                capacity = PROGRESS_CAPACITY,
                "progress tracker at capacity: clearing seen-evidence set"
            );
        }
        seen.insert(key)
    }

    /// Remembered pair count — observability and tests only.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.seen.lock().len()
    }

    /// How many times capacity forced a clear — observability and tests only.
    #[cfg(test)]
    pub(super) fn capacity_clears(&self) -> u64 {
        self.capacity_clears
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Default for ProgressTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Build one `harness.task.progress` ctx payload.
///
/// The ctx mirrors the cf-log evidence contract: the envelope fields
/// (`event`, `schema_version`, `event_id`, the ids, `sequence`, `phase`,
/// `outcome`) plus the progress-specific `progress_kind` /
/// `verification_level` / `evidence_hash` payload keys.
///
/// `None` — the caller must skip, never synthesize — when the task id, the
/// interaction round, the parent model request or a tool identity is missing
/// or empty: a progress signal that cannot name its round is attributable to
/// no turn and would corrupt the ledger rather than enrich it.
#[allow(clippy::too_many_arguments)]
pub(super) fn progress_event(
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    kind: ProgressKind,
    evidence_hash: &str,
    sequence: u64,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> Option<serde_json::Value> {
    let task_id = task_id?;
    let interaction_round_id = interaction_round_id?;
    let parent_request_id = parent_request_id?;
    if tool_call_id.is_empty() || tool_name.is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "event": PROGRESS_EVENT_KIND,
        "schema_version": 1,
        "event_id": format!("progress:{tool_call_id}:{}:{sequence}", kind.as_str()),
        "session_id": session_id,
        "task_id": task_id,
        "tool_call_id": tool_call_id,
        "tool_name": tool_name,
        "interaction_round_id": interaction_round_id,
        "parent_request_id": parent_request_id,
        "sequence": sequence,
        "phase": "progress",
        "progress_kind": kind.as_str(),
        "verification_level": kind.verification_level(),
        "evidence_hash": evidence_hash,
        "outcome": CostOutcome::Ok.as_str(),
    }))
}

/// Shared attribution guard for progress events: without the task id, the
/// interaction round and the parent model request there is no turn to
/// attribute the signal to, so it is skipped with a warning instead of being
/// logged with null association fields.
#[allow(clippy::too_many_arguments)]
fn progress_attribution_present(
    session_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    task_id: Option<&str>,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
) -> bool {
    let missing_task_id = task_id.is_none();
    let missing_round = interaction_round_id.is_none();
    let missing_parent = parent_request_id.is_none();
    let empty_tool_ids = tool_call_id.is_empty() || tool_name.is_empty();
    if missing_task_id || missing_round || missing_parent || empty_tool_ids {
        tracing::warn!(
            session_id,
            tool_call_id,
            tool_name,
            missing_task_id,
            missing_interaction_round_id = missing_round,
            missing_parent_request_id = missing_parent,
            empty_tool_ids,
            "skipping verified progress: a progress event requires the task id, \
             interaction_round_id and parent_request_id"
        );
        return false;
    }
    true
}

/// Emit one verified-progress signal for a successful tool receipt.
///
/// Fail-closed on every axis that cannot be proven from the real tool result:
/// a missing task/round/parent context skips the signal, a receipt already
/// remembered for this session is not new progress, and error / cancelled /
/// timeout results never reach here (the caller gates on `Ok` +
/// `!output.is_error()`).
///
/// `aggregator` is this actor's in-memory [`SessionCostAggregator`], fed only
/// when a signal is actually emitted — the dedupe decision above is part of
/// "emitted", so a repeated receipt never inflates the progress histogram.
///
/// Returns `true` when an event was emitted.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn emit_verified_progress(
    tracker: &ProgressTracker,
    session_id: &str,
    task_id: Option<&str>,
    tool_call_id: &str,
    tool_name: &str,
    raw_arguments: &str,
    tool_result: &ToolRunResult,
    interaction_round_id: Option<&str>,
    parent_request_id: Option<&str>,
    aggregator: &super::SessionCostAggregator,
) -> bool {
    if !progress_attribution_present(
        session_id,
        tool_call_id,
        tool_name,
        task_id,
        interaction_round_id,
        parent_request_id,
    ) {
        return false;
    }
    let receipt = tool_result.prompt_text.as_bytes();
    let hash = evidence_hash(tool_name, raw_arguments, receipt);
    let kind = classify_progress(tool_name, &tool_result.output);
    let sequence = next_sequence();
    let Some(event) = progress_event(
        session_id,
        task_id,
        tool_call_id,
        tool_name,
        kind,
        &hash,
        sequence,
        interaction_round_id,
        parent_request_id,
    ) else {
        tracing::warn!(
            session_id,
            tool_call_id,
            tool_name,
            "skipping verified progress: event could not be built"
        );
        return false;
    };
    // Dedupe only once an event is actually about to be emitted, so a
    // skipped signal never burns its evidence key.
    if !tracker.insert_if_new(session_id, &hash) {
        return false;
    }
    aggregator.record_progress(kind, sequence);
    cf_telemetry::unified_log::info(PROGRESS_EVENT, Some(session_id), Some(event));
    true
}

#[cfg(test)]
#[path = "cost_events_progress_tests.rs"]
mod tests;
