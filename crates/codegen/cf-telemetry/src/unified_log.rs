//! Centralized unified log for cross-component session observability.
//!
//! Shell writes directly via [`emit()`]. Pager and desktop forward entries
//! over ACP (`x.ai/log` notifications); shell receives them in
//! [`ingest_client_entries()`] and writes on their behalf.
//!
//! # Async bounded writer
//!
//! Hot-path calls (`emit`/`info`/`warn`/`error`/`debug`/
//! `ingest_client_entries`) never touch the filesystem and never take a
//! global lock: each call serializes + secret-scrubs its bytes and
//! `try_send`s them over a bounded channel ([`CHANNEL_CAPACITY`] slots). When
//! the channel is full the message is dropped and counted in
//! [`WriterHealthSnapshot::dropped_messages`] — producers are never blocked,
//! because this is a best-effort diagnostic log.
//!
//! A dedicated OS thread (`unified-log-writer`) performs all filesystem work.
//! It drains up to [`MAX_BATCH`] queued messages and coalesces them into a
//! single `write_all` + `flush`. No log handle outlives a batch: each batch
//! opens a fresh append handle under a cross-process sidecar lock
//! (`unified.jsonl.lock`), so a trim performed by another qidi process can
//! never leave this process writing through a stale handle — the failure the
//! old persistent-handle writer had. [`flush()`] enqueues a `Flush` command
//! with a oneshot ack and waits until the writer thread confirms the bytes
//! hit disk (or a ~2s deadline expires);
//! [`snapshot_log()`]/[`snapshot_session_log()`] go through it so readers
//! observe everything queued so far. [`writer_health()`] exposes the
//! counters for diagnostics.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, LazyLock, OnceLock};
#[cfg(test)]
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};

// Windows natives for the atomic log replacement (U-3) — spelled out here
// rather than pulled from `windows-sys` because adding that target-specific
// dependency means touching `Cargo.toml`. The signature and link target are
// exactly what `windows-sys 0.59` ships for
// `Win32::Storage::FileSystem::ReplaceFileW` (kernel32.dll), so swapping in
// the crate later is a one-line change plus deleting this block.
//
// `ReplaceFileW` rather than `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`: probed
// on this machine (2026-11-25) and a `MoveFileExW` replacement is refused
// with `ERROR_ACCESS_DENIED` whenever the destination has *any* open handle —
// including one opened with `FILE_SHARE_DELETE` — while `ReplaceFileW`
// succeeds in exactly that state (and with a reader handle open too).
// `std::fs::rename` also appears to succeed there, but only because the
// standard library falls back to renaming the destination aside, i.e. the
// same path-missing window this fix removes. `ReplaceFileW`'s failure shapes
// are the ones [`replace_path`] needs: a missing temp file (os error 2) and a
// destination held without delete sharing (os error 32) both return failure
// with the target content untouched and the temp file still on disk.
//
// Plain `//` comments (not `///`) above the extern block: a doc comment here
// is attached to the `cfg(windows)` import/declaration and triggers the
// `unused_doc_comments` warning.
#[cfg(windows)]
#[allow(non_snake_case)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn ReplaceFileW(
        lpreplacedfilename: *const u16,
        lpreplacementfilename: *const u16,
        lpbackupfilename: *const u16,
        dwreplaceflags: u32,
        lpexclude: *const core::ffi::c_void,
        lpreserved: *const core::ffi::c_void,
    ) -> i32;
}

// `WinBase.h` `REPLACEFILE_*` / `FILE_SHARE_*` values used by [`replace_path`]
// and [`open_append`]. Verified against this machine's kernel32 on 2026-11-25:
// an undefined flag bit is rejected with `ERROR_INVALID_PARAMETER`, and only
// `FILE_SHARE_DELETE` lets a replacement land on an open file.
#[cfg(windows)]
const REPLACEFILE_WRITE_THROUGH: u32 = 0x1;
#[cfg(windows)]
const FILE_SHARE_READ: u32 = 0x1;
#[cfg(windows)]
const FILE_SHARE_WRITE: u32 = 0x2;
#[cfg(windows)]
const FILE_SHARE_DELETE: u32 = 0x4;

use cf_config::grok_home;

/// Binary version stamped into every log entry. Set once at startup via
/// [`set_version()`]; entries emitted before that get `None`.
static VERSION: OnceLock<String> = OnceLock::new();

/// Register the binary version (e.g. shell's `CARGO_PKG_VERSION`).
/// Call once at startup; subsequent calls are no-ops.
pub fn set_version(ver: &str) {
    let _ = VERSION.set(ver.to_owned());
}

pub const LOG_DIR: &str = "logs";
const LOG_FILE: &str = "unified.jsonl";
pub const MAX_SIZE: u64 = 5 * 1024 * 1024; // 5 MB

/// ACP method name for unified log notifications.
pub const LOG_METHOD: &str = "x.ai/log";

// ---------------------------------------------------------------------------
// Log entry types (wire format — do not change without a compatibility plan)
// ---------------------------------------------------------------------------

/// Log level for a unified log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display, Serialize, Deserialize)]
#[strum(serialize_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

/// Component that produced a log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display, Serialize, Deserialize)]
pub enum LogSource {
    #[strum(serialize = "shell")]
    #[serde(rename = "shell")]
    Shell,
    #[strum(serialize = "grok-pager")]
    #[serde(rename = "grok-pager")]
    GrokPager,
    #[strum(serialize = "grok-desktop")]
    #[serde(rename = "grok-desktop")]
    GrokDesktop,
}

/// A single unified log entry, written as one JSONL line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    /// RFC 3339 timestamp (millisecond precision, UTC).
    pub ts: String,
    /// Component that produced the entry.
    pub src: LogSource,
    /// OS process id of the producer. Critical for cross-process trace
    /// reconstruction because shell/pager/desktop all append to the same
    /// `unified.jsonl`, so multiple shell processes' lines interleave
    /// indistinguishably without it.
    ///
    /// `Option<u32>` is for wire compatibility only -- shell, pager, and
    /// desktop all stamp `Some(std::process::id())` at emit time. A
    /// `None` here means the entry came from an older client/server that
    /// predates this field; current code never emits one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Binary version (e.g. `"0.1.211"`). Stamped by [`set_version()`]
    /// at startup so stale zombie processes are identifiable in logs.
    /// `None` for entries from older binaries that predate this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ver: Option<String>,
    /// Log level.
    pub lvl: LogLevel,
    /// Session ID, if one exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sid: Option<String>,
    /// Human-readable message.
    pub msg: String,
    /// Structured context fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ctx: Option<serde_json::Value>,
}

/// Wire format for the `x.ai/log` ACP notification params.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogNotificationParams {
    /// Source component identifier.
    pub src: LogSource,
    pub entries: Vec<ClientLogEntry>,
}

/// Entry as sent by a client (no `src` field -- shell stamps it).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientLogEntry {
    pub ts: String,
    /// Client process id. Stamped by the client when the entry is
    /// created; preserved through ACP forwarding so the on-disk log
    /// reflects the originating process.
    ///
    /// Optional only for wire compatibility with clients that predate
    /// this field; in-tree clients always populate it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Binary version. Optional for wire compatibility with older clients.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ver: Option<String>,
    pub lvl: LogLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sid: Option<String>,
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ctx: Option<serde_json::Value>,
}

// ---------------------------------------------------------------------------
// Async writer
// ---------------------------------------------------------------------------

/// Bounded channel depth between producers and the writer thread. When full,
/// new messages are dropped (and counted) rather than blocking producers.
const CHANNEL_CAPACITY: usize = 1024;

/// Max messages coalesced into a single `write_all` + `flush` per wakeup.
const MAX_BATCH: usize = 64;

/// How long [`flush()`] waits for the writer thread before giving up.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

/// How long one batch waits for the cross-process sidecar lock before it
/// fails with a `write_error`. The wait must cover a competitor that grabbed
/// the lock and is in the middle of a 5 MB read + half write, hence seconds
/// rather than milliseconds.
const LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Poll interval while waiting for the sidecar lock (matches
/// [`request_flush`]'s retry cadence).
const LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(2);

/// Suffix appended to the log file name for the cross-process lock sidecar:
/// `unified.jsonl` -> `unified.jsonl.lock`.
const LOCK_FILE_SUFFIX: &str = ".lock";

/// Observability counters shared between producers and the writer thread.
/// All fields are independent monotonic gauges read with `Relaxed` ordering:
/// they exist for diagnostics, not synchronization.
#[derive(Default)]
struct HealthCounters {
    /// Cumulative bytes handed to the log file.
    written_bytes: AtomicU64,
    /// Messages dropped because the bounded channel was full.
    dropped_messages: AtomicU64,
    /// Failed sidecar-lock acquisition, sidecar/log open, write, flush, or
    /// success-path unlock, plus a writer that is unavailable. Exactly one
    /// increment per failed batch.
    write_errors: AtomicU64,
    /// Failed trim attempts (initial open, temp write, or replace) and a
    /// failed initial-trim unlock. A failed trim alone does not fail a batch.
    trim_errors: AtomicU64,
    /// Flush commands completed by the writer thread.
    flushes: AtomicU64,
}

impl HealthCounters {
    fn new() -> Self {
        Self::default()
    }

    fn snapshot(&self, capacity: usize) -> WriterHealthSnapshot {
        WriterHealthSnapshot {
            written_bytes: self.written_bytes.load(Ordering::Relaxed),
            dropped_messages: self.dropped_messages.load(Ordering::Relaxed),
            write_errors: self.write_errors.load(Ordering::Relaxed),
            trim_errors: self.trim_errors.load(Ordering::Relaxed),
            flushes: self.flushes.load(Ordering::Relaxed),
            capacity,
        }
    }
}

/// Point-in-time view of the unified log writer's health.
///
/// Returned by [`writer_health()`]; intended for diagnostics and shutdown
/// reporting (e.g. "did the process exit with a healthy log writer?").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriterHealthSnapshot {
    /// Cumulative bytes written to the log file.
    pub written_bytes: u64,
    /// Messages dropped because the bounded channel was full.
    pub dropped_messages: u64,
    /// Write/flush failures observed by the writer thread.
    pub write_errors: u64,
    /// Trim failures observed by the writer thread.
    pub trim_errors: u64,
    /// Flush commands completed by the writer thread.
    pub flushes: u64,
    /// Bounded channel capacity, in messages.
    pub capacity: usize,
}

/// One unit of work for the writer thread. `Append` carries already
/// serialized + secret-scrubbed bytes (one or more complete JSONL lines);
/// `Flush` carries a oneshot-style ack channel.
enum WriterMsg {
    Append(Vec<u8>),
    Flush(SyncSender<bool>),
}

// ---------------------------------------------------------------------------
// Cross-process sidecar lock
// ---------------------------------------------------------------------------

/// Sidecar lock path for `path`: `unified.jsonl` -> `unified.jsonl.lock`.
///
/// The sidecar file is persistent (it is never deleted): deleting it could
/// let two processes lock two different files that were momentarily the same
/// path. The OS drops the lock itself when the local lock handle closes or
/// the process exits.
fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(LOCK_FILE_SUFFIX);
    path.with_file_name(name)
}

/// Open (creating if needed) the sidecar lock file for read + write.
///
/// Read + write rather than create-only: `File::try_lock` only needs an open
/// handle, but pinning read + write matches the sidecar's role as a stable
/// rendezvous point and fails loudly (instead of silently succeeding on an
/// unwritable log directory) the moment the rendezvous becomes unusable.
fn open_lock_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(path)
}

/// Acquire the exclusive sidecar lock, polling every [`LOCK_RETRY_INTERVAL`]
/// until `timeout` elapses.
///
/// `Err(())` covers both the deadline expiring and any non-`WouldBlock`
/// error; both count one `write_error` / `trim_error` at the call site.
fn try_lock_with_timeout(lock: &File, timeout: Duration) -> Result<(), ()> {
    let deadline = Instant::now() + timeout;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(());
                }
                std::thread::sleep(LOCK_RETRY_INTERVAL);
            }
            Err(std::fs::TryLockError::Error(_)) => return Err(()),
        }
    }
}

/// RAII holder for the sidecar lock.
///
/// The explicit success-path unlock is [`LockGuard::unlock`]. Every early
/// failure returns with the guard still armed, and `Drop` then attempts one
/// best-effort unlock whose error is swallowed: the batch is already counted
/// as failed, and dropping the handle releases the OS lock anyway, so the
/// next batch simply opens a fresh sidecar handle.
struct LockGuard {
    /// `Some` until the lock is released; dropping it releases the OS lock
    /// even when a reported unlock fails.
    file: Option<File>,
}

impl LockGuard {
    fn new(file: File) -> Self {
        Self { file: Some(file) }
    }

    fn file(&self) -> &File {
        self.file
            .as_ref()
            .expect("lock guard always holds a handle until unlocked")
    }

    /// Explicit unlock for the success path. Taking the handle first means
    /// the later `Drop` is a no-op, and even a failed unlock still releases
    /// the OS lock when this local handle goes out of scope.
    fn unlock(&mut self) -> std::io::Result<()> {
        let Some(file) = self.file.take() else {
            return Ok(());
        };
        #[cfg(test)]
        {
            if take_injected_failure(InjectedFailure::Unlock) {
                return Err(std::io::Error::other("injected unlock failure"));
            }
        }
        file.unlock()
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            #[cfg(test)]
            {
                if take_injected_failure(InjectedFailure::Unlock) {
                    // Simulated failure: dropping `file` still releases the
                    // OS lock, and the already-failing batch must not count
                    // a second error here.
                    return;
                }
            }
            let _ = file.unlock();
        }
    }
}

// Test-only fault injection for the deterministic failure-path tests. Each
// kind is consumed by the next matching operation on the same test thread,
// so counter assertions stay exact even though surfaces like a full disk or
// a wedged flush are not reproducible on demand.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InjectedFailure {
    Write,
    Flush,
    Trim,
    Unlock,
}

#[cfg(test)]
thread_local! {
    static INJECTED_FAILURES: std::cell::RefCell<Vec<InjectedFailure>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn inject_failure(kind: InjectedFailure) {
    INJECTED_FAILURES.with(|pending| pending.borrow_mut().push(kind));
}

#[cfg(test)]
fn take_injected_failure(kind: InjectedFailure) -> bool {
    INJECTED_FAILURES.with(|pending| {
        let mut pending = pending.borrow_mut();
        match pending.iter().position(|probe| *probe == kind) {
            Some(index) => {
                pending.remove(index);
                true
            }
            None => false,
        }
    })
}

#[cfg(test)]
fn injected_failure_pending(kind: InjectedFailure) -> bool {
    INJECTED_FAILURES.with(|pending| pending.borrow().contains(&kind))
}

/// Append `buf` to the batch's fresh handle. Split out only so the
/// deterministic write-failure test can substitute an error result on the
/// same thread; production behavior is plain [`File::write_all`].
fn write_attempt(file: &mut File, buf: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    {
        if take_injected_failure(InjectedFailure::Write) {
            return Err(std::io::Error::other("injected write failure"));
        }
    }
    file.write_all(buf)
}

/// Flush the batch's fresh handle; same test seam as [`write_attempt`].
fn flush_attempt(file: &mut File) -> std::io::Result<()> {
    #[cfg(test)]
    {
        if take_injected_failure(InjectedFailure::Flush) {
            return Err(std::io::Error::other("injected flush failure"));
        }
    }
    file.flush()
}

/// [`trim_file`] with the same test seam as [`write_attempt`].
fn trim_attempt(path: &Path) -> bool {
    #[cfg(test)]
    {
        if take_injected_failure(InjectedFailure::Trim) {
            return false;
        }
    }
    trim_file(path)
}

/// The writer thread's private bookkeeping. **No log-file handle survives a
/// batch**: every [`LogWriterCore::write_batch`] opens a fresh
/// `unified.jsonl` append handle under the cross-process sidecar lock and
/// drops it before returning. Another qidi process trimming the log replaces
/// the file on disk, which would strand any handle held across batches — the
/// per-batch handle makes that failure mode structurally impossible.
struct LogWriterCore {
    path: PathBuf,
    /// Bytes appended to the file since the last trim (drives the trim
    /// threshold). Updated per batch and re-read from `file_size` after every
    /// successful trim.
    written: u64,
    /// Trim once `written` reaches this. Advanced after every trim attempt
    /// (success or failure) so a persistently failing trim backs off instead
    /// of spinning on every batch.
    next_trim_at: u64,
    max_size: u64,
    health: Arc<HealthCounters>,
    /// Bounded wait for the sidecar lock inside one batch (see
    /// [`try_lock_with_timeout`]).
    lock_timeout: Duration,
}

/// Open the unified log for appending, with the sharing modes the trim path
/// needs to be able to replace it.
///
/// On Windows replacing an *existing* destination needs delete access to that
/// destination, and the call is refused while any handle holds the file without
/// `FILE_SHARE_DELETE` — measured as `ERROR_SHARING_VIOLATION` (os error 32) for
/// `ReplaceFileW`, `ERROR_ACCESS_DENIED` (5) for `MoveFileExW`. The trimmer is
/// exactly such a holder, so every append open goes through here and pins
/// read+write+delete sharing explicitly rather than relying on whatever the
/// standard library happens to default to. Each handle lives for exactly one
/// batch (see [`LogWriterCore::write_batch`]); no handle is ever held across a
/// trim, so no batch can write through a file object that a competing process
/// just replaced.
fn open_append(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    opts.open(path)
}

impl LogWriterCore {
    fn open(path: &Path, max_size: u64, health: Arc<HealthCounters>) -> Option<Self> {
        Self::open_with_lock_timeout(path, max_size, health, LOCK_WAIT_TIMEOUT)
    }

    /// [`LogWriterCore::open`] with an overridable lock wait. The timeout is
    /// a plain field so the deterministic lock-contention tests can drive the
    /// deadline down without waiting out the production two seconds.
    fn open_with_lock_timeout(
        path: &Path,
        max_size: u64,
        health: Arc<HealthCounters>,
        lock_timeout: Duration,
    ) -> Option<Self> {
        if let Some(parent) = path.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            tracing::warn!("[unified_log] failed to create log dir: {e}");
            return None;
        }

        let mut size = file_size(path);
        if size >= max_size {
            // Best-effort locked trim at startup. No batch has been written
            // yet here, so a failure keeps the on-disk size, counts a
            // trim_error, and leaves the backoff to the caller — never a
            // write_error, because initial open is not a write.
            size = Self::trim_at_open(path, &health, lock_timeout);
        }

        Some(LogWriterCore {
            path: path.to_path_buf(),
            written: size,
            next_trim_at: size + max_size,
            max_size,
            health,
            lock_timeout,
        })
    }

    /// Locked best-effort trim for the initial open; returns the resulting
    /// on-disk size, which the caller adopts as `written`.
    fn trim_at_open(path: &Path, health: &HealthCounters, lock_timeout: Duration) -> u64 {
        let lock_file = match open_lock_file(&lock_path(path)) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!("[unified_log] initial trim: cannot open lock file: {e}");
                health.trim_errors.fetch_add(1, Ordering::Relaxed);
                return file_size(path);
            }
        };
        let mut guard = LockGuard::new(lock_file);
        if try_lock_with_timeout(guard.file(), lock_timeout).is_err() {
            tracing::warn!("[unified_log] initial trim: could not acquire the log lock");
            health.trim_errors.fetch_add(1, Ordering::Relaxed);
            return file_size(path);
        }
        let trim_ok = trim_attempt(path);
        if !trim_ok {
            health.trim_errors.fetch_add(1, Ordering::Relaxed);
        }
        let size = file_size(path);
        if guard.unlock().is_err() && trim_ok {
            // The trim itself succeeded; only the unlock surface failed.
            // Count it as a trim error (initial open never counts write
            // errors) and keep the successful trim bookkeeping.
            health.trim_errors.fetch_add(1, Ordering::Relaxed);
        }
        size
    }

    /// Write one coalesced batch to the file, flushing to disk when the batch
    /// carried a `Flush` command, then trimming if the size budget was crossed.
    ///
    /// The batch is the unit of cross-process exclusion: it opens the sidecar
    /// lock itself, opens a fresh append handle **under the lock**, writes,
    /// flushes, trims, then unlocks and drops the handle. A trim by another
    /// qidi process therefore cannot interleave with this write, and a handle
    /// replaced by such a trim is never used for a later batch.
    ///
    /// Returns whether every requested step succeeded. A failed trim alone
    /// does not fail the batch: it counts `trim_errors` and backs off, because
    /// the bytes are on the same on-disk file either way.
    fn write_batch(&mut self, buf: &[u8], need_flush: bool) -> bool {
        // 1. Fresh sidecar handle for this batch only.
        let lock_file = match open_lock_file(&lock_path(&self.path)) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!("[unified_log] failed to open log lock file: {e}");
                self.health.write_errors.fetch_add(1, Ordering::Relaxed);
                return false;
            }
        };
        let mut guard = LockGuard::new(lock_file);

        // 2. Exclusive cross-process lock with a bounded wait.
        if try_lock_with_timeout(guard.file(), self.lock_timeout).is_err() {
            tracing::warn!(
                "[unified_log] timed out after {:?} waiting for the log lock",
                self.lock_timeout
            );
            self.health.write_errors.fetch_add(1, Ordering::Relaxed);
            return false;
        }

        // 3. Fresh append handle, under the lock, for this batch only.
        let mut file = match open_append(&self.path) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!("[unified_log] failed to open log file: {e}");
                self.health.write_errors.fetch_add(1, Ordering::Relaxed);
                return false;
            }
        };

        // 4. Bytes first; a failed write fails the batch before any flush.
        if !buf.is_empty() {
            if let Err(e) = write_attempt(&mut file, buf) {
                tracing::warn!("[unified_log] write failed: {e}");
                self.health.write_errors.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            // Counted before any flush: these bytes are on their way to disk
            // even if the flush below fails.
            let len = buf.len() as u64;
            self.written += len;
            self.health.written_bytes.fetch_add(len, Ordering::Relaxed);
        }

        // 5. Caller-requested flush.
        let mut flushed = false;
        if need_flush {
            if let Err(e) = flush_attempt(&mut file) {
                tracing::warn!("[unified_log] flush failed: {e}");
                self.health.write_errors.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            flushed = true;
        }

        // 6. Flush before trimming, even when the caller asked for no flush.
        if self.written >= self.next_trim_at {
            if !flushed && let Err(e) = flush_attempt(&mut file) {
                tracing::warn!("[unified_log] pre-trim flush failed, skipping trim: {e}");
                self.health.write_errors.fetch_add(1, Ordering::Relaxed);
                return false;
            }

            // 7. Trim under the lock. A failed trim backs off instead of
            // failing the batch; `unlock` below still decides the result.
            if trim_attempt(&self.path) {
                self.written = file_size(&self.path);
            } else {
                self.health.trim_errors.fetch_add(1, Ordering::Relaxed);
            }
            self.next_trim_at = self.written + self.max_size;
        }

        // 8. Explicit unlock decides the success path. A failed unlock counts
        // a write_error and fails the batch; the OS lock is still released
        // when the local handle drops and the next batch opens a fresh one.
        if let Err(e) = guard.unlock() {
            tracing::warn!("[unified_log] failed to unlock log lock file: {e}");
            self.health.write_errors.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// Producers only hold the channel sender and health counters; the file and
/// all filesystem work belong to the writer thread.
struct WriterHandle {
    tx: SyncSender<WriterMsg>,
    health: Arc<HealthCounters>,
    capacity: usize,
}

static WRITER: LazyLock<WriterHandle> =
    LazyLock::new(|| make_writer_handle(log_path, MAX_SIZE, LogWriterCore::open));

/// Test seam: production and tests share the same writer-thread open path.
type OpenFn = fn(&Path, u64, Arc<HealthCounters>) -> Option<LogWriterCore>;

/// Build the bounded channel, health counters, and writer thread. Path
/// resolution and open both happen on the writer thread, so the first
/// producer performs no filesystem work. Spawn failure drops `rx`, making
/// producers count `write_errors` instead of panicking.
fn make_writer_handle(
    path: impl FnOnce() -> PathBuf + Send + 'static,
    max_size: u64,
    open: OpenFn,
) -> WriterHandle {
    let (tx, rx) = mpsc::sync_channel(CHANNEL_CAPACITY);
    let health = Arc::new(HealthCounters::new());
    let handle_health = Arc::clone(&health);
    if std::thread::Builder::new()
        .name("unified-log-writer".to_string())
        .spawn(move || {
            let path = path();
            writer_loop(rx, health, path, max_size, open)
        })
        .is_err()
    {
        tracing::warn!("[unified_log] failed to spawn writer thread; entries will be dropped");
    }
    WriterHandle {
        tx,
        health: handle_health,
        capacity: CHANNEL_CAPACITY,
    }
}

/// Test helper with the same writer-thread open semantics as production.
#[cfg(test)]
fn spawn_writer_thread(
    rx: Receiver<WriterMsg>,
    path: PathBuf,
    health: Arc<HealthCounters>,
    max_size: u64,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("unified-log-writer".to_string())
        .spawn(move || writer_loop(rx, health, path, max_size, LogWriterCore::open))
        .expect("failed to spawn unified log writer thread")
}

/// Open on the writer thread, then batch-drain, write, trim, and ack flushes.
/// A failed open leaves `core == None`; every failed batch, including a
/// Flush-only batch, counts one `write_errors` and acks `false`.
fn writer_loop(
    rx: Receiver<WriterMsg>,
    health: Arc<HealthCounters>,
    path: PathBuf,
    max_size: u64,
    open: OpenFn,
) {
    let mut core = open(&path, max_size, Arc::clone(&health));
    while let Ok(first) = rx.recv() {
        let mut batch = Vec::with_capacity(MAX_BATCH);
        batch.push(first);
        while batch.len() < MAX_BATCH {
            match rx.try_recv() {
                Ok(msg) => batch.push(msg),
                Err(_) => break,
            }
        }

        let mut buf: Vec<u8> = Vec::new();
        let mut acks: Vec<SyncSender<bool>> = Vec::new();
        for msg in batch {
            match msg {
                WriterMsg::Append(bytes) => buf.extend_from_slice(&bytes),
                WriterMsg::Flush(ack) => acks.push(ack),
            }
        }

        let ok = match core.as_mut() {
            Some(core) => core.write_batch(&buf, !acks.is_empty()),
            None => {
                health.write_errors.fetch_add(1, Ordering::Relaxed);
                if !buf.is_empty() {
                    tracing::warn!(
                        "[unified_log] writer unavailable; dropped {} queued bytes",
                        buf.len()
                    );
                }
                false
            }
        };

        if !acks.is_empty() {
            health
                .flushes
                .fetch_add(acks.len() as u64, Ordering::Relaxed);
            for ack in acks {
                let _ = ack.send(ok);
            }
        }
    }
}

/// Enqueue already-serialized bytes. Never blocks: a full channel or a dead
/// writer costs one dropped message (counted), never a producer stall.
fn send_or_drop(tx: &SyncSender<WriterMsg>, health: &HealthCounters, bytes: Vec<u8>) {
    match tx.try_send(WriterMsg::Append(bytes)) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => {
            health.dropped_messages.fetch_add(1, Ordering::Relaxed);
        }
        Err(TrySendError::Disconnected(_)) => {
            health.write_errors.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Enqueue a `Flush` command and wait for the writer thread's ack. Retries
/// for up to `timeout` while the channel is momentarily full; returns false
/// if the deadline expires or the writer thread is gone.
fn request_flush(tx: &SyncSender<WriterMsg>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let (ack_tx, ack_rx) = mpsc::sync_channel(1);
    let mut msg = WriterMsg::Flush(ack_tx);
    loop {
        match tx.try_send(msg) {
            Ok(()) => break,
            Err(TrySendError::Full(back)) => {
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(2));
                msg = back;
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(50));
    matches!(ack_rx.recv_timeout(remaining), Ok(true))
}

fn log_path() -> PathBuf {
    grok_home().join(LOG_DIR).join(LOG_FILE)
}

pub fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Drop the oldest lines from the file, keeping roughly the last half.
///
/// Uses write-to-temp + rename so a crash mid-trim cannot lose the entire
/// log. Returns `false` only when an I/O error occurred; a missing file or
/// "no newline in the second half" are successful no-ops.
pub fn trim_file(path: &Path) -> bool {
    let Ok(data) = fs::read(path) else {
        return true;
    };
    let half = data.len() / 2;
    // Find the first newline after the halfway point so we don't split a line.
    let start = match data[half..].iter().position(|&b| b == b'\n') {
        Some(pos) => half + pos + 1,
        None => return true,
    };
    let tmp = path.with_extension("jsonl.tmp");
    if fs::write(&tmp, &data[start..]).is_err() {
        return false;
    }
    replace_path(&tmp, path)
}

/// Move `tmp` onto `path`, replacing whatever is there.
///
/// Unix `rename` already overwrites the destination, so there a single call
/// is enough. Windows needs its own primitive: the previous implementation
/// moved the target aside to a `.bak` sidecar before renaming the temp file
/// in, which left a window where the log path did not exist at all — and the
/// rollback of that window could itself fail.
///
/// `ReplaceFileW`, and not `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` or
/// `std::fs::rename`: probed on this machine (2026-11-25), a `MoveFileExW`
/// replacement is refused with `ERROR_ACCESS_DENIED` whenever the destination
/// has *any* open handle — including one opened with `FILE_SHARE_DELETE` —
/// while `ReplaceFileW` succeeds in exactly that state. `std::fs::rename`
/// appears to succeed there too, but only because the standard library falls
/// back to renaming the destination aside, i.e. the very path-missing window
/// this removal exists to close. `ReplaceFileW`'s failure shapes are the ones
/// needed here: a missing temp file (os error 2) and a destination held
/// without delete sharing (os error 32) both fail with the target content
/// untouched and the temp file still on disk.
#[cfg(windows)]
fn replace_path(tmp: &Path, path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt as _;

    // `ReplaceFileW` takes UTF-16 with an embedded NUL; `encode_wide` is
    // lossless, so the only thing added is the terminator.
    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    let target = wide(path);
    let replacement = wide(tmp);
    // SAFETY: `target` and `replacement` are NUL-terminated wide buffers that
    // live until after the call and are only read; `lpbackupfilename` is NULL
    // (documented: drop the replaced file instead of keeping a backup) and the
    // last two pointers are documented as reserved and must be NULL.
    //
    // `REPLACEFILE_WRITE_THROUGH` only: the ACL/merge-error-ignoring flags are
    // deliberately not set, so a replacement that fails for permission reasons
    // surfaces here as `false` (target untouched, temp kept) instead of being
    // silently swallowed.
    let replaced = unsafe {
        ReplaceFileW(
            target.as_ptr(),
            replacement.as_ptr(),
            std::ptr::null(),
            REPLACEFILE_WRITE_THROUGH,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if replaced != 0 {
        // The target path was never missing, the temp file is consumed, and no
        // `.bak` sidecar was involved.
        return true;
    }
    // Nothing was replaced: `path` still holds the previous content and stays
    // readable, and `tmp` is left on disk for the next attempt. Report the
    // failure instead of pretending the trim worked — the caller counts it
    // and backs off.
    let err = std::io::Error::last_os_error();
    tracing::warn!(
        "[unified_log] replace_path: ReplaceFileW {} -> {} failed (os error {}: {err}); \
         target left unchanged, temp file kept",
        tmp.display(),
        path.display(),
        err.raw_os_error().unwrap_or_default(),
    );
    false
}

#[cfg(not(windows))]
fn replace_path(tmp: &Path, path: &Path) -> bool {
    fs::rename(tmp, path).is_ok()
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Return a new timestamp string in the unified log format.
fn now_ts() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Serialize `entry` to a JSONL line with secrets scrubbed, then enqueue it.
///
/// Both `msg` and every string inside `ctx` pass through
/// `cf_secrets::redact_secrets` before hitting disk: `unified.jsonl` is a
/// shared diagnostic log that outlives the session and is read by tooling we
/// don't control (e.g. the pager's log viewer).
///
/// No file I/O and no global lock happen here -- the line is handed to the
/// writer thread's bounded channel (dropped and counted if the channel is
/// full).
fn write_entry(entry: &LogEntry) {
    let mut sanitized = entry.clone();
    sanitized.msg = cf_secrets::redact_secrets(&entry.msg).into_owned();
    if let Some(ctx) = sanitized.ctx.as_mut() {
        cf_secrets::walk_json_strings(ctx, &mut |s| {
            *s = cf_secrets::redact_secrets(s.as_str()).into_owned();
        });
    }
    let Ok(mut line) = serde_json::to_vec(&sanitized) else {
        return;
    };
    line.push(b'\n');
    let writer = &*WRITER;
    send_or_drop(&writer.tx, &writer.health, line);
}

/// Emit a log entry from shell itself.
pub fn emit(lvl: LogLevel, msg: &str, sid: Option<&str>, ctx: Option<serde_json::Value>) {
    let entry = LogEntry {
        ts: now_ts(),
        src: LogSource::Shell,
        pid: Some(std::process::id()),
        ver: VERSION.get().cloned(),
        lvl,
        sid: sid.map(Into::into),
        msg: msg.into(),
        ctx,
    };
    write_entry(&entry);
}

/// Ingest a batch of log entries from a client (pager or desktop).
///
/// Called by the `x.ai/log` notification handler. Entries from
/// [`LogSource::Shell`] are rejected to prevent spoofing.
pub fn ingest_client_entries(src: LogSource, entries: &[ClientLogEntry]) {
    if matches!(src, LogSource::Shell) || entries.is_empty() {
        return;
    }
    // Serialize all entries up front, then enqueue them as a single message.
    let mut buf = Vec::new();
    for client_entry in entries {
        // Scrub secrets from client-supplied content before it reaches disk
        // (clients are remote-ish peers; the on-disk log must not retain
        // credentials they might have echoed into messages or context).
        let mut ctx = client_entry.ctx.clone();
        if let Some(c) = ctx.as_mut() {
            cf_secrets::walk_json_strings(c, &mut |s| {
                *s = cf_secrets::redact_secrets(s.as_str()).into_owned();
            });
        }
        let entry = LogEntry {
            ts: client_entry.ts.clone(),
            src,
            pid: client_entry.pid,
            ver: client_entry.ver.clone(),
            lvl: client_entry.lvl,
            sid: client_entry.sid.clone(),
            msg: cf_secrets::redact_secrets(&client_entry.msg).into_owned(),
            ctx,
        };
        if let Ok(mut line) = serde_json::to_vec(&entry) {
            line.push(b'\n');
            buf.extend_from_slice(&line);
        }
    }
    if !buf.is_empty() {
        let writer = &*WRITER;
        send_or_drop(&writer.tx, &writer.health, buf);
    }
}

/// Convenience: emit an info-level entry from shell.
pub fn info(msg: &str, sid: Option<&str>, ctx: Option<serde_json::Value>) {
    emit(LogLevel::Info, msg, sid, ctx);
}

/// Convenience: emit a warn-level entry from shell.
pub fn warn(msg: &str, sid: Option<&str>, ctx: Option<serde_json::Value>) {
    emit(LogLevel::Warn, msg, sid, ctx);
}

/// Convenience: emit an error-level entry from shell.
pub fn error(msg: &str, sid: Option<&str>, ctx: Option<serde_json::Value>) {
    emit(LogLevel::Error, msg, sid, ctx);
}

/// Convenience: emit a debug-level entry from shell.
pub fn debug(msg: &str, sid: Option<&str>, ctx: Option<serde_json::Value>) {
    emit(LogLevel::Debug, msg, sid, ctx);
}

/// Flush all queued log entries to disk.
///
/// Sends a flush command to the writer thread and waits (up to ~2s) for it
/// to confirm that everything queued ahead of the command is on disk.
/// Returns `false` on timeout or if the writer thread is unavailable; use
/// [`writer_health()`] to tell the two apart (timeouts leave
/// [`WriterHealthSnapshot::flushes`] unchanged). Safe to call from any
/// thread; never panics. Wired into the graceful exit paths through
/// [`shutdown_flush_and_report()`].
pub fn flush() -> bool {
    request_flush(&WRITER.tx, FLUSH_TIMEOUT)
}

/// Snapshot of the writer's health counters for diagnostics.
pub fn writer_health() -> WriterHealthSnapshot {
    WRITER.health.snapshot(WRITER.capacity)
}

/// Graceful-exit helper: flush the unified log queue, then surface writer
/// health as one summary warning when anything was lost or failed.
///
/// Idempotent, and read-only with respect to the filesystem: if the process
/// never produced a unified log entry the writer was never initialized, and
/// this helper leaves no log file behind (it probes with `LazyLock::get()`
/// rather than force-initializing the writer). The wait for the writer thread
/// reuses [`FLUSH_TIMEOUT`]; there is no separate shutdown timeout knob.
///
/// Every graceful exit path calls this *before* `debug_log::flush()`, so the
/// queue tail is reported even when the firehose is disabled. Abrupt
/// termination (`SIGKILL`, crash, power loss) cannot run cleanup code and is
/// out of scope by construction.
pub fn shutdown_flush_and_report() {
    // `get()`, not a deref: a process that never logged must not create
    // `unified.jsonl` on its way out.
    let Some(writer) = LazyLock::get(&WRITER) else {
        return;
    };
    shutdown_flush_and_report_inner(&writer.tx, &writer.health, writer.capacity, FLUSH_TIMEOUT);
}

/// The summary warning for a shutdown whose flush did not complete or whose
/// writer lost/failed messages; `None` when the writer exited cleanly.
fn shutdown_summary(flushed: bool, health: &WriterHealthSnapshot) -> Option<String> {
    if flushed
        && health.write_errors == 0
        && health.trim_errors == 0
        && health.dropped_messages == 0
    {
        return None;
    }
    Some(format!(
        "[unified_log] shutdown flush incomplete or writer unhealthy: flushed={flushed} \
         written_bytes={} dropped_messages={} write_errors={} trim_errors={} flushes={} \
         capacity={}",
        health.written_bytes,
        health.dropped_messages,
        health.write_errors,
        health.trim_errors,
        health.flushes,
        health.capacity,
    ))
}

/// Shutdown body shared by [`shutdown_flush_and_report()`] and its tests
/// (which drive their own writer + timeout instead of the process-wide one).
fn shutdown_flush_and_report_inner(
    tx: &SyncSender<WriterMsg>,
    health: &HealthCounters,
    capacity: usize,
    timeout: Duration,
) {
    let flushed = request_flush(tx, timeout);
    let snapshot = health.snapshot(capacity);
    if let Some(summary) = shutdown_summary(flushed, &snapshot) {
        tracing::warn!("{summary}");
    }
}

/// Read the current unified log file and return its contents.
///
/// Waits for queued writes to reach disk via [`flush()`] first. If the flush
/// times out the read is approximate (but `writer_health()` reports why).
/// Returns `None` if the log file doesn't exist or can't be read.
/// Used by diagnostic uploads to capture the log state at a point in time.
pub fn snapshot_log() -> Option<Vec<u8>> {
    let _ = flush();
    let path = log_path();
    match fs::read(&path) {
        Ok(data) if !data.is_empty() => Some(data),
        _ => None,
    }
}

/// Read the unified log and return only entries belonging to the given session.
///
/// Waits for queued writes via [`flush()`] first (see [`snapshot_log()`]).
/// Parses each JSONL line, keeps entries where `"sid"` matches `session_id`,
/// and returns the filtered lines as JSONL bytes. Returns `None` if the log
/// is empty or contains no entries for this session.
pub fn snapshot_session_log(session_id: &str) -> Option<Vec<u8>> {
    let _ = flush();
    let path = log_path();
    let data = match fs::read(&path) {
        Ok(d) if !d.is_empty() => d,
        _ => return None,
    };
    let mut out = Vec::new();
    for line in data.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_slice::<serde_json::Value>(line)
            && entry.get("sid").and_then(|v| v.as_str()) == Some(session_id)
        {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

#[cfg(test)]
#[path = "unified_log_tests.rs"]
mod tests;
