use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use agent_client_protocol as acp;
use futures::future::{self, Either};
use tokio::fs::OpenOptions;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::terminal::runner::{
    AsyncTerminalRunner, TerminalError, TerminalRunRequest, TerminalRunResult,
};
use crate::terminal::{TerminalInfo, TerminalStatus};
use cf_tools::types::output::{BashOutput, ToolOutput};

const DEFAULT_NOTIFICATION_INTERVAL_MS: u64 = 100;
const READ_BUFFER_SIZE: usize = 8192;

/// Upper bound on how long terminal teardown waits for a SIGKILL'd child to be
/// reaped.
///
/// `child.wait()` after `start_kill()` normally resolves in milliseconds, but a
/// process wedged in an uninterruptible kernel syscall (stuck network/disk I/O —
/// e.g. a hung `git clone` / `npm install`) only leaves the kernel, and thus
/// only becomes reapable, when that syscall returns, which can be many seconds
/// or effectively never. An unbounded wait is dangerous because terminal
/// teardown runs on the session actor's cancel path, and on the leader every
/// session shares one `LocalSet` thread — see `kill_and_release_all_for_session`
/// (which now reaps in a *detached* task to keep cancellation instant) and the
/// inline `kill_terminal` / `release_terminal` paths. Bounding the wait stops a
/// wedged child from making the reaper linger; the process is already SIGKILL'd
/// (and `KillOnDrop` is armed), so the OS / tokio reaper still tears it down
/// after we stop waiting. Mirrors the bound the `qidi-code` local terminal
/// backend already applies to the same call.
const KILL_REAP_TIMEOUT: Duration = Duration::from_secs(2);

fn notification_interval() -> Duration {
    std::env::var("QIDI_TERMINAL_NOTIFICATION_INTERVAL_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_millis(DEFAULT_NOTIFICATION_INTERVAL_MS))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitStatus {
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OutputSnapshot {
    pub output: String,
    pub truncated: bool,
    pub exit_status: Option<ExitStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillOutcome {
    Killed,
    AlreadyExited,
}

/// Sends ACP session notifications to the connected client.
///
/// **Important**: Implementations **must not** block for extended periods.
/// The terminal streaming loop calls [`SessionNotificationSender::session_notification`]
/// inside a `tokio::select!` branch.  If the call blocks, the loop stalls and
/// the command timeout cannot fire until the next iteration.  The default
/// Blackbox implementation (`AcpAgentGatewaySender`) uses fire-and-forget
/// delivery to satisfy this contract — see `gateway.rs`.
#[async_trait::async_trait]
pub trait SessionNotificationSender: Send + Sync {
    async fn session_notification(
        &self,
        notification: acp::SessionNotification,
    ) -> Result<(), acp::Error>;
}

#[async_trait::async_trait]
impl SessionNotificationSender for cf_acp_lib::AcpAgentGatewaySender {
    async fn session_notification(
        &self,
        notification: acp::SessionNotification,
    ) -> Result<(), acp::Error> {
        self.send(notification).await
    }
}

/// A wrapper around a [`SessionNotificationSender`] that respects the
/// `gateway_enabled` gate. When the gate is closed (e.g., for agent-initiated
/// fork sessions before `session/load`), notifications are silently dropped.
/// This prevents tool/bash output from leaking to the client before replay.
pub struct GatedNotifier {
    inner: Arc<dyn SessionNotificationSender>,
    gateway_enabled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl GatedNotifier {
    pub fn new(
        inner: Arc<dyn SessionNotificationSender>,
        gateway_enabled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self {
            inner,
            gateway_enabled,
        }
    }
}

#[async_trait::async_trait]
impl SessionNotificationSender for GatedNotifier {
    async fn session_notification(
        &self,
        notification: acp::SessionNotification,
    ) -> Result<(), acp::Error> {
        if self
            .gateway_enabled
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            self.inner.session_notification(notification).await
        } else {
            Ok(())
        }
    }
}

type ChildHandle = Arc<Mutex<Box<dyn process_wrap::tokio::ChildWrapper>>>;

#[derive(Debug, Default)]
struct OutputState {
    output: Vec<u8>,
    truncated: bool,
    exit_status: Option<ExitStatus>,
    /// Whether the terminal has been backgrounded (agent should continue without waiting)
    backgrounded: bool,
}

struct TerminalEntry {
    child: ChildHandle,
    output_state: Arc<Mutex<OutputState>>,
    exit_notify: Arc<tokio::sync::Notify>,
    cwd: String,
    created_at: u64,
}

type TerminalKey = (String, String);
type TerminalMap = HashMap<TerminalKey, Arc<TerminalEntry>>;

static TERMINAL_REGISTRY: OnceLock<Mutex<TerminalMap>> = OnceLock::new();

fn registry() -> &'static Mutex<TerminalMap> {
    TERMINAL_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn get_entry(session_id: &str, terminal_id: &str) -> Option<Arc<TerminalEntry>> {
    let key = (session_id.to_string(), terminal_id.to_string());
    registry().lock().await.get(&key).cloned()
}

pub async fn find_terminal_session_id(terminal_id: &str) -> Option<String> {
    let reg = registry().lock().await;
    reg.keys()
        .find(|(_, id)| id == terminal_id)
        .map(|(session_id, _)| session_id.clone())
}

async fn register_entry(session_id: &str, terminal_id: &str, entry: Arc<TerminalEntry>) {
    let key = (session_id.to_string(), terminal_id.to_string());
    registry().lock().await.insert(key, entry);
}

async fn deregister_entry(session_id: &str, terminal_id: &str) -> Option<Arc<TerminalEntry>> {
    let key = (session_id.to_string(), terminal_id.to_string());
    registry().lock().await.remove(&key)
}

/// Atomically drain all non-backgrounded terminals for a session, killing their
/// child processes and removing them from the registry.
///
/// Backgrounded terminals (those the user explicitly asked to keep running) are
/// left untouched.
///
/// This avoids the TOCTOU race that would exist if we listed IDs first and then
/// killed them one-by-one (a new terminal could be registered between the two
/// steps).
pub async fn kill_and_release_all_for_session(session_id: &str) {
    // Phase 1: Remove all entries for this session under a short registry lock.
    // We don't check `backgrounded` here to avoid holding a nested async lock
    // (registry + output_state) which could deadlock with the streaming loop.
    let candidates: Vec<(TerminalKey, Arc<TerminalEntry>)> = {
        let mut reg = registry().lock().await;
        let keys: Vec<TerminalKey> = reg
            .keys()
            .filter(|(sid, _)| sid == session_id)
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|k| reg.remove(&k).map(|e| (k, e)))
            .collect()
    };
    // Registry lock released here.

    // Phase 2: Partition into backgrounded (kept alive) and foreground
    // (killed). Deliver SIGKILL to each foreground child *synchronously* so
    // teardown begins immediately, but do NOT wait for it to exit here.
    let mut reinsert = Vec::new();
    let mut to_reap = Vec::new();
    for (key, entry) in candidates {
        let is_bg = entry.output_state.lock().await.backgrounded;
        if is_bg {
            reinsert.push((key, entry));
        } else {
            {
                let mut child = entry.child.lock().await;
                if let Ok(None) = child.try_wait() {
                    let _ = child.start_kill();
                }
            }
            to_reap.push(entry);
        }
    }

    // Phase 3: Re-insert backgrounded entries that should stay alive.
    if !reinsert.is_empty() {
        let mut reg = registry().lock().await;
        for (key, entry) in reinsert {
            reg.insert(key, entry);
        }
    }

    // Phase 4: Reap the killed children OFF this task.
    //
    // This function is awaited inline in the session actor's cancel path
    // (`cancel_running_task`), and on the leader every session shares one
    // `LocalSet` thread. Awaiting `child.wait()` here would keep this session's
    // command loop parked until each process is reaped — delaying its
    // `session/prompt` resolution and, worse, its idle-unload (`Shutdown` /
    // `IsBusy` queue behind the in-flight cancel, so the leader cannot evict a
    // session stuck waiting on a slow-dying child). Reaping in a detached task
    // lets cancellation return immediately. The children are already SIGKILL'd
    // and `KillOnDrop` is armed, so they are torn down regardless of whether
    // this reaper is later cancelled; the bounded wait (`KILL_REAP_TIMEOUT`)
    // just keeps the reaper from lingering on a process wedged in the kernel.
    // The waits run concurrently so one wedged child can't delay the others.
    if !to_reap.is_empty() {
        tokio::task::spawn_local(async move {
            future::join_all(to_reap.into_iter().map(|entry| async move {
                let mut child = entry.child.lock().await;
                let _ = tokio::time::timeout(KILL_REAP_TIMEOUT, child.wait()).await;
            }))
            .await;
        });
    }
}

#[tracing::instrument(name = "terminal.create", skip_all, fields(session_id))]
pub async fn create_terminal(
    session_id: &str,
    command: &str,
    args: &[String],
    env: HashMap<String, String>,
    cwd: Option<&str>,
    output_byte_limit: Option<usize>,
) -> Result<String, String> {
    let terminal_id = uuid::Uuid::now_v7().to_string();
    let output_byte_limit = output_byte_limit.unwrap_or(super::DEFAULT_OUTPUT_BYTE_LIMIT);

    let working_dir = match cwd {
        Some(c) => c.to_string(),
        None => std::env::current_dir()
            .map_err(|e| format!("failed to get current directory: {e}"))?
            .to_string_lossy()
            .to_string(),
    };

    // Non-empty args → spawn program directly (argv preserved verbatim).
    // Empty args → treat command as a shell snippet (bash -c / cmd /C).
    let child = if args.is_empty() {
        spawn_shell_command(command, &working_dir, &env)
    } else {
        spawn_program_with_args(command, args, &working_dir, &env)
    }
    .map_err(|e| format!("failed to spawn '{command}': {e}"))?;

    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let child_handle = Arc::new(Mutex::new(child));
    let output_state = Arc::new(Mutex::new(OutputState::default()));
    let exit_notify = Arc::new(tokio::sync::Notify::new());

    let entry = Arc::new(TerminalEntry {
        child: child_handle.clone(),
        output_state: output_state.clone(),
        exit_notify: exit_notify.clone(),
        cwd: working_dir.clone(),
        created_at,
    });
    register_entry(session_id, &terminal_id, entry).await;

    tokio::task::spawn_local(run_output_collector(
        child_handle,
        output_state,
        exit_notify,
        output_byte_limit,
    ));

    Ok(terminal_id)
}

pub async fn get_terminal_output(session_id: &str, terminal_id: &str) -> Option<OutputSnapshot> {
    let entry = get_entry(session_id, terminal_id).await?;
    let state = entry.output_state.lock().await;
    Some(OutputSnapshot {
        output: String::from_utf8_lossy(&state.output).into_owned(),
        truncated: state.truncated,
        exit_status: state.exit_status.clone(),
    })
}

pub async fn wait_for_terminal_exit(session_id: &str, terminal_id: &str) -> Option<ExitStatus> {
    let entry = get_entry(session_id, terminal_id).await?;

    // Notify::notified() captures notifications that occur either before or after the call,
    // so checking exit_status first, then awaiting is safe - we won't miss the notification.
    {
        let state = entry.output_state.lock().await;
        if let Some(status) = &state.exit_status {
            return Some(status.clone());
        }
        // If backgrounded, return None immediately so agent can continue
        if state.backgrounded {
            return None;
        }
    }

    entry.exit_notify.notified().await;

    let state = entry.output_state.lock().await;
    // If backgrounded, return None (process still running but agent should continue)
    if state.backgrounded {
        return None;
    }
    Some(
        state
            .exit_status
            .clone()
            .expect("exit_status must be set after exit notification"),
    )
}

pub async fn kill_terminal(
    session_id: &str,
    terminal_id: &str,
) -> Result<Option<KillOutcome>, String> {
    let Some(entry) = get_entry(session_id, terminal_id).await else {
        return Ok(None);
    };

    let mut child = entry.child.lock().await;
    if let Ok(Some(_)) = child.try_wait() {
        return Ok(Some(KillOutcome::AlreadyExited));
    }

    // `process_wrap::tokio::ChildWrapper::kill()` returns a boxed future that isn't guaranteed to be
    // `Unpin`, so we use `start_kill()` + `wait()` instead.
    match child.start_kill() {
        Ok(()) => {}
        Err(e) => {
            // Best-effort race handling: if it exited between our `try_wait()` and now, treat as
            // AlreadyExited instead of surfacing an error.
            if let Ok(Some(_)) = child.try_wait() {
                return Ok(Some(KillOutcome::AlreadyExited));
            }
            return Err(format!("failed to kill process: {e}"));
        }
    }

    // Bounded reap: the process has been SIGKILL'd; don't let a wedged child
    // (stuck in an uninterruptible syscall) block the caller indefinitely.
    let _ = tokio::time::timeout(KILL_REAP_TIMEOUT, child.wait()).await;
    Ok(Some(KillOutcome::Killed))
}

pub async fn release_terminal(session_id: &str, terminal_id: &str) {
    let Some(entry) = deregister_entry(session_id, terminal_id).await else {
        return;
    };

    let mut child = entry.child.lock().await;
    if let Ok(None) = child.try_wait() {
        let _ = child.start_kill();
        let _ = tokio::time::timeout(KILL_REAP_TIMEOUT, child.wait()).await;
    }
}

/// Mark a terminal as backgrounded. This notifies any waiters so the agent can continue.
/// The process keeps running and will send completion notifications when done.
pub async fn background_terminal(session_id: &str, terminal_id: &str) {
    let Some(entry) = get_entry(session_id, terminal_id).await else {
        return;
    };

    {
        let mut state = entry.output_state.lock().await;
        state.backgrounded = true;
    }
    // Notify waiters so they can return early
    entry.exit_notify.notify_waiters();
}

pub async fn list_piped_terminals() -> Vec<TerminalInfo> {
    let entries: Vec<(TerminalKey, Arc<TerminalEntry>)> = {
        let reg = registry().lock().await;
        reg.iter()
            .map(|(key, entry)| (key.clone(), entry.clone()))
            .collect()
    };

    let mut result = Vec::with_capacity(entries.len());
    for ((_, terminal_id), entry) in entries {
        let (exit_status, output_len) = {
            let state = entry.output_state.lock().await;
            (state.exit_status.clone(), state.output.len() as u64)
        };

        let status = match exit_status {
            Some(_) => TerminalStatus::Exited,
            None => TerminalStatus::Connected,
        };
        let exit_code = exit_status.and_then(|s| s.exit_code);

        result.push(TerminalInfo {
            terminal_id,
            status,
            interactive: false,
            name: None,
            exit_code,
            cwd: Some(entry.cwd.clone()),
            output_offset: output_len,
            created_at: entry.created_at,
        });
    }

    result
}

pub struct StreamingLocalTerminalRunner {
    pub notifier: Arc<dyn SessionNotificationSender>,
    pub session_id: acp::SessionId,
}

#[async_trait::async_trait]
impl AsyncTerminalRunner for StreamingLocalTerminalRunner {
    async fn run(&self, request: TerminalRunRequest) -> Result<TerminalRunResult, TerminalError> {
        let child = spawn_shell_command(&request.command, &request.cwd, &request.env)
            .map_err(|e| TerminalError::Other(format!("failed to start shell: {e}")))?;

        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let child_handle = Arc::new(Mutex::new(child));
        let output_state = Arc::new(Mutex::new(OutputState::default()));
        let exit_notify = Arc::new(tokio::sync::Notify::new());

        let entry = Arc::new(TerminalEntry {
            child: child_handle.clone(),
            output_state: output_state.clone(),
            exit_notify: exit_notify.clone(),
            cwd: request.cwd.to_string(),
            created_at,
        });

        let session_id_str = self.session_id.to_string();
        let tool_call_id_str = request.tool_call_id.to_string();

        register_entry(&session_id_str, &tool_call_id_str, entry).await;

        let result = self
            .run_streaming_loop(
                &request,
                child_handle.clone(),
                output_state.clone(),
                exit_notify.clone(),
                request.output_file.clone(),
            )
            .await;

        // Only deregister if process completed (not backgrounded)
        // If backgrounded, keep the entry so streaming continues
        let was_backgrounded = {
            let state = output_state.lock().await;
            state.backgrounded
        };

        if !was_backgrounded {
            deregister_entry(&session_id_str, &tool_call_id_str).await;
        } else {
            // Spawn a task to wait for completion and clean up
            let session_id = session_id_str.clone();
            let tool_call_id = tool_call_id_str.clone();
            let notifier = self.notifier.clone();
            let session = self.session_id.clone();
            let command = request.command.clone();
            let cwd = request.cwd.to_string();

            tokio::task::spawn_local(async move {
                wait_background_completion(
                    child_handle,
                    output_state,
                    exit_notify,
                    notifier,
                    session,
                    acp::ToolCallId::from(tool_call_id.clone()),
                    command,
                    cwd,
                )
                .await;
                deregister_entry(&session_id, &tool_call_id).await;
            });
        }

        result
    }
}

impl StreamingLocalTerminalRunner {
    async fn run_streaming_loop(
        &self,
        request: &TerminalRunRequest,
        child_handle: ChildHandle,
        output_state: Arc<Mutex<OutputState>>,
        exit_notify: Arc<tokio::sync::Notify>,
        output_file: Option<PathBuf>,
    ) -> Result<TerminalRunResult, TerminalError> {
        let (mut stdout, mut stderr) = take_child_io(&child_handle).await?;

        let mut output_buf = Vec::new();
        let mut stdout_tmp = [0u8; READ_BUFFER_SIZE];
        let mut stderr_tmp = [0u8; READ_BUFFER_SIZE];
        let mut last_sent_len = 0usize;
        let mut truncated = false;
        let mut ticker = tokio::time::interval(notification_interval());
        // Compute an absolute deadline so the timeout fires as a competing
        // branch inside `tokio::select!`.  This ensures the timeout is checked
        // even when another branch (e.g. `send_update`) is blocked.
        // Pinned once here to avoid re-creating the timer entry on every loop iteration.
        let sleep = tokio::time::sleep(request.timeout);
        tokio::pin!(sleep);

        // Open file handle once at start (more efficient than open/close per write)
        let mut file_handle: Option<tokio::fs::File> = match &output_file {
            Some(path) => {
                // Ensure parent directory exists
                if let Some(parent) = path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                match OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .await
                {
                    Ok(f) => Some(f),
                    Err(e) => {
                        tracing::warn!(error = %e, "Failed to open output file");
                        None
                    }
                }
            }
            None => None,
        };

        self.send_update(
            &request.tool_call_id,
            &request.command,
            &[],
            0,
            false,
            false,
            None,
            acp::ToolCallStatus::InProgress,
            request.cwd.as_str(),
        )
        .await;

        loop {
            // Check if backgrounded - return early with partial output
            {
                let state = output_state.lock().await;
                if state.backgrounded {
                    // Flush file before returning
                    if let Some(ref mut file) = file_handle {
                        let _ = file.flush().await;
                    }
                    return Ok(TerminalRunResult {
                        combined_output: String::from_utf8_lossy(&output_buf).into_owned(),
                        exit_code: None,
                        truncated,
                        signal: Some("backgrounded".to_string()),
                        timed_out: false,
                    });
                }
            }

            if stdout.is_none()
                && stderr.is_none()
                && let Some(process_status) = try_get_exit_status(&child_handle).await
            {
                // Flush file before returning
                if let Some(ref mut file) = file_handle {
                    let _ = file.flush().await;
                }
                return self
                    .finish_exit(
                        request,
                        &output_buf,
                        truncated,
                        process_status,
                        &output_state,
                        &exit_notify,
                    )
                    .await;
            }

            let stdout_fut = match stdout.as_mut() {
                Some(s) => Either::Left(s.read(&mut stdout_tmp)),
                None => Either::Right(future::pending()),
            };
            let stderr_fut = match stderr.as_mut() {
                Some(s) => Either::Left(s.read(&mut stderr_tmp)),
                None => Either::Right(future::pending()),
            };

            tokio::pin!(stdout_fut);
            tokio::pin!(stderr_fut);

            // The timeout lives inside `tokio::select!` as a competing branch
            // so it fires even when another branch (e.g. `send_update` inside
            // the ticker arm) is blocked on a stale relay connection.
            tokio::select! {
                result = stdout_fut.as_mut() => {
                    match result {
                        Ok(0) | Err(_) => stdout = None,
                        Ok(n) => {
                            let bytes = &stdout_tmp[..n];
                            output_buf.extend_from_slice(bytes);

                            // Write IMMEDIATELY to file (before any truncation can happen)
                            // This ensures file always has complete output even if buffer is truncated
                            if let Some(ref mut file) = file_handle && let Err(e) = file.write_all(bytes).await {
                                    tracing::warn!("Failed to write stdout to output file: {}", e);
                            }
                        }
                    }
                }
                result = stderr_fut.as_mut() => {
                    match result {
                        Ok(0) | Err(_) => stderr = None,
                        Ok(n) => {
                            let bytes = &stderr_tmp[..n];
                            output_buf.extend_from_slice(bytes);

                            // Write IMMEDIATELY to file
                            if let Some(ref mut file) = file_handle && let Err(e) = file.write_all(bytes).await {
                                    tracing::warn!("Failed to write stderr to output file: {}", e);
                            }
                        }
                    }
                }
                _ = ticker.tick() => {
                    // Truncation only affects in-memory buffer, NOT the file
                    // File already has all bytes written immediately on read
                    if truncate_buffer(&mut output_buf, request.output_byte_limit) {
                        truncated = true;
                        last_sent_len = 0;
                    }

                    {
                        let mut state = output_state.lock().await;
                        state.output = output_buf.clone();
                        state.truncated = truncated;
                    }

                    if output_buf.len() > last_sent_len {
                        // NOTE: This `send_update` is safe because `session_notification`
                        // is fire-and-forget (see gateway.rs).  If it ever becomes blocking
                        // again, the deadline branch above won't save us once the ticker
                        // arm is selected — both changes are required for correctness.
                        self.send_update(
                            &request.tool_call_id,
                            &request.command,
                            &output_buf,
                            0,
                            truncated,
                            false,
                            None,
                            acp::ToolCallStatus::InProgress,
                            request.cwd.as_str(),
                        )
                        .await;
                        last_sent_len = output_buf.len();
                    }
                }
                _ = &mut sleep => {
                    // Flush file before returning
                    if let Some(ref mut file) = file_handle {
                        let _ = file.flush().await;
                    }
                    return self
                        .finish_timeout(
                            request,
                            &child_handle,
                            &output_buf,
                            truncated,
                            &output_state,
                            &exit_notify,
                        )
                        .await;
                }
            }
        }
    }

    async fn finish_timeout(
        &self,
        request: &TerminalRunRequest,
        child: &ChildHandle,
        output: &[u8],
        truncated: bool,
        output_state: &Arc<Mutex<OutputState>>,
        exit_notify: &Arc<tokio::sync::Notify>,
    ) -> Result<TerminalRunResult, TerminalError> {
        {
            // best-effort killing, not waiting for the process to exit
            let mut c = child.lock().await;
            let _ = c.start_kill();
        }

        let exit_status = ExitStatus {
            exit_code: None,
            signal: Some("timeout".to_string()),
        };
        finalize_output_state(output_state, exit_notify, output, truncated, &exit_status).await;

        self.send_update(
            &request.tool_call_id,
            &request.command,
            output,
            -1,
            truncated,
            true,
            None,
            acp::ToolCallStatus::Failed,
            request.cwd.as_str(),
        )
        .await;

        Ok(TerminalRunResult {
            combined_output: String::from_utf8_lossy(output).into_owned(),
            exit_code: None,
            truncated,
            signal: None,
            timed_out: true,
        })
    }

    async fn finish_exit(
        &self,
        request: &TerminalRunRequest,
        output: &[u8],
        truncated: bool,
        process_status: std::process::ExitStatus,
        output_state: &Arc<Mutex<OutputState>>,
        exit_notify: &Arc<tokio::sync::Notify>,
    ) -> Result<TerminalRunResult, TerminalError> {
        let exit_status = extract_exit_status(process_status);
        finalize_output_state(output_state, exit_notify, output, truncated, &exit_status).await;

        let tool_status = if exit_status.exit_code == Some(0) && exit_status.signal.is_none() {
            acp::ToolCallStatus::Completed
        } else {
            acp::ToolCallStatus::Failed
        };

        self.send_update(
            &request.tool_call_id,
            &request.command,
            output,
            exit_status.exit_code.unwrap_or(-1),
            truncated,
            false,
            exit_status.signal.clone(),
            tool_status,
            request.cwd.as_str(),
        )
        .await;

        Ok(TerminalRunResult {
            combined_output: String::from_utf8_lossy(output).into_owned(),
            exit_code: exit_status.exit_code,
            truncated,
            signal: exit_status.signal,
            timed_out: false,
        })
    }

    async fn send_update(
        &self,
        tool_call_id: &acp::ToolCallId,
        command: &str,
        output: &[u8],
        exit_code: i32,
        truncated: bool,
        timed_out: bool,
        signal: Option<String>,
        status: acp::ToolCallStatus,
        cwd: &str,
    ) {
        let bash_output = BashOutput {
            output_for_prompt: BashOutput::make_output_for_prompt(&String::from_utf8_lossy(output)),
            output: output.to_vec(),
            exit_code,
            command: command.to_string(),
            truncated,
            signal,
            timed_out,
            description: None,
            current_dir: cwd.to_owned(),
            output_file: String::new(),
            total_bytes: output.len(),
            output_delta: None,
            was_bare_echo: false,
            capture: None,
        };

        let _ = self
            .notifier
            .session_notification(acp::SessionNotification::new(
                self.session_id.clone(),
                acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new(
                    tool_call_id.clone(),
                    acp::ToolCallUpdateFields::new()
                        .status(Some(status))
                        .raw_output(serde_json::to_value(ToolOutput::Bash(bash_output)).ok()),
                )),
            ))
            .await;
    }
}

/// Spawn `command` via the detected shell (`bash -c` on Unix,
/// cascading pwsh / powershell.exe / Git Bash / cmd.exe on Windows).
fn spawn_shell_command(
    command: &str,
    cwd: &impl AsRef<std::path::Path>,
    env: &HashMap<String, String>,
) -> std::io::Result<Box<dyn process_wrap::tokio::ChildWrapper>> {
    #[cfg(unix)]
    {
        let program = crate::terminal::default_shell_path();
        spawn_with_argv(program, cwd, env, |cmd| {
            cmd.arg("-c").arg(command);
        })
    }
    #[cfg(not(unix))]
    {
        let inv = cf_config::shell::shell_command_argv(command);
        spawn_with_argv(&inv.program, cwd, env, |cmd| {
            cmd.args(&inv.args).envs(inv.env);
        })
    }
}

/// Spawn `program` directly with pre-split `args` (no shell, argv preserved).
fn spawn_program_with_args(
    program: &str,
    args: &[String],
    cwd: &impl AsRef<std::path::Path>,
    env: &HashMap<String, String>,
) -> std::io::Result<Box<dyn process_wrap::tokio::ChildWrapper>> {
    spawn_with_argv(program, cwd, env, |cmd| {
        cmd.args(args);
    })
}

/// Shared spawn ceremony for [`spawn_shell_command`] and
/// [`spawn_program_with_args`]. `set_argv` populates argv only;
/// cwd/env/stdio/teardown are configured here.
fn spawn_with_argv(
    program: &str,
    cwd: &impl AsRef<std::path::Path>,
    env: &HashMap<String, String>,
    set_argv: impl FnOnce(&mut tokio::process::Command),
) -> std::io::Result<Box<dyn process_wrap::tokio::ChildWrapper>> {
    #[cfg(unix)]
    {
        use process_wrap::tokio::{CommandWrap, KillOnDrop, ProcessSession};

        let mut cmd = CommandWrap::with_new(program, |cmd| {
            set_argv(cmd);
            cmd.current_dir(cwd)
                .envs(env)
                .envs(crate::terminal::pager_env())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            #[cfg(target_os = "linux")]
            if cf_sandbox::should_restrict_child_network() {
                // SAFETY: single prctl syscall (async-signal-safe).
                unsafe {
                    cmd.pre_exec(|| cf_sandbox::child_net::install_child_network_filter());
                }
            }
        });
        // setsid: detach from TTY + new process group for tree teardown.
        cmd.wrap(ProcessSession);
        cmd.wrap(KillOnDrop);
        cmd.spawn()
    }
    #[cfg(not(unix))]
    {
        use process_wrap::tokio::{CommandWrap, CreationFlags, JobObject, KillOnDrop};
        use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

        let mut cmd = CommandWrap::with_new(program, |cmd| {
            set_argv(cmd);
            cmd.current_dir(cwd)
                .envs(env)
                .envs(crate::terminal::pager_env())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        });
        // CreationFlags must precede JobObject per process-wrap docs.
        cmd.wrap(CreationFlags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW));
        // JobObject + KillOnDrop: dropping terminates every descendant.
        cmd.wrap(JobObject);
        cmd.wrap(KillOnDrop);
        cmd.spawn()
    }
}

fn extract_exit_status(status: std::process::ExitStatus) -> ExitStatus {
    let exit_code = status.code();

    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.signal().map(|s| format!("signal {}", s))
    };
    #[cfg(not(unix))]
    let signal: Option<String> = None;

    ExitStatus { exit_code, signal }
}

async fn take_child_io(
    child_handle: &ChildHandle,
) -> Result<
    (
        Option<tokio::process::ChildStdout>,
        Option<tokio::process::ChildStderr>,
    ),
    TerminalError,
> {
    let mut child = child_handle.lock().await;
    let stdout = child
        .stdout()
        .take()
        .ok_or_else(|| TerminalError::Other("failed to capture stdout".into()))?;
    let stderr = child
        .stderr()
        .take()
        .ok_or_else(|| TerminalError::Other("failed to capture stderr".into()))?;
    Ok((Some(stdout), Some(stderr)))
}

/// Truncate buffer to keep only the last `limit` bytes (drops oldest bytes).
/// Returns true if truncation occurred.
///
/// This function ensures we don't split UTF-8 characters when truncating
/// by using char_indices to find a valid character boundary.
fn truncate_buffer(buf: &mut Vec<u8>, limit: usize) -> bool {
    if buf.len() > limit {
        // Convert to string to work with character boundaries
        let s = String::from_utf8_lossy(buf);
        let excess = buf.len().saturating_sub(limit);

        // Find the first char boundary at or after `excess` bytes
        let start_idx = s
            .char_indices()
            .find(|(i, _)| *i >= excess)
            .map(|(i, _)| i)
            .unwrap_or(s.len());

        // Slice from that boundary and update buffer
        *buf = s[start_idx..].as_bytes().to_vec();

        true
    } else {
        false
    }
}

async fn try_get_exit_status(child_handle: &ChildHandle) -> Option<std::process::ExitStatus> {
    child_handle
        .try_lock()
        .ok()
        .and_then(|mut c| c.try_wait().ok())
        .flatten()
}

async fn finalize_output_state(
    output_state: &Arc<Mutex<OutputState>>,
    exit_notify: &Arc<tokio::sync::Notify>,
    output: &[u8],
    truncated: bool,
    exit_status: &ExitStatus,
) {
    {
        let mut state = output_state.lock().await;
        state.output = output.to_vec();
        state.truncated = truncated;
        state.exit_status = Some(exit_status.clone());
    }
    exit_notify.notify_waiters();
}

/// Waits for a backgrounded process to complete and sends the final notification.
/// Called when a process is backgrounded - the main run() returns but this keeps running
/// to wait for completion and clean up.
async fn wait_background_completion(
    child_handle: ChildHandle,
    output_state: Arc<Mutex<OutputState>>,
    exit_notify: Arc<tokio::sync::Notify>,
    notifier: Arc<dyn SessionNotificationSender>,
    session_id: acp::SessionId,
    tool_call_id: acp::ToolCallId,
    command: String,
    cwd: String,
) {
    use cf_tools::types::output::{BashOutput, ToolOutput};

    // Wait for the process to exit
    loop {
        if let Some(process_status) = try_get_exit_status(&child_handle).await {
            let exit_status = extract_exit_status(process_status);

            // Get final output from state
            let (output_buf, truncated) = {
                let state = output_state.lock().await;
                (state.output.clone(), state.truncated)
            };

            finalize_output_state(
                &output_state,
                &exit_notify,
                &output_buf,
                truncated,
                &exit_status,
            )
            .await;

            // For backgrounded commands, always mark as Completed regardless of exit code.
            // The user explicitly chose to background this command and continue, so we
            // shouldn't show it as "failed" even if the process exits with non-zero.
            let final_status = acp::ToolCallStatus::Completed;

            let bash_output = BashOutput {
                output_for_prompt: BashOutput::make_output_for_prompt(&String::from_utf8_lossy(
                    &output_buf,
                )),
                output: output_buf,
                exit_code: exit_status.exit_code.unwrap_or(-1),
                command,
                truncated,
                signal: exit_status.signal,
                timed_out: false,
                description: None,
                current_dir: cwd,
                output_file: String::new(),
                total_bytes: 0,
                output_delta: None,
                was_bare_echo: false,
                capture: None,
            };

            let _ = notifier
                .session_notification(acp::SessionNotification::new(
                    session_id,
                    acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new(
                        tool_call_id,
                        acp::ToolCallUpdateFields::new()
                            .status(Some(final_status))
                            .raw_output(serde_json::to_value(ToolOutput::Bash(bash_output)).ok()),
                    )),
                ))
                .await;

            return;
        }

        // Sleep briefly before checking again
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn run_output_collector(
    child_handle: ChildHandle,
    output_state: Arc<Mutex<OutputState>>,
    exit_notify: Arc<tokio::sync::Notify>,
    output_byte_limit: usize,
) {
    let (mut stdout, mut stderr) = {
        let mut child = child_handle.lock().await;
        (child.stdout().take(), child.stderr().take())
    };

    let mut output_buf = Vec::new();
    let mut stdout_tmp = [0u8; READ_BUFFER_SIZE];
    let mut stderr_tmp = [0u8; READ_BUFFER_SIZE];
    let mut truncated = false;
    let mut ticker = tokio::time::interval(notification_interval());

    loop {
        if stdout.is_none()
            && stderr.is_none()
            && let Some(process_status) = try_get_exit_status(&child_handle).await
        {
            let exit_status = extract_exit_status(process_status);
            finalize_output_state(
                &output_state,
                &exit_notify,
                &output_buf,
                truncated,
                &exit_status,
            )
            .await;
            return;
        }

        let stdout_fut = match stdout.as_mut() {
            Some(s) => Either::Left(s.read(&mut stdout_tmp)),
            None => Either::Right(future::pending()),
        };
        let stderr_fut = match stderr.as_mut() {
            Some(s) => Either::Left(s.read(&mut stderr_tmp)),
            None => Either::Right(future::pending()),
        };

        tokio::pin!(stdout_fut);
        tokio::pin!(stderr_fut);

        tokio::select! {
            result = stdout_fut.as_mut() => {
                match result {
                    Ok(0) | Err(_) => stdout = None,
                    Ok(n) => output_buf.extend_from_slice(&stdout_tmp[..n]),
                }
            }
            result = stderr_fut.as_mut() => {
                match result {
                    Ok(0) | Err(_) => stderr = None,
                    Ok(n) => output_buf.extend_from_slice(&stderr_tmp[..n]),
                }
            }
            _ = ticker.tick() => {
                truncated |= truncate_buffer(&mut output_buf, output_byte_limit);

                {
                    let mut state = output_state.lock().await;
                    state.output = output_buf.clone();
                    state.truncated = truncated;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Does the terminal actually run POSIX (`bash -c`) snippets here?
    ///
    /// Mirrors the dispatch in [`super::spawn_shell_command`]: an empty-args
    /// command is handed to `cf_config::shell::shell_command_argv()`, which
    /// honours `QIDI_SHELL` (`bash` | `pwsh` | `powershell` | `cmd`) before
    /// auto-detecting. Since 2026-11-03 the tool layer sets `QIDI_SHELL=bash`,
    /// so a PowerShell-only snippet reaches Git Bash, dies there with
    /// `command not found` (exit 127) and never blocks at all — the kill tests
    /// then either fail outright (`AlreadyExited != Killed`) or pass on a lucky
    /// race against process death, without ever proving the sleep ran.
    ///
    /// Only Git Bash gets the POSIX form; PowerShell/Pwsh keep the historic
    /// snippet. `Cmd` keeps the PowerShell form as well: it is never
    /// auto-detected, and rather than pretending to support it, a cmd-only host
    /// will see these tests fail loudly (verified with `QIDI_SHELL=cmd`).
    /// Adapting the remaining PowerShell-only snippets in this module — and the
    /// cmd case for them — is a separate work item.
    #[cfg(not(unix))]
    fn posix_snippet_active() -> bool {
        matches!(
            cf_config::shell::detect_windows_shell(),
            cf_config::shell::WindowsShell::GitBash(_)
        )
    }

    /// Pick the PowerShell or the POSIX form of a snippet, according to the
    /// shell the terminal really spawns into on this host.
    #[cfg(not(unix))]
    fn shell_snippet(ps: &str, sh: &str) -> String {
        if posix_snippet_active() {
            sh.to_string()
        } else {
            ps.to_string()
        }
    }

    /// On Unix the terminal always spawns a POSIX shell with `-c`
    /// (`default_shell_path()`), so the POSIX form is the only correct one.
    #[cfg(unix)]
    fn shell_snippet(_ps: &str, sh: &str) -> String {
        sh.to_string()
    }

    /// Marker files for a probe run: `(start, finish)`. `start` is written
    /// before the sleep and `finish` only once the sleep has returned. Names
    /// carry the test tag and the process id, so parallel tests and parallel
    /// CI runs cannot collide.
    fn probe_marker_paths(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let stem = format!("qidi-terminal-probe-{tag}-{pid}", pid = std::process::id());
        let dir = std::env::temp_dir();
        (
            dir.join(format!("{stem}.start")),
            dir.join(format!("{stem}.finish")),
        )
    }

    /// Drop both markers of a probe (idempotent; used before *and* after a run
    /// so a stale file from an earlier invocation can never fake a pass).
    fn cleanup_probe_markers(markers: &(std::path::PathBuf, std::path::PathBuf)) {
        let _ = std::fs::remove_file(&markers.0);
        let _ = std::fs::remove_file(&markers.1);
    }

    /// Shell-quoted form of a marker path.
    ///
    /// Forward slashes because one string is embedded in both a PowerShell and
    /// a Git Bash command: MSYS accepts `C:/Users/...` and PowerShell does too,
    /// while backslashes would need doubling to survive POSIX single quotes
    /// (which, unlike PowerShell's, are not a literal-quote in every shell).
    /// Single quotes are safe on both as long as the temp dir contains no `'`.
    fn quoted_path(path: &std::path::Path) -> String {
        format!("'{}'", path.display().to_string().replace('\\', "/"))
    }

    /// "Write a marker, sleep, write another marker" in whichever shell is
    /// active, so a test can observe *where* the process got to.
    ///
    /// `;` rather than `&&` between the statements is deliberate: if only the
    /// sleeper died while the shell survived, `finish` would still be written.
    /// A missing `finish` therefore proves the terminal process itself was
    /// terminated mid-sleep, not merely that `sleep` failed.
    fn marker_probe_snippet(
        start: &std::path::Path,
        finish: &std::path::Path,
        ps_sleep: &str,
        sh_sleep: &str,
    ) -> String {
        let (start, finish) = (quoted_path(start), quoted_path(finish));
        shell_snippet(
            &format!(
                "Set-Content -LiteralPath {start} -Value started; {ps_sleep}; Set-Content \
                 -LiteralPath {finish} -Value finished"
            ),
            &format!("echo started > {start}; {sh_sleep}; echo finished > {finish}"),
        )
    }

    /// Cross-platform still-running command for the kill test: `sleep 30`
    /// under a POSIX shell (Unix, or Git Bash on Windows), `Start-Sleep`
    /// under PowerShell — chosen from the shell the terminal actually uses.
    ///
    /// It also leaves the two observable markers described on
    /// [`marker_probe_snippet`], which is what lets `test_kill_returns_signal`
    /// tell "alive, then killed" apart from "exited instantly with 127".
    fn kill_probe_command(start: &std::path::Path, finish: &std::path::Path) -> String {
        marker_probe_snippet(start, finish, "Start-Sleep -Seconds 30", "sleep 30")
    }

    /// The 600 s sleep the process-group tests kill: two consecutive
    /// `Start-Sleep -Seconds 300` (PowerShell) / `sleep 1` repeated 600 times
    /// (Git Bash), never a shorter stand-in.
    ///
    /// The POSIX form is a loop rather than `sleep 300 & sleep 300 & wait` on
    /// purpose (measured 2026-11-06): Git Bash starts an extra runtime process
    /// before it parses `-c` (`bash.exe -c` → `<git>/usr/bin/bash.exe -c
    /// <snippet>`, an MSYS launcher in front of the interpreter), and every `&`
    /// leaves a second live shell behind, so the live set no longer matches
    /// PowerShell's known-good shape (the shell plus the `sleep` it blocks on).
    /// With the loop the shapes agree, and the group kill reaches the
    /// interpreter because process-wrap's `start_kill()` + `wait()` relays onto
    /// the outermost `bash.exe`.
    const PROCESS_GROUP_SLEEP_PS: &str = "Start-Sleep -Seconds 300; Start-Sleep -Seconds 300";
    #[cfg(not(unix))]
    const PROCESS_GROUP_SLEEP_SH: &str = "i=0; while [ $i -lt 600 ]; do sleep 1; i=$((i+1)); done";
    #[cfg(unix)]
    const PROCESS_GROUP_SLEEP_SH: &str = "sleep 300 & sleep 300 & wait";

    /// Cross-platform two-children-plus-wait snippet for process-group
    /// semantics tests (POSIX job-control syntax; PowerShell equivalent),
    /// bracketed by the same start/finish markers as the other probes, so
    /// "the process really ran" and "the kill really cut the sleep short" are
    /// observable instead of inferred.
    ///
    /// Both markers are read through [`wait_for_marker`] rather than once: the
    /// test reaches the kill as soon as `InProgress` is reported, which can be
    /// before the first marker write has become visible, and a missing `finish`
    /// must be "still absent after ample time" rather than "absent at one
    /// instant". The unwritable-snippet failure mode is caught by the
    /// deterministic [`test_process_group_probe_control_completes_without_kill`].
    fn process_group_marker_probe_command(
        start: &std::path::Path,
        finish: &std::path::Path,
    ) -> String {
        marker_probe_snippet(
            start,
            finish,
            PROCESS_GROUP_SLEEP_PS,
            PROCESS_GROUP_SLEEP_SH,
        )
    }

    /// Short-sleep variant of [`process_group_marker_probe_command`] for the
    /// anti-vacuity control: same tree shape, own markers, sleeps 0.3 s
    /// instead of ten minutes.
    fn process_group_control_probe_command(
        start: &std::path::Path,
        finish: &std::path::Path,
    ) -> String {
        marker_probe_snippet(start, finish, "Start-Sleep -Milliseconds 300", "sleep 0.3")
    }
    use super::*;
    use crate::terminal::DEFAULT_OUTPUT_BYTE_LIMIT;
    use cf_paths::AbsPathBuf;

    struct TestNotifier {
        notifications: Mutex<Vec<acp::SessionNotification>>,
    }

    #[async_trait::async_trait]
    impl SessionNotificationSender for TestNotifier {
        async fn session_notification(
            &self,
            notification: acp::SessionNotification,
        ) -> Result<(), acp::Error> {
            self.notifications.lock().await.push(notification);
            Ok(())
        }
    }

    fn make_request(tool_call_id: &str, command: &str) -> TerminalRunRequest {
        TerminalRunRequest {
            tool_call_id: acp::ToolCallId::new(tool_call_id),
            command: command.to_string(),
            cwd: AbsPathBuf::new(std::env::current_dir().unwrap()).unwrap(),
            env: HashMap::new(),
            timeout: Duration::from_secs(30),
            output_byte_limit: DEFAULT_OUTPUT_BYTE_LIMIT,
            stream: true,
            output_file: None,
        }
    }

    fn extract_statuses(notifications: &[acp::SessionNotification]) -> Vec<acp::ToolCallStatus> {
        notifications
            .iter()
            .filter_map(|n| match &n.update {
                acp::SessionUpdate::ToolCallUpdate(tu) => tu.fields.status,
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn test_streaming_sends_status_updates() {
        let session_id = format!("s1-status-{}", std::process::id());
        let tool_id = format!("t1-status-{}", std::process::id());

        let notifier = Arc::new(TestNotifier {
            notifications: Mutex::new(vec![]),
        });
        let runner = StreamingLocalTerminalRunner {
            notifier: notifier.clone(),
            session_id: acp::SessionId::new(session_id),
        };

        let result = runner.run(make_request(&tool_id, "echo ok")).await.unwrap();

        assert_eq!(result.combined_output.trim(), "ok");
        let statuses = extract_statuses(&notifier.notifications.lock().await);
        assert!(statuses.contains(&acp::ToolCallStatus::InProgress));
        assert!(statuses.contains(&acp::ToolCallStatus::Completed));
    }

    /// How often [`test_kill_returns_signal`] polls for the probe's start marker.
    const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(50);

    /// How long [`test_kill_reaps_process_tree`] waits for the reaped processes
    /// to leave the MSYS `/proc` table after a successful kill.
    ///
    /// Measured 2026-11-09: on Windows the killed tree is already gone from the
    /// process table at the instant `wait()` returns (0 ms), so 2 s is a wide
    /// margin, not a tight budget. A pid that is still visible after this long
    /// was simply not reclaimed.
    const REAP_OBSERVE_DEADLINE: Duration = Duration::from_secs(2);

    /// Pids whose MSYS `/proc/<pid>/cmdline` contains `needle`.
    ///
    /// Git Bash's `/proc` keeps a live process *with its full argv* after the
    /// shell execs into the target (`ps -W` only shows the truncated image
    /// path, so it cannot answer this), which is why this reads `/proc` and not
    /// `ps`. Matching only sees the bytes before a `cmdline`'s first NUL, so a
    /// needle that starts with the test tag is matched on the payload, never on
    /// the leading `/usr/bin/bash` of a wrapper. Our own pid is skipped in case
    /// the harness command line ever contains the run tag.
    #[cfg(unix)]
    fn pids_with_cmdline(needle: &str) -> Vec<u32> {
        let mut pids = Vec::new();
        let entries = match std::fs::read_dir("/proc") {
            Ok(entries) => entries,
            Err(_) => return pids,
        };
        for entry in entries.flatten() {
            let pid = match entry.file_name().to_string_lossy().parse::<u32>() {
                Ok(pid) => pid,
                Err(_) => continue,
            };
            if pid == std::process::id() {
                continue;
            }
            // An entry that cannot be read has exited mid-scan.
            let cmdline = match std::fs::read(entry.path().join("cmdline")) {
                Ok(raw) => String::from_utf8_lossy(&raw).replace('\0', " "),
                Err(_) => continue,
            };
            if cmdline.contains(needle) {
                pids.push(pid);
            }
        }
        pids
    }

    /// Windows counterpart of [`pids_with_cmdline`], over the same MSYS `/proc`
    /// (see its doc for why not `ps -W`).
    ///
    /// The scan has to run *inside* Git Bash: MSYS `/proc` is a virtual mount
    /// that only that shell resolves. Measured 2026-11-09, both attempts to
    /// reach it from Rust directly fail — `read_dir("/proc")` yields nothing for
    /// a Win32 process, and `cygpath -w /proc` does not map the virtual mount
    /// (it echoes `/proc` back, so `read_dir` fails with `InvalidFilename`).
    /// NULs never cross a command line either, so `CreateProcess` never sees
    /// one. The needle is restricted to a plain tag so it cannot carry quoting
    /// or a NUL into the query.
    #[cfg(windows)]
    fn pids_with_cmdline(needle: &str) -> Vec<u32> {
        debug_assert!(
            !needle.is_empty()
                && needle
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "needle must be a plain tag, got {needle:?}"
        );
        let bash = match cf_config::shell::detect_windows_shell() {
            cf_config::shell::WindowsShell::GitBash(path) => path.clone(),
            _ => return Vec::new(),
        };
        // Print the `<pid>/cmdline` wrapper only for matches; `-a` keeps the
        // read binary-safe, and the wrapper is cut back to a pid in Rust.
        let query = concat!(
            "for d in /proc/[0-9]*/cmdline; do ",
            "[ -f \"$d\" ] && grep -qaF -- '$NEEDLE' \"$d\" && printf '%s\\n' \"$d\"; ",
            "done; true"
        )
        .replace("$NEEDLE", needle);
        let output = match std::process::Command::new(&bash)
            .arg("-c")
            .arg(&query)
            .output()
        {
            Ok(output) => output,
            Err(_) => return Vec::new(),
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let path = line.trim();
                let pid = path.strip_suffix("/cmdline")?.rsplit('/').next()?;
                pid.parse::<u32>().ok()
            })
            .filter(|pid| *pid != std::process::id())
            .collect()
    }

    /// Pids carrying `needle`, polled until at least one shows up or
    /// `deadline` elapses.
    ///
    /// The probe writes its start marker before the shell execs into the
    /// foreground `sleep` that carries the tag, so a scan taken the instant the
    /// marker appears can legitimately come back empty. Polling keeps that race
    /// out of the test; an empty result still means the tag never became
    /// visible, and the caller asserts on it rather than skipping the check.
    async fn wait_for_pids_with_cmdline(needle: &str, deadline: Duration) -> Vec<u32> {
        let until = tokio::time::Instant::now() + deadline;
        let mut pids = pids_with_cmdline(needle);
        while pids.is_empty() && tokio::time::Instant::now() < until {
            tokio::time::sleep(PROBE_POLL_INTERVAL).await;
            pids = pids_with_cmdline(needle);
        }
        pids
    }

    /// How long [`test_kill_reaps_process_tree`] waits for the probe tag to
    /// become visible in MSYS `/proc` after the start marker was written.
    ///
    /// Only the exec into the foreground `sleep` is left at that point, so this
    /// is a margin for a slow host, not a work budget.
    const PROBE_VISIBLE_DEADLINE: Duration = Duration::from_secs(5);

    /// Deadline for the probe to reach its start marker. Generous on purpose:
    /// PowerShell has to boot a CLR runtime, Git Bash has to fork MSYS, and a
    /// cold-first-spawn host can take a couple of seconds for either.
    const PROBE_START_DEADLINE: Duration = Duration::from_secs(20);

    /// How long a marker write may take to become visible to this process.
    ///
    /// Ten seconds is deliberately generous because the same budget covers two
    /// different waits: a marker written by an already-running shell (pure
    /// visibility lag, needs well under a second) and the first marker of a
    /// freshly spawned one, where the shell itself still has to start and
    /// parse its `-c` payload. Callers that have already waited for
    /// `InProgress` only need the former, but nothing is lost by allowing for
    /// the latter — the successful path returns the moment the file appears,
    /// so only a genuinely absent marker pays the full deadline.
    const MARKER_VISIBLE_DEADLINE: Duration = Duration::from_secs(10);

    /// Poll until `path` shows up, giving up after [`MARKER_VISIBLE_DEADLINE`].
    /// Returns whether it appeared.
    async fn wait_for_marker(path: &std::path::Path) -> bool {
        let deadline = tokio::time::Instant::now() + MARKER_VISIBLE_DEADLINE;
        while !path.exists() {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(PROBE_POLL_INTERVAL).await;
        }
        true
    }

    #[tokio::test]
    async fn test_kill_returns_signal() {
        let session_id = format!("s1-kill-{}", std::process::id());
        let tool_id = format!("t1-kill-{}", std::process::id());
        let markers = probe_marker_paths("kill");
        cleanup_probe_markers(&markers);

        tokio::task::LocalSet::new()
            .run_until(async {
                let notifier = Arc::new(TestNotifier {
                    notifications: Mutex::new(vec![]),
                });
                let session_id_clone = session_id.clone();
                let tool_id_clone = tool_id.clone();
                let runner = StreamingLocalTerminalRunner {
                    notifier: notifier.clone(),
                    session_id: acp::SessionId::new(session_id_clone),
                };

                let command = kill_probe_command(&markers.0, &markers.1);
                let handle = tokio::task::spawn_local(async move {
                    runner.run(make_request(&tool_id_clone, &command)).await
                });

                // Pre-conditions the old 25ms/500ms window could not express:
                // the probe must have *already written its start marker* (so
                // the snippet really runs in this shell — a mismatched one
                // exits 127 and writes nothing) *and* the runner must have
                // emitted InProgress. Only then does `KillOutcome::Killed`
                // mean "a live process was terminated" instead of "we won a
                // race against a process that was already gone".
                let mut started = false;
                let deadline = tokio::time::Instant::now() + PROBE_START_DEADLINE;
                loop {
                    let marker_written = markers.0.exists();
                    let in_progress = extract_statuses(&notifier.notifications.lock().await)
                        .contains(&acp::ToolCallStatus::InProgress);
                    if marker_written && in_progress {
                        started = true;
                        break;
                    }
                    if tokio::time::Instant::now() >= deadline {
                        break;
                    }
                    tokio::time::sleep(PROBE_POLL_INTERVAL).await;
                }
                assert!(
                    started,
                    "probe never reported in: start marker {} written = {}, \
                     InProgress seen = {} within {} ms — the kill probe does not \
                     match the shell this host spawns commands into",
                    markers.0.display(),
                    markers.0.exists(),
                    extract_statuses(&notifier.notifications.lock().await)
                        .contains(&acp::ToolCallStatus::InProgress),
                    PROBE_START_DEADLINE.as_millis(),
                );

                assert_eq!(
                    kill_terminal(&session_id, &tool_id).await,
                    Ok(Some(KillOutcome::Killed))
                );

                let result = handle.await.unwrap().unwrap();
                // Windows: TerminateProcess yields exit_code 1 and no signal
                // number; Unix delivers SIGKILL ("signal 9").
                #[cfg(unix)]
                assert_eq!(result.signal, Some("signal 9".to_string()));
                #[cfg(windows)]
                {
                    assert_eq!(result.signal, None, "no signal on Windows kill");
                    assert_eq!(result.exit_code, Some(1), "terminated process exit code");
                }

                // Side effects: the 30 s sleep was genuinely cut short, so the
                // post-sleep marker must not exist, while the pre-sleep one
                // must still prove the run got going.
                assert!(
                    markers.0.exists(),
                    "start marker {} missing after the kill — the probe cannot \
                     have been running when it was killed",
                    markers.0.display()
                );
                assert!(
                    !markers.1.exists(),
                    "finish marker {} exists — the sleep ran to completion, so \
                     nothing was actually interrupted by kill_terminal",
                    markers.1.display()
                );

                let statuses = extract_statuses(&notifier.notifications.lock().await);
                assert_eq!(statuses.last(), Some(&acp::ToolCallStatus::Failed));
            })
            .await;

        cleanup_probe_markers(&markers);
    }

    /// Anti-vacuity control for [`test_kill_returns_signal`].
    ///
    /// The kill test asserts the *finish* marker stays absent. That alone is
    /// also satisfied by a probe snippet this shell cannot execute at all
    /// (exit 127, no markers, nothing slept). This control runs the same
    /// snippet shape with a short sleep and no kill, and requires the sleep to
    /// complete and both markers to appear — so the absence asserted in the
    /// kill test can only come from the kill.
    #[tokio::test]
    async fn test_kill_probe_control_completes_without_kill() {
        let session_id = format!("s1-kill-ctrl-{}", std::process::id());
        let tool_id = format!("t1-kill-ctrl-{}", std::process::id());
        let markers = probe_marker_paths("kill-ctrl");
        cleanup_probe_markers(&markers);

        tokio::task::LocalSet::new()
            .run_until(async {
                let notifier = Arc::new(TestNotifier {
                    notifications: Mutex::new(vec![]),
                });
                let runner = StreamingLocalTerminalRunner {
                    notifier: notifier.clone(),
                    session_id: acp::SessionId::new(session_id),
                };

                let command = marker_probe_snippet(
                    &markers.0,
                    &markers.1,
                    "Start-Sleep -Milliseconds 300",
                    "sleep 0.3",
                );
                let result = runner.run(make_request(&tool_id, &command)).await.unwrap();

                assert_eq!(
                    result.exit_code,
                    Some(0),
                    "untouched probe must exit cleanly; output: {:?}",
                    result.combined_output
                );
                assert!(
                    markers.0.exists(),
                    "control probe must write its start marker in this shell ({})",
                    markers.0.display()
                );
                assert!(
                    markers.1.exists(),
                    "control probe must reach the post-sleep marker ({}) — if it \
                     does not, the probe snippet does not fit this shell and the \
                     kill test's 'finish marker absent' proves nothing",
                    markers.1.display()
                );
            })
            .await;

        cleanup_probe_markers(&markers);
    }

    #[tokio::test]
    async fn test_ext_create_output_wait_release() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let session_id = format!("ext-create-{}", std::process::id());

                // Direct argv spawn is POSIX-only (there is no echo.exe on
                // Windows); an empty-args snippet routes through the
                // platform shell (pwsh/cmd/Git Bash) instead.
                #[cfg(unix)]
                let id = create_terminal(
                    &session_id,
                    "echo",
                    &["hello".to_string()],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
                #[cfg(not(unix))]
                let id = create_terminal(
                    &session_id,
                    &shell_snippet("Write-Output hello", "echo hello"),
                    &[],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
                assert!(!id.is_empty());

                let status = wait_for_terminal_exit(&session_id, &id).await.unwrap();
                assert_eq!(status.exit_code, Some(0));

                let output = get_terminal_output(&session_id, &id).await.unwrap();
                assert!(output.output.contains("hello"));

                release_terminal(&session_id, &id).await;
                assert!(get_terminal_output(&session_id, &id).await.is_none());
            })
            .await;
    }

    #[tokio::test]
    async fn test_ext_release_cleans_up() {
        let markers = probe_marker_paths("ext-release");
        cleanup_probe_markers(&markers);
        tokio::task::LocalSet::new()
            .run_until(async {
                let session_id = format!("ext-release-{}", std::process::id());

                #[cfg(unix)]
                let id = create_terminal(
                    &session_id,
                    "sleep",
                    &["30".to_string()],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
                #[cfg(not(unix))]
                let id = create_terminal(
                    &session_id,
                    &marker_probe_snippet(
                        &markers.0,
                        &markers.1,
                        "Start-Sleep -Seconds 30",
                        "sleep 30",
                    ),
                    &[],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();

                tokio::time::sleep(Duration::from_millis(50)).await;

                // The registry assertions below cannot tell "released a live
                // process" from "released a process that died instantly in
                // this shell". The start marker can: it is written before the
                // 30 s sleep, so waiting for it *before* the release proves
                // the sleep really started and the release therefore landed on
                // a running terminal.
                assert!(
                    wait_for_marker(&markers.0).await,
                    "probe start marker {} never appeared, so this shell ({}) \
                     did not run the sleep snippet and the release assertions \
                     below would pass vacuously",
                    markers.0.display(),
                    cf_config::shell::detect_windows_shell().name(),
                );

                release_terminal(&session_id, &id).await;

                assert!(get_terminal_output(&session_id, &id).await.is_none());
                assert_eq!(kill_terminal(&session_id, &id).await, Ok(None));
            })
            .await;

        cleanup_probe_markers(&markers);
    }

    #[tokio::test]
    async fn test_kill_and_release_all_kills_non_bg_and_preserves_bg() {
        // One marker pair per terminal: the normal one must be killed while
        // sleeping, the backgrounded one must keep sleeping after the sweep.
        let normal_markers = probe_marker_paths("killall-normal");
        let bg_markers = probe_marker_paths("killall-bg");
        cleanup_probe_markers(&normal_markers);
        cleanup_probe_markers(&bg_markers);
        tokio::task::LocalSet::new()
            .run_until(async {
                let session_id = format!("kill-all-{}", std::process::id());

                // Create two terminals: one normal, one we'll background.
                #[cfg(unix)]
                let normal_id = create_terminal(
                    &session_id,
                    "sleep",
                    &["30".to_string()],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
                #[cfg(not(unix))]
                let normal_id = create_terminal(
                    &session_id,
                    &marker_probe_snippet(
                        &normal_markers.0,
                        &normal_markers.1,
                        "Start-Sleep -Seconds 30",
                        "sleep 30",
                    ),
                    &[],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();

                #[cfg(unix)]
                let bg_id = create_terminal(
                    &session_id,
                    "sleep",
                    &["30".to_string()],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
                #[cfg(not(unix))]
                let bg_id = create_terminal(
                    &session_id,
                    &marker_probe_snippet(
                        &bg_markers.0,
                        &bg_markers.1,
                        "Start-Sleep -Seconds 30",
                        "sleep 30",
                    ),
                    &[],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();

                // Wait for both to start.
                tokio::time::sleep(Duration::from_millis(100)).await;

                // "In the registry" does not mean "still running": a shell that
                // cannot execute the snippet exits at once and the sweep below
                // would then pass without ever killing a live process. Both
                // start markers are written before the 30 s sleep, so waiting
                // for them here (still before any kill) proves both terminals
                // were observed alive in this shell.
                assert!(
                    wait_for_marker(&normal_markers.0).await,
                    "normal terminal's probe start marker {} never appeared, so \
                     this shell ({}) did not run the sleep snippet and the \
                     kill-all assertions below would pass vacuously",
                    normal_markers.0.display(),
                    cf_config::shell::detect_windows_shell().name(),
                );
                assert!(
                    wait_for_marker(&bg_markers.0).await,
                    "backgrounded terminal's probe start marker {} never \
                     appeared, so this shell ({}) did not run the sleep snippet \
                     and the kill-all assertions below would pass vacuously",
                    bg_markers.0.display(),
                    cf_config::shell::detect_windows_shell().name(),
                );

                // Mark one as backgrounded.
                background_terminal(&session_id, &bg_id).await;

                // Sanity: both are in the registry.
                assert!(get_terminal_output(&session_id, &normal_id).await.is_some());
                assert!(get_terminal_output(&session_id, &bg_id).await.is_some());

                // Kill all non-backgrounded terminals for the session.
                kill_and_release_all_for_session(&session_id).await;

                // Normal terminal should be gone.
                assert!(
                    get_terminal_output(&session_id, &normal_id).await.is_none(),
                    "non-backgrounded terminal should be removed from registry"
                );

                // Backgrounded terminal should still be present.
                assert!(
                    get_terminal_output(&session_id, &bg_id).await.is_some(),
                    "backgrounded terminal should remain in registry"
                );

                // Clean up: release the backgrounded terminal so the test doesn't leak.
                release_terminal(&session_id, &bg_id).await;
            })
            .await;

        cleanup_probe_markers(&normal_markers);
        cleanup_probe_markers(&bg_markers);
    }

    /// Verify that `ProcessSession` (setsid) prevents child processes from
    /// opening `/dev/tty`. After setsid(), the child has no controlling
    /// terminal, so `open("/dev/tty")` must fail with ENXIO.
    #[tokio::test]
    #[cfg(unix)]
    async fn test_child_cannot_open_dev_tty() {
        // Skip in CI / environments without a controlling terminal.
        if std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/tty")
            .is_err()
        {
            eprintln!("skipping: no controlling terminal");
            return;
        }

        let session_id = format!("tty-detach-{}", std::process::id());
        let tool_id = format!("tty-detach-tool-{}", std::process::id());

        let notifier = Arc::new(TestNotifier {
            notifications: Mutex::new(vec![]),
        });
        let runner = StreamingLocalTerminalRunner {
            notifier: notifier.clone(),
            session_id: acp::SessionId::new(session_id),
        };

        let result = runner
            .run(make_request(
                &tool_id,
                "(exec 3>/dev/tty && echo ATTACHED || echo DETACHED) 2>/dev/null",
            ))
            .await
            .unwrap();

        assert_eq!(
            result.combined_output.trim(),
            "DETACHED",
            "child process should not be able to open /dev/tty after setsid()"
        );
    }

    /// `kill_terminal` must reclaim the whole spawned tree, not just the
    /// outermost `bash.exe`: after a `Killed` outcome neither the shell nor the
    /// `sleep` it blocks on may survive in the MSYS `/proc` table.
    ///
    /// Guarded twice against passing vacuously. The probe has to *write its
    /// start marker* (so the snippet really ran in this shell, and something
    /// was alive when the kill landed), and the feature string has to be *found
    /// alive before* the kill — an empty `/proc` scan would otherwise satisfy
    /// "no process left" without any reap having happened. After the kill only
    /// pids that were already alive before it count as survivors, so the
    /// scan's own short-lived shell can never turn a clean reap red.
    #[tokio::test]
    async fn test_kill_reaps_process_tree() {
        let session_id = format!("s1-reap-{}", std::process::id());
        let tool_id = format!("t1-reap-{}", std::process::id());
        let markers = probe_marker_paths("reap");
        cleanup_probe_markers(&markers);
        // The tag itself is the needle, with a sentinel on both sides so a
        // pid or timestamp in some unrelated command line cannot alias it.
        let needle = format!("qidi-reap-{}-sentinel", std::process::id());

        tokio::task::LocalSet::new()
            .run_until(async {
                let notifier = Arc::new(TestNotifier {
                    notifications: Mutex::new(vec![]),
                });
                let session_id_clone = session_id.clone();
                let tool_id_clone = tool_id.clone();
                let runner = StreamingLocalTerminalRunner {
                    notifier: notifier.clone(),
                    session_id: acp::SessionId::new(session_id_clone),
                };

                // The feature string rides on `sleep`'s own argv, not on
                // `echo`'s: the shell execs into the foreground `sleep 30
                // <tag>`, so both the interpreter the terminal spawned and the
                // child it blocks on carry the tag in `/proc`.
                let command = marker_probe_snippet(
                    &markers.0,
                    &markers.1,
                    &format!("Start-Sleep -Seconds 30; Write-Host {needle}"),
                    &format!("sleep 30 {needle}; sleep 30"),
                );
                let handle = tokio::task::spawn_local(async move {
                    runner.run(make_request(&tool_id_clone, &command)).await
                });

                assert!(
                    wait_for_marker(&markers.0).await,
                    "probe never wrote its start marker {} — the kill probe does \
                     not match the shell this host spawns commands into",
                    markers.0.display()
                );
                let before_kill = wait_for_pids_with_cmdline(&needle, PROBE_VISIBLE_DEADLINE).await;
                assert!(
                    !before_kill.is_empty(),
                    "feature string {needle:?} is not visible in MSYS /proc before \
                     the kill — the survival check would be vacuous"
                );

                assert_eq!(
                    kill_terminal(&session_id, &tool_id).await,
                    Ok(Some(KillOutcome::Killed))
                );

                let is_survivor = |pids: &[u32]| -> Vec<u32> {
                    pids.iter()
                        .copied()
                        .filter(|pid| before_kill.contains(pid))
                        .collect()
                };
                let deadline = tokio::time::Instant::now() + REAP_OBSERVE_DEADLINE;
                let mut survivors = is_survivor(&pids_with_cmdline(&needle));
                while !survivors.is_empty() && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(PROBE_POLL_INTERVAL).await;
                    survivors = is_survivor(&pids_with_cmdline(&needle));
                }
                assert!(
                    survivors.is_empty(),
                    "processes {survivors:?} (alive before the kill: {before_kill:?}) \
                     still matched {needle:?} {} ms after kill_terminal reported \
                     Killed — the tree was not reaped",
                    REAP_OBSERVE_DEADLINE.as_millis()
                );

                // The kill cut the sleeps short, so the post-sleep marker must
                // be absent, and the command must not look successful.
                let result = handle.await.unwrap().unwrap();
                assert!(
                    !markers.1.exists(),
                    "finish marker {} exists — the sleeps ran to completion",
                    markers.1.display()
                );
                assert_eq!(
                    result.exit_code,
                    Some(1),
                    "killed command should not exit cleanly; output: {:?}",
                    result.combined_output
                );
            })
            .await;

        cleanup_probe_markers(&markers);
    }

    /// Verify that process group kill still works after switching from
    /// ProcessGroup::leader() to ProcessSession. A parent shell spawns
    /// a background child; killing the terminal should reap both.
    #[tokio::test]
    async fn test_process_group_kill_with_session() {
        let markers = probe_marker_paths("pgkill");
        cleanup_probe_markers(&markers);
        tokio::task::LocalSet::new()
            .run_until(async {
                let session_id = format!("pgkill-{}", std::process::id());
                let tool_id = format!("pgkill-tool-{}", std::process::id());

                let notifier = Arc::new(TestNotifier {
                    notifications: Mutex::new(vec![]),
                });
                let session_id_clone = session_id.clone();
                let tool_id_clone = tool_id.clone();
                let runner = StreamingLocalTerminalRunner {
                    notifier: notifier.clone(),
                    session_id: acp::SessionId::new(session_id_clone),
                };

                let command = process_group_marker_probe_command(&markers.0, &markers.1);
                let handle = tokio::task::spawn_local(async move {
                    runner.run(make_request(&tool_id_clone, &command)).await
                });

                // Wait for the process to start.
                let mut attempts = 0;
                loop {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    let statuses = extract_statuses(&notifier.notifications.lock().await);
                    if statuses.contains(&acp::ToolCallStatus::InProgress) {
                        break;
                    }
                    attempts += 1;
                    assert!(attempts < 40, "process did not start in time");
                }

                // Wait until the probe has actually reached its sleep. The
                // `InProgress` status above only proves the child was spawned;
                // it can be reported before the shell has run the first
                // `echo`, so killing on it alone would sometimes cut the probe
                // down before it wrote `start` — making the side-effect
                // assertions below fail for a reason that has nothing to do
                // with process-group kill. Waiting for `start` first is what
                // makes "the sleep was running when the kill landed" true by
                // construction, so the `finish` assertion below then proves the
                // kill cut it short.
                assert!(
                    wait_for_marker(&markers.0).await,
                    "start marker {} still missing {} s after the process was \
                     reported in progress ({}), so the group probe never ran in \
                     this shell and there is nothing to kill",
                    markers.0.display(),
                    MARKER_VISIBLE_DEADLINE.as_secs(),
                    cf_config::shell::detect_windows_shell().name(),
                );

                // Kill — should reap the whole process group.
                assert_eq!(
                    kill_terminal(&session_id, &tool_id).await,
                    Ok(Some(KillOutcome::Killed))
                );

                let result = handle.await.unwrap().unwrap();
                // Windows: TerminateProcess -> exit_code 1, no signal number.
                #[cfg(unix)]
                assert!(
                    result.signal.is_some(),
                    "process should have been killed by signal"
                );
                #[cfg(windows)]
                assert_eq!(result.exit_code, Some(1), "group-killed exit code");

                // Side effect: the kill must have cut the sleep short. The
                // start marker was already awaited before the kill, so this
                // half is exactly the "was it interrupted" question; a snippet
                // the shell could not execute is ruled out by the awaited
                // start above and by
                // [`test_process_group_probe_control_completes_without_kill`].
                assert!(
                    !wait_for_marker(&markers.1).await,
                    "finish marker {} appeared — the 600 s sleep ran to \
                     completion, so nothing was interrupted by the group kill",
                    markers.1.display()
                );
            })
            .await;

        cleanup_probe_markers(&markers);
    }

    /// Anti-vacuity control for [`test_process_group_kill_with_session`].
    ///
    /// That test asserts the *finish* marker stays absent, which a snippet the
    /// shell cannot execute would also satisfy. This control runs the same
    /// probe shape with a 0.3 s sleep and no kill, in the same runner, and
    /// requires the sleep to complete and both markers to appear — so the
    /// absence in the kill test can only come from the kill.
    #[tokio::test]
    async fn test_process_group_probe_control_completes_without_kill() {
        let markers = probe_marker_paths("pgkill-ctrl");
        cleanup_probe_markers(&markers);

        tokio::task::LocalSet::new()
            .run_until(async {
                let session_id = format!("pgkill-ctrl-{}", std::process::id());
                let tool_id = format!("pgkill-ctrl-tool-{}", std::process::id());
                let notifier = Arc::new(TestNotifier {
                    notifications: Mutex::new(vec![]),
                });
                let runner = StreamingLocalTerminalRunner {
                    notifier: notifier.clone(),
                    session_id: acp::SessionId::new(session_id),
                };

                let command = process_group_control_probe_command(&markers.0, &markers.1);
                let result = runner.run(make_request(&tool_id, &command)).await.unwrap();
                assert_eq!(
                    result.exit_code,
                    Some(0),
                    "untouched group probe must exit cleanly; output: {:?}",
                    result.combined_output
                );

                assert!(
                    markers.0.exists(),
                    "control probe must write its start marker in this shell ({})",
                    markers.0.display()
                );
                assert!(
                    markers.1.exists(),
                    "control probe must reach the post-sleep marker ({}) — if it \
                     does not, the group probe does not fit this shell and the \
                     kill test's 'finish marker absent' proves nothing",
                    markers.1.display()
                );
            })
            .await;

        cleanup_probe_markers(&markers);
    }

    #[tokio::test]
    async fn test_kill_and_release_all_noop_for_other_sessions() {
        let markers = probe_marker_paths("killall-other");
        cleanup_probe_markers(&markers);
        tokio::task::LocalSet::new()
            .run_until(async {
                let session_a = format!("kill-all-a-{}", std::process::id());
                let session_b = format!("kill-all-b-{}", std::process::id());

                // Create a terminal in session B.
                #[cfg(unix)]
                let id_b = create_terminal(
                    &session_b,
                    "sleep",
                    &["30".to_string()],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
                #[cfg(not(unix))]
                let id_b = create_terminal(
                    &session_b,
                    &marker_probe_snippet(
                        &markers.0,
                        &markers.1,
                        "Start-Sleep -Seconds 30",
                        "sleep 30",
                    ),
                    &[],
                    HashMap::new(),
                    None,
                    None,
                )
                .await
                .unwrap();

                tokio::time::sleep(Duration::from_millis(50)).await;

                // Being in the registry is not the same as still running, so
                // "untouched" below could hold trivially if the shell had
                // exited at once. The start marker is written before the 30 s
                // sleep; waiting for it (before any kill) proves session B's
                // terminal was really sleeping when session A was swept.
                assert!(
                    wait_for_marker(&markers.0).await,
                    "session B probe start marker {} never appeared, so this \
                     shell ({}) did not run the sleep snippet and the \
                     'untouched' assertion below would pass vacuously",
                    markers.0.display(),
                    cf_config::shell::detect_windows_shell().name(),
                );

                // Kill all for session A (different session).
                kill_and_release_all_for_session(&session_a).await;

                // Session B terminal should be untouched.
                assert!(
                    get_terminal_output(&session_b, &id_b).await.is_some(),
                    "terminals in other sessions should not be affected"
                );

                // Clean up.
                release_terminal(&session_b, &id_b).await;
            })
            .await;

        cleanup_probe_markers(&markers);
    }
}
