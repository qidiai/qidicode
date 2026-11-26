use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::notification::types::ToolNotificationHandle;

// ============================================================================
// Error types
// ============================================================================

#[derive(thiserror::Error, Debug, Clone)]
pub enum ComputerError {
    #[error("IO Error: {0}")]
    IOError(String, Option<std::io::ErrorKind>),
    #[error("UnQuoted command")]
    CommandNotQuoted,
}

impl ComputerError {
    /// Create an IO error from a message string with no preserved error kind.
    pub fn io(msg: impl Into<String>) -> Self {
        Self::IOError(msg.into(), None)
    }

    pub fn io_with_kind(msg: impl Into<String>, kind: std::io::ErrorKind) -> Self {
        Self::IOError(msg.into(), Some(kind))
    }

    /// Returns the underlying `io::ErrorKind` or `None`
    pub fn io_error_kind(&self) -> Option<std::io::ErrorKind> {
        match self {
            Self::IOError(_, kind) => *kind,
            _ => None,
        }
    }
}

impl From<std::io::Error> for ComputerError {
    fn from(err: std::io::Error) -> Self {
        Self::IOError(err.to_string(), Some(err.kind()))
    }
}

// ============================================================================
// Terminal capture evidence types (E1-B1)
// ============================================================================

/// Completeness of the *captured stream* evidence (not of the retained file).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStatus {
    /// Stream still being captured (transient; a finalized receipt should
    /// normally carry `Complete`/`Incomplete`).
    Capturing,
    /// Every byte the actor observed was ingested and EOF was reached cleanly.
    Complete,
    /// Capture is missing bytes; `reason` is why.
    Incomplete { reason: CaptureIncompleteReason },
}

/// Why the captured stream is incomplete. This is distinct from
/// [`EvidenceIncompleteReason`], which covers retained-artifact evidence gaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureIncompleteReason {
    /// Drain-after-exit hit the bounded drain timeout (e.g. an orphan holds a pipe).
    DrainTimeout,
    /// A stdout/stderr pipe read returned an I/O error.
    ReadError,
    /// Foreground cancel path: the process was killed without draining.
    CancelledBeforeDrain,
    /// Timeout kill path: the first receipt is emitted before drain.
    TimeoutBeforeDrain,
    /// Auto-background / Ctrl+G: receipt emitted before drain, flush skipped.
    BackgroundedBeforeDrain,
    /// Any other reason.
    Unknown,
}

/// Why the *evidence bundle* (retained artifact, window caps, file access) is
/// incomplete. Kept separate from [`CaptureIncompleteReason`] so callers can
/// distinguish "we did not capture the stream" from "we captured it but the
/// retained evidence has gaps".
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceIncompleteReason {
    /// Flushing/sizing/reading the output file failed (error recorded, not swallowed).
    FileError,
    /// The retained output file was truncated at `MAX_RETAINED_OUTPUT_FILE_BYTES`;
    /// the omitted ranges are reported in `omitted_ranges`.
    RetainedTruncated,
    /// More error windows were found than the cap; lowest-priority windows were evicted.
    ErrorWindowLimit,
    /// No retained file hash could be computed (file missing/unreadable or flush skipped).
    RetainedFileMissing,
}

/// Which captured stream a window came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStream {
    Stdout,
    Stderr,
    /// Used only for tool summaries that deliberately merge streams.
    Merged,
}

/// Half-open byte range in the *merged captured stream* (actor observation
/// order), i.e. the same offset space as `capture_bytes`, `omitted_ranges`
/// and `error_windows` — NOT an offset into stdout or stderr alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaptureRange {
    pub start: u64,
    pub end: u64,
}

/// One extracted error window.
///
/// `start`/`end` are absolute offsets in the merged captured stream;
/// `stream` only labels which pipe produced the bytes. `window_sha256` is the
/// hash of the raw (possibly non-UTF-8) window bytes the extractor retained;
/// `preview` is a bounded lossy rendering of the same bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ErrorWindow {
    pub stream: CaptureStream,
    pub start: u64,
    pub end: u64,
    /// Rule identifier that fired (e.g. `"failed"`, `"panicked"`).
    pub rule: String,
    pub window_sha256: String,
    pub preview: String,
}

/// Evidence summary attached to a local terminal run result.
///
/// `capture_hash` covers every byte the actor ingested (the module itself),
/// `retained_file_hash` covers the *actual retained file content* (which may
/// have been truncated at 64 MiB). They are deliberately separate evidence
/// layers and must not be substituted for one another.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TerminalCaptureSummary {
    /// SHA-256 (lowercase hex) of all ingested captured bytes, when finalized.
    pub capture_hash: Option<String>,
    /// Total ingested captured bytes (== terminal `total_bytes`).
    pub capture_bytes: u64,
    pub capture_complete: bool,
    pub capture_incomplete_reason: Option<CaptureIncompleteReason>,
    /// SHA-256 (lowercase hex) of the actual retained output file content.
    pub retained_file_hash: Option<String>,
    /// Size of the retained output file as observed at flush time.
    pub retained_bytes: Option<u64>,
    pub evidence_incomplete: bool,
    pub evidence_incomplete_reasons: Vec<EvidenceIncompleteReason>,
    /// Ranges of captured bytes omitted from the retained file (truncation).
    pub omitted_ranges: Vec<CaptureRange>,
    pub error_windows: Vec<ErrorWindow>,
    pub error_windows_truncated: bool,
    /// Ordering guarantee for the merged stream. Currently always
    /// `"actor_observed"`: stdout/stderr are read per tick and concatenated in
    /// observation order; true cross-stream chronology is NOT claimed.
    pub stream_order: String,
}

/// Identifying metadata for a terminal receipt (E1-B2).
///
/// Separated from [`TerminalCaptureSummary`] so the model-visible receipt can
/// carry both the *what ran* facts (this struct) and the *what was captured*
/// evidence (the summary). Every field is filled from the actor's
/// `ProcessState` at result-build time; `command_hash` is SHA-256 of the actual
/// executed command (`ProcessState.command`), while the model-visible command
/// text continues to come from `BashOutput.command` / `display_command`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TerminalReceiptMetadata {
    /// Task id in the foreground range: `ProcessState.tool_call_id`.
    pub task_id: String,
    /// SHA-256 (lowercase hex) of the executed command string.
    pub command_hash: String,
    /// Working directory the command ran in.
    pub cwd: String,
    /// Unix epoch milliseconds of process start (0 when the platform clock is
    /// before the epoch).
    pub start_time_unix_ms: u64,
    /// Unix epoch milliseconds of process end, `None` while still running.
    pub end_time_unix_ms: Option<u64>,
    /// Session that owns the process, when known.
    pub owner_session_id: Option<String>,
    /// PID of the spawned shell, when the backend surfaces one.
    pub pid: Option<u32>,
    /// Actual retained output-file path string.
    pub output_file: String,
    /// Total bytes captured for this run.
    pub total_bytes: u64,
}

/// Structured model-visible receipt for a foreground terminal run (E1-B2).
///
/// Built by the receipt renderer from the capture summary + metadata and then
/// mirrored into both `BashOutput.output_for_prompt` and
/// `BashOutput.receipt.rendered`, so the prompt track and the
/// chat-completion-output track share a single compact source of truth.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TerminalReceipt {
    /// Capture evidence summary carried over verbatim from the run result.
    pub capture: TerminalCaptureSummary,
    /// Identifying metadata carried over verbatim from the run result.
    pub metadata: TerminalReceiptMetadata,
    /// The final rendered receipt text (≤ the renderer budget).
    pub rendered: String,
    /// `true` when the renderer had to suppress/compress error-window
    /// previews to fit the budget (the windows themselves are never removed).
    pub render_error_windows_truncated: bool,
}

// ============================================================================
// File system trait
// ============================================================================

#[async_trait::async_trait]
pub trait AsyncFileSystem: Send + Sync {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, ComputerError>;

    async fn write_file(&self, path: &Path, data: &[u8]) -> Result<(), ComputerError>;

    async fn delete_file(&self, path: &Path) -> Result<(), ComputerError>;
}

// ============================================================================
// Terminal types
// ============================================================================

pub struct TerminalRunRequest {
    pub command: String,
    pub working_directory: PathBuf,
    pub env: HashMap<String, String>,
    pub timeout: Duration,
    pub output_byte_limit: usize,
    /// File path to write output incrementally as it arrives.
    /// This ensures full output is always available even after in-memory buffer is truncated.
    /// For background tasks, this allows retrieval of output after the agent has moved on.
    pub output_file: PathBuf,

    /// Notification handle for streaming output chunks during execution.
    /// The backend sends `BashOutputChunk` notifications every ~100ms.
    /// Callers that don't need streaming pass `ToolNotificationHandle::noop()`
    /// — messages are silently dropped. No `Option` wrapper needed.
    pub notification_handle: ToolNotificationHandle,

    /// Tool call ID for correlating notifications with the tool invocation.
    /// Flows from `ToolContext::tool_call_id()` through the actor to
    /// `BashOutputChunk.base.tool_call_id`.
    pub tool_call_id: String,

    /// Original user command before isolation wrapping.
    ///
    /// When set, the terminal actor stores this on the `ProcessEntry` so
    /// `get_task()` returns it in `TaskSnapshot.display_command`. This
    /// ensures model-facing `get_task_output` shows the user's command
    /// instead of the `unshare`/mount wrapper.
    pub display_command: Option<String>,

    /// Auto-background on timeout instead of killing (default `false`).
    pub auto_background_on_timeout: bool,

    /// When [`Self::auto_background_on_timeout`] is true, maximum time the
    /// command may block the turn before being moved to the background (process
    /// keeps running). Independent of [`Self::timeout`].
    ///
    /// - `None` → use the terminal backend default (typically 15s).
    /// - `Some(Duration::MAX)` → no short budget; auto-bg only when `timeout` elapses.
    /// - `Some(d)` → auto-bg after `d` if still running.
    pub foreground_block_budget: Option<Duration>,

    /// Task kind for distinguishing monitor tasks from regular bash tasks.
    pub kind: TaskKind,

    /// Session that owns this process. Used to scope kill operations so
    /// `kill_all_background_tasks_by_owner` only targets the requesting
    /// session's processes — not the parent's or sibling's.
    pub owner_session_id: Option<String>,
}

/// Distinguishes different types of background tasks.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    /// Regular bash command.
    #[default]
    Bash,
    /// Monitor tool — streams stdout events with rate limiting.
    Monitor,
}

#[derive(Clone)]
pub struct TerminalRunResult {
    pub combined_output: String,
    pub exit_code: Option<i32>,
    pub truncated: bool,
    pub signal: Option<String>,
    pub timed_out: bool,
    /// Path to the output file where full output is stored.
    /// Use read_file tool to retrieve full output when truncated.
    pub output_file: PathBuf,
    /// Total bytes of output (before truncation).
    /// When truncated, combined_output contains the first and last portions up to output_byte_limit chars.
    pub total_bytes: usize,
    /// PID of the spawned shell process, when available. Set by the
    /// local terminal backend at spawn time. Useful for foreground
    /// commands that auto-background on timeout: the resulting
    /// `BackgroundTaskStarted` can carry the real PID instead of a
    /// placeholder. `None` for backends that cannot surface a local
    /// PID (e.g. ACP/remote terminals) or when the process exited
    /// before `child.id()` could be queried.
    pub pid: Option<u32>,
    /// Capture evidence summary (E1-B1). `Some` for the local terminal
    /// backend; `None` for backends that do not produce it.
    pub capture: Option<TerminalCaptureSummary>,
    /// Receipt identifying metadata (E1-B2). `Some` for the local terminal
    /// backend (foreground); `None` for backends that do not produce it.
    pub receipt_metadata: Option<TerminalReceiptMetadata>,
}

/// Returned by `TerminalBackend::run_background` — gives the caller the task_id
/// to use for subsequent queries via `get_task`, `kill_task`, `wait_for_completion`.
pub struct BackgroundHandle {
    pub task_id: String,
    pub output_file: PathBuf,
    /// PID of the spawned shell process, when available. `None` for
    /// backends that do not surface a local PID (e.g. ACP/remote
    /// gateways) or when the process exited before the PID could be
    /// captured.
    pub pid: Option<u32>,
}

/// Full snapshot of a task's state.
/// Used by both local and ACP backends.
#[derive(
    Debug, Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskSnapshot {
    pub task_id: String,
    /// The actual command that was executed (may be isolation-wrapped).
    pub command: String,
    /// The original user command before isolation wrapping.
    ///
    /// When set, model/user-facing output should prefer this over `command`
    /// to avoid exposing internal isolation mechanics (unshare/mount wrapper).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_command: Option<String>,
    pub cwd: String,
    pub start_time: std::time::SystemTime,
    pub end_time: Option<std::time::SystemTime>,
    pub output: String,
    pub output_file: PathBuf,
    pub truncated: bool,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub completed: bool,
    /// Task kind: bash (default) or monitor.
    #[serde(default)]
    pub kind: TaskKind,
    /// Whether a block-waiter (`block=true`) consumed this task's result.
    /// When set, the notification bridge skips auto-wake synthetic prompts
    /// because the blocking caller already received the result directly.
    #[serde(default)]
    pub block_waited: bool,
    /// Whether this task was explicitly killed via the `kill_command_or_subagent` tool.
    /// When set, auto-wake synthetic prompts are suppressed because the model
    /// already received the kill result via `KillTaskResult`.
    /// Also set during `kill_all_background_tasks` teardown (e.g. subagent
    /// cleanup), where auto-wake suppression is irrelevant since the session
    /// is shutting down.
    #[serde(default)]
    pub explicitly_killed: bool,

    /// Session that owns this task. Used for scoped kill operations so
    /// subagent teardown only kills the subagent's own tasks, not
    /// the parent's or sibling's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_session_id: Option<String>,
}

impl TaskSnapshot {
    /// Calculate duration in seconds.
    /// If task is still running, returns time since start.
    pub fn duration_secs(&self) -> f64 {
        let end = self.end_time.unwrap_or_else(std::time::SystemTime::now);
        end.duration_since(self.start_time)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    /// True iff the task has NOT yet completed — covers bash AND
    /// monitor task kinds (the `kind` field doesn't change this
    /// predicate; the runtime turn-end TodoGate counts both as
    /// backing work).
    pub fn is_outstanding(&self) -> bool {
        !self.completed
    }
}

/// Result of killing a terminal task.
///
/// Serialized over the wire in the `x.ai/task/kill` ext response
/// (`qidi-code::extensions::task::KillTaskResponse`) and deserialized
/// by clients (qidi-code), so it derives both serde directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KillOutcome {
    Killed,
    AlreadyExited,
    NotFound,
}

// ============================================================================
// TerminalBackend trait
// ============================================================================

/// The single abstraction over terminal execution backends.
///
/// Implemented by:
/// - `LocalTerminalBackend` (in qidi-code, spawns processes)
/// - `AcpTerminalBackend` (in qidi-code, calls ACP protocol)
#[async_trait::async_trait]
pub trait TerminalBackend: Send + Sync {
    /// Run a command. Blocks until completion or timeout.
    async fn run(&self, request: TerminalRunRequest) -> Result<TerminalRunResult, ComputerError>;

    /// Start a command in the background. Returns immediately with a handle ID.
    /// The process continues running; use get_task/kill_task/wait_for_completion to manage it.
    async fn run_background(
        &self,
        request: TerminalRunRequest,
    ) -> Result<BackgroundHandle, ComputerError>;

    /// Get current snapshot of a background task.
    async fn get_task(&self, task_id: &str) -> Option<TaskSnapshot>;

    /// Kill a background task.
    async fn kill_task(&self, task_id: &str) -> KillOutcome;

    /// Kill all running foreground processes.
    async fn kill_foreground_commands(&self) {}

    /// Kill all running foreground processes owned by a specific session.
    /// Used on a shared terminal backend so a subagent's cancel doesn't
    /// kill the parent's foreground commands.
    async fn kill_foreground_commands_by_owner(&self, _owner_session_id: &str) {}

    /// Kill all running background tasks.
    /// Used during subagent teardown to clean up orphaned processes.
    async fn kill_all_background_tasks(&self) {}

    /// Kill all running background tasks owned by a specific session.
    /// Used during subagent teardown on a shared terminal backend so
    /// only the subagent's own tasks are killed — not the parent's.
    async fn kill_all_background_tasks_by_owner(&self, _owner_session_id: &str) {}

    /// Fire-and-forget prewarm of the persistent login shell; default no-op for
    /// backends without one (ACP/remote, non-persistent).
    async fn warm_persistent_shell(&self, _cwd: &std::path::Path) {}

    /// Reparent notification handles for all tasks owned by `old_owner_session_id`.
    /// Swaps the dead child session's notification handle with the parent's
    /// live handle so events from surviving processes route correctly.
    /// Also re-spawns monitor pipelines on the caller's runtime so monitor
    /// events continue streaming to the parent.
    ///
    /// `backend_weak` is a [`Weak`](std::sync::Weak) to *this* backend (anchored
    /// by the parent session's `Arc`); it drives re-spawned monitor pipelines
    /// without keeping the backend alive. See `run_monitor_pipeline`.
    async fn reparent_notifications(
        &self,
        _old_owner_session_id: &str,
        _new_owner_session_id: &str,
        _new_handle: crate::notification::types::ToolNotificationHandle,
        _backend_weak: std::sync::Weak<dyn TerminalBackend>,
    ) {
    }

    /// Move a foreground command to background by tool_call_id.
    /// The process keeps running but the foreground waiter is unblocked.
    /// Returns `true` if a matching foreground process was found.
    async fn background_foreground_command(&self, _tool_call_id: &str) -> bool {
        false
    }

    /// Wait for a background task to complete, with optional timeout.
    async fn wait_for_completion(
        &self,
        task_id: &str,
        timeout: Option<Duration>,
    ) -> Option<TaskSnapshot>;

    /// List all known background tasks (running and completed).
    /// Used for context compaction to include task state in summaries.
    async fn list_tasks(&self) -> Vec<TaskSnapshot>;

    /// Return the persistent shell's current working directory, if persistent
    /// shell state is enabled. Returns `None` when persistence is off or the
    /// backend doesn't support it (e.g. ACP/remote).
    async fn get_shell_cwd(&self) -> Option<std::path::PathBuf> {
        None
    }
}

// ============================================================================
// Computer struct
// ============================================================================

/// Contains the computer struct which provides access to both the terminal and the fs
pub struct Computer {
    pub terminal: Arc<dyn TerminalBackend>,
    pub file_system: Arc<dyn AsyncFileSystem>,
}

impl Computer {
    pub fn new(terminal: Arc<dyn TerminalBackend>, file_system: Arc<dyn AsyncFileSystem>) -> Self {
        Self {
            terminal,
            file_system,
        }
    }
}

// ============================================================================
// Browser backend (third `computer` family member, after fs + terminal).
// ============================================================================

/// One interactive element listed by [`BrowserBackend::snapshot`].
///
/// `ref_id` is a short-lived handle: the backend keeps the last snapshot's
/// mapping so a follow-up click/type can address elements by ref instead of
/// hand-written CSS selectors.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BrowserElementRef {
    /// Numeric handle from the most recent snapshot (usable as a selector).
    pub ref_id: u32,
    /// Lowercased tag name, e.g. `a`, `button`, `input`.
    pub tag: String,
    /// Coarse role: `link` / `button` / `textbox` / `select` / `clickable`.
    pub role: String,
    /// Trimmed visible text (or value/label) for the element.
    pub text: String,
    /// CSS selector addressing this element.
    pub css_path: String,
}

/// Request to load a URL in the browser page.
#[derive(Debug, Clone)]
pub struct BrowserNavigateRequest {
    pub url: String,
    /// Extra settle time (ms) after `load` before returning (cap 10s).
    pub wait_ms: Option<u64>,
}

/// Result of a successful navigation.
#[derive(Debug, Clone)]
pub struct BrowserNavigateResult {
    pub final_url: String,
    pub title: String,
}

/// Full page observation: URL, title, markdown content, interactive refs.
#[derive(Debug, Clone)]
pub struct BrowserSnapshotResult {
    pub url: String,
    pub title: String,
    pub markdown: String,
    pub refs: Vec<BrowserElementRef>,
}

/// Address an element by snapshot ref (plain number) or CSS selector.
#[derive(Debug, Clone)]
pub struct BrowserClickRequest {
    pub selector: String,
}

/// Type text into an element, optionally clearing first and submitting after.
#[derive(Debug, Clone)]
pub struct BrowserTypeRequest {
    pub selector: String,
    pub text: String,
    /// Press Enter after typing (submit forms / trigger searches).
    pub submit: bool,
    /// Clear the field before typing.
    pub clear: bool,
}

/// Read the whole page (`None`) or a single element's inner text (`Some`).
#[derive(Debug, Clone)]
pub struct BrowserReadRequest {
    pub selector: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BrowserReadResult {
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct BrowserActionResult {
    pub detail: String,
}

/// Browser automation backend abstraction, mirroring [`TerminalBackend`]:
/// local drives a Chromium-family process over CDP; remote variants would
/// proxy through the computer hub.
#[async_trait::async_trait]
pub trait BrowserBackend: Send + Sync {
    async fn navigate(
        &self,
        request: BrowserNavigateRequest,
    ) -> Result<BrowserNavigateResult, ComputerError>;

    async fn snapshot(&self) -> Result<BrowserSnapshotResult, ComputerError>;

    async fn click(
        &self,
        request: BrowserClickRequest,
    ) -> Result<BrowserActionResult, ComputerError>;

    async fn r#type(
        &self,
        request: BrowserTypeRequest,
    ) -> Result<BrowserActionResult, ComputerError>;

    async fn read(
        &self,
        request: BrowserReadRequest,
    ) -> Result<BrowserReadResult, ComputerError>;
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_error_kind_preserved_through_from() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        let ce = ComputerError::from(io_err);
        assert_eq!(ce.io_error_kind(), Some(std::io::ErrorKind::NotFound));
    }

    #[test]
    fn io_error_kind_is_a_directory() {
        let io_err = std::io::Error::new(std::io::ErrorKind::IsADirectory, "it's a dir");
        let ce = ComputerError::from(io_err);
        assert_eq!(ce.io_error_kind(), Some(std::io::ErrorKind::IsADirectory));
    }

    #[test]
    fn io_error_kind_none_for_string_constructor() {
        let ce = ComputerError::io("something broke");
        assert_eq!(ce.io_error_kind(), None);
    }

    #[test]
    fn io_error_kind_none_for_non_io_variant() {
        let ce = ComputerError::CommandNotQuoted;
        assert_eq!(ce.io_error_kind(), None);
    }

    #[test]
    fn io_with_kind_preserves_not_found() {
        let ce = ComputerError::io_with_kind("Resource not found", std::io::ErrorKind::NotFound);
        assert_eq!(ce.io_error_kind(), Some(std::io::ErrorKind::NotFound));
    }

    #[test]
    fn io_with_kind_preserves_permission_denied() {
        let ce = ComputerError::io_with_kind("access denied", std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            ce.io_error_kind(),
            Some(std::io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn io_with_kind_matches_local_fs_dispatch_for_not_found() {
        // Simulate what LocalFs produces for a missing file
        let local_err = ComputerError::from(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No such file or directory (os error 2)",
        ));
        // Simulate what AcpFsAdapter now produces for RESOURCE_NOT_FOUND
        let acp_err =
            ComputerError::io_with_kind("Resource not found", std::io::ErrorKind::NotFound);

        // Both must produce the same io_error_kind so read_file dispatches
        // to FileNotFound("Error: {path} does not exist.") in both cases.
        assert_eq!(local_err.io_error_kind(), acp_err.io_error_kind());
    }
}
