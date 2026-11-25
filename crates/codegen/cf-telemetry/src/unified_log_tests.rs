//! Tests for the asynchronous unified log writer.

use super::*;
use std::sync::Mutex;

#[test]
fn log_entry_serializes_minimal() {
    let entry = LogEntry {
        ts: "2025-07-14T10:30:00.123Z".into(),
        src: LogSource::Shell,
        pid: None,
        ver: None,
        lvl: LogLevel::Info,
        sid: None,
        msg: "test".into(),
        ctx: None,
    };
    let json = serde_json::to_string(&entry).unwrap();
    assert!(!json.contains("sid"));
    assert!(!json.contains("ctx"));
    assert!(!json.contains("pid"));
    assert!(!json.contains("ver"));
    assert!(json.contains("\"src\":\"shell\""));
}

#[test]
fn log_entry_serializes_full() {
    let entry = LogEntry {
        ts: "2025-07-14T10:30:00.123Z".into(),
        src: LogSource::GrokPager,
        pid: Some(4242),
        ver: Some("0.1.211".into()),
        lvl: LogLevel::Warn,
        sid: Some("abc123".into()),
        msg: "connection lost".into(),
        ctx: Some(serde_json::json!({"retry": 3})),
    };
    let json = serde_json::to_string(&entry).unwrap();
    assert!(json.contains("\"sid\":\"abc123\""));
    assert!(json.contains("\"retry\":3"));
    assert!(json.contains("\"pid\":4242"));
    assert!(json.contains("\"ver\":\"0.1.211\""));
}

#[test]
fn client_entry_round_trip() {
    let wire = r#"{"ts":"2025-07-14T10:30:00.123Z","lvl":"info","msg":"hello"}"#;
    let entry: ClientLogEntry = serde_json::from_str(wire).unwrap();
    assert_eq!(entry.msg, "hello");
    assert!(entry.sid.is_none());
    assert!(entry.ctx.is_none());
}

#[test]
fn trim_file_keeps_recent_half() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.jsonl");
    let mut content = String::new();
    for i in 0..10 {
        content.push_str(&format!("line {i}\n"));
    }
    fs::write(&path, &content).unwrap();
    assert!(trim_file(&path));
    let result = fs::read_to_string(&path).unwrap();
    // Should keep roughly the second half, starting at a line boundary.
    assert!(!result.contains("line 0"));
    assert!(result.contains("line 9"));
    assert!(result.len() < content.len());
    // Every line should be complete (no partial lines).
    for line in result.lines() {
        assert!(line.starts_with("line "));
    }
}

#[test]
fn trim_file_no_newline_in_second_half_is_noop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.jsonl");
    let content = "single-line-no-newline";
    fs::write(&path, content).unwrap();
    assert!(trim_file(&path));
    assert_eq!(fs::read_to_string(&path).unwrap(), content);
}

#[test]
fn trim_file_missing_file_is_noop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nonexistent.jsonl");
    assert!(trim_file(&path));
    assert!(!path.exists());
}

#[test]
fn ingest_rejects_shell_src() {
    ingest_client_entries(
        LogSource::Shell,
        &[ClientLogEntry {
            ts: "2025-01-01T00:00:00.000Z".into(),
            pid: None,
            ver: None,
            lvl: LogLevel::Info,
            sid: None,
            msg: "sneaky".into(),
            ctx: None,
        }],
    );
}

#[test]
fn unknown_src_rejected_at_deserialization() {
    for bad in &[
        r#"{"src":"evil","entries":[]}"#,
        r#"{"src":"","entries":[]}"#,
        r#"{"src":"GROK-PAGER","entries":[]}"#,
    ] {
        assert!(serde_json::from_str::<LogNotificationParams>(bad).is_err());
    }
}

#[test]
fn notification_params_round_trip() {
    let params = LogNotificationParams {
        src: LogSource::GrokPager,
        entries: vec![
            ClientLogEntry {
                ts: "2025-07-14T10:30:00.123Z".into(),
                pid: Some(1234),
                ver: None,
                lvl: LogLevel::Info,
                sid: Some("s1".into()),
                msg: "first".into(),
                ctx: None,
            },
            ClientLogEntry {
                ts: "2025-07-14T10:30:00.456Z".into(),
                pid: Some(1234),
                ver: Some("0.1.211".into()),
                lvl: LogLevel::Error,
                sid: None,
                msg: "second".into(),
                ctx: Some(serde_json::json!({"code": 42})),
            },
        ],
    };
    let json = serde_json::to_string(&params).unwrap();
    let parsed: LogNotificationParams = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.entries.len(), 2);
    assert_eq!(parsed.entries[0].msg, "first");
    assert_eq!(parsed.entries[1].msg, "second");
}

// -----------------------------------------------------------------------
// Async writer tests
//
// These never touch the process-wide writer (and therefore never write
// to the real `~/.qidi` log): each builds its own channel + writer
// thread over a tempdir.
// -----------------------------------------------------------------------

/// A writer thread plus its channel sender and health counters, for
/// driving the writer loop in isolation.
struct TestWriter {
    tx: SyncSender<WriterMsg>,
    health: Arc<HealthCounters>,
    handle: JoinHandle<()>,
}

fn spawn_test_writer(dir: &Path, capacity: usize) -> TestWriter {
    let (tx, rx) = mpsc::sync_channel(capacity);
    let health = Arc::new(HealthCounters::new());
    let handle = spawn_writer_thread(rx, dir.join("unified.jsonl"), Arc::clone(&health), MAX_SIZE);
    TestWriter { tx, health, handle }
}

fn append_line(tx: &SyncSender<WriterMsg>, health: &HealthCounters, line: &str) {
    let mut bytes = line.as_bytes().to_vec();
    bytes.push(b'\n');
    send_or_drop(tx, health, bytes);
}

// Test-only opener seam. Gates are keyed by the temp path so tests running in
// parallel cannot release or fail each other's writer thread.
struct GatedOpen {
    entered: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

static OPEN_GATES: OnceLock<Mutex<std::collections::HashMap<PathBuf, Arc<GatedOpen>>>> =
    OnceLock::new();

fn install_open_gate(path: &Path) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    OPEN_GATES
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap()
        .insert(
            path.to_path_buf(),
            Arc::new(GatedOpen {
                entered: entered_tx,
                release: Mutex::new(release_rx),
            }),
        );
    (entered_rx, release_tx)
}

fn gated_open(path: &Path, max_size: u64, health: Arc<HealthCounters>) -> Option<LogWriterCore> {
    let gate = OPEN_GATES
        .get()
        .and_then(|gates| gates.lock().unwrap().get(path).cloned());
    if let Some(gate) = gate {
        let _ = gate.entered.send(());
        let _ = gate.release.lock().unwrap().recv();
    }
    LogWriterCore::open(path, max_size, health)
}

fn failing_open(
    _path: &Path,
    _max_size: u64,
    _health: Arc<HealthCounters>,
) -> Option<LogWriterCore> {
    None
}

#[test]
fn writer_handle_returns_before_path_resolution_and_open_and_flush_waits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let (opener_entered_rx, opener_release_tx) = install_open_gate(&path);
    let (path_entered_tx, path_entered_rx) = mpsc::channel();
    let (path_release_tx, path_release_rx) = mpsc::channel();
    let (handle_tx, handle_rx) = mpsc::channel();
    let make_path = path.clone();
    let maker = std::thread::spawn(move || {
        let handle = make_writer_handle(
            move || {
                let _ = path_entered_tx.send(());
                let _ = path_release_rx.recv();
                make_path
            },
            MAX_SIZE,
            gated_open,
        );
        let _ = handle_tx.send(handle);
    });

    path_entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("writer thread never entered the deferred path factory");
    let handle = match handle_rx.recv_timeout(Duration::from_secs(2)) {
        Ok(handle) => handle,
        Err(err) => {
            // Do not strand the maker/writer threads when this assertion is
            // the regression being detected.
            let _ = path_release_tx.send(());
            let _ = opener_release_tx.send(());
            panic!("make_writer_handle blocked until path resolution completed: {err}");
        }
    };

    // The path factory is still blocked, but the producer-side handle already
    // exists. Release path resolution and wait until the opener is blocked too.
    path_release_tx
        .send(())
        .expect("release deferred path factory");
    opener_entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("writer thread never entered the gated opener");
    append_line(&handle.tx, &handle.health, "after-delayed-open");
    let (ack_tx, ack_rx) = mpsc::sync_channel(1);
    handle
        .tx
        .try_send(WriterMsg::Flush(ack_tx))
        .expect("queue first flush");
    assert!(
        matches!(
            ack_rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "first flush completed before the delayed open was released"
    );

    opener_release_tx.send(()).expect("release gated opener");
    assert!(
        matches!(ack_rx.recv_timeout(Duration::from_secs(2)), Ok(true)),
        "flush must succeed once the delayed open completes"
    );
    assert!(request_flush(&handle.tx, Duration::from_secs(2)));
    assert_eq!(fs::read_to_string(&path).unwrap(), "after-delayed-open\n");

    maker.join().unwrap();
    drop(handle);
}

#[test]
fn failing_delayed_open_counts_error_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let writer_path = path.clone();
    let handle = make_writer_handle(move || writer_path, MAX_SIZE, failing_open);

    append_line(&handle.tx, &handle.health, "lost");
    assert!(
        !request_flush(&handle.tx, Duration::from_secs(2)),
        "flush must report failure when the delayed open fails"
    );
    assert!(
        handle.health.write_errors.load(Ordering::Relaxed) > 0,
        "failed open must be visible in writer health"
    );
    assert!(!path.exists(), "failed open must not create a log file");
    drop(handle);
}

#[test]
fn failing_delayed_open_counts_flush_only_error_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let writer_path = path.clone();
    let handle = make_writer_handle(move || writer_path, MAX_SIZE, failing_open);

    assert!(
        !request_flush(&handle.tx, Duration::from_secs(2)),
        "flush-only request must fail when the delayed open fails"
    );
    assert!(
        handle.health.write_errors.load(Ordering::Relaxed) > 0,
        "a failed Flush-only batch must count a write error"
    );
    assert!(!path.exists(), "failed open must not create a log file");
    drop(handle);
}

#[test]
fn delayed_open_timeout_returns_false_then_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let (entered_rx, release_tx) = install_open_gate(&path);
    let writer_path = path.clone();
    let handle = make_writer_handle(move || writer_path, MAX_SIZE, gated_open);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("writer thread never entered the gated opener");

    let first_flush = request_flush(&handle.tx, Duration::from_millis(100));
    // Release before asserting so a regression cannot strand the writer.
    let released = release_tx.send(());
    assert!(
        !first_flush,
        "flush must time out while open is still gated"
    );
    released.expect("release gated opener after timeout");
    assert!(
        request_flush(&handle.tx, Duration::from_secs(2)),
        "flush must succeed after the delayed open is released"
    );
    assert_eq!(handle.health.write_errors.load(Ordering::Relaxed), 0);
    drop(handle);
}

#[test]
fn writer_loop_writes_lines_and_acknowledges_flush() {
    let dir = tempfile::tempdir().unwrap();
    let writer = spawn_test_writer(dir.path(), 64);
    for i in 0..5 {
        append_line(&writer.tx, &writer.health, &format!("line-{i}"));
    }
    assert!(request_flush(&writer.tx, Duration::from_secs(2)));

    let content = fs::read_to_string(dir.path().join("unified.jsonl")).unwrap();
    assert_eq!(
        content.lines().collect::<Vec<_>>(),
        vec!["line-0", "line-1", "line-2", "line-3", "line-4"]
    );

    let snap = writer.health.snapshot(64);
    assert_eq!(snap.written_bytes, content.len() as u64);
    assert_eq!(snap.dropped_messages, 0);
    assert_eq!(snap.write_errors, 0);
    assert_eq!(snap.flushes, 1);

    // Stop the thread so the tempdir can be cleaned up (Windows keeps the
    // file handle alive otherwise).
    let TestWriter { tx, handle, .. } = writer;
    drop(tx);
    handle.join().unwrap();
}

#[test]
fn channel_full_drops_messages_without_blocking() {
    let (tx, rx) = mpsc::sync_channel::<WriterMsg>(4);
    let _keepalive = rx; // no consumer: the channel stays full
    let health = HealthCounters::new();
    for i in 0..4 {
        append_line(&tx, &health, &format!("fill-{i}"));
    }
    assert_eq!(health.dropped_messages.load(Ordering::Relaxed), 0);

    let start = Instant::now();
    for i in 0..3 {
        append_line(&tx, &health, &format!("drop-{i}"));
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "producer blocked on a full channel"
    );
    assert_eq!(health.dropped_messages.load(Ordering::Relaxed), 3);
}

#[test]
fn concurrent_emit_preserves_complete_lines() {
    let dir = tempfile::tempdir().unwrap();
    let writer = spawn_test_writer(dir.path(), 1024);
    const THREADS: usize = 8;
    const PER_THREAD: usize = 64; // 512 lines < 1024 capacity

    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let tx = writer.tx.clone();
            let health = Arc::clone(&writer.health);
            std::thread::spawn(move || {
                for i in 0..PER_THREAD {
                    append_line(&tx, &health, &format!("t{t}-l{i}"));
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert!(request_flush(&writer.tx, Duration::from_secs(5)));

    let content = fs::read_to_string(dir.path().join("unified.jsonl")).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), THREADS * PER_THREAD);
    let mut sorted = lines.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), THREADS * PER_THREAD, "duplicated lines");
    for t in 0..THREADS {
        for i in 0..PER_THREAD {
            assert!(
                lines.contains(&format!("t{t}-l{i}").as_str()),
                "missing line t{t}-l{i}"
            );
        }
    }
    assert_eq!(writer.health.dropped_messages.load(Ordering::Relaxed), 0);
    assert_eq!(writer.health.write_errors.load(Ordering::Relaxed), 0);

    let TestWriter { tx, handle, .. } = writer;
    drop(tx);
    handle.join().unwrap();
}

#[test]
fn writer_thread_trims_when_over_max_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    let (tx, rx) = mpsc::sync_channel(256);
    // Tiny trim budget so the loop must trim mid-stream; capacity exceeds
    // the message count so this test exercises trim, not drop-on-full.
    let handle = spawn_writer_thread(rx, path.clone(), Arc::clone(&health), 512);

    // 200 lines x ~9 bytes = ~1.8 KB, well past the 512 B budget.
    for i in 0..200 {
        append_line(&tx, &health, &format!("pad-{i:04}"));
    }
    assert!(request_flush(&tx, Duration::from_secs(5)));
    assert_eq!(
        health.dropped_messages.load(Ordering::Relaxed),
        0,
        "trim test must not drop messages"
    );
    drop(tx);
    handle.join().unwrap();

    let content = fs::read_to_string(&path).unwrap();
    assert!(
        content.len() < 200 * 9,
        "file should have been trimmed, got {} bytes",
        content.len()
    );
    assert!(
        content.contains("pad-0199"),
        "trim must keep the newest lines"
    );
    assert!(
        !content.contains("pad-0000"),
        "trim must drop the oldest lines"
    );
    for line in content.lines() {
        assert!(
            line.starts_with("pad-"),
            "partial line survived trim: {line}"
        );
    }
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 0);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
}

#[test]
fn flush_request_times_out_when_channel_full() {
    let (tx, rx) = mpsc::sync_channel::<WriterMsg>(1);
    let _keepalive = rx;
    let health = HealthCounters::new();
    append_line(&tx, &health, "fill"); // occupies the only slot; no consumer

    let start = Instant::now();
    assert!(!request_flush(&tx, Duration::from_millis(150)));
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "flush should give up near its deadline"
    );
}

#[test]
fn replace_path_replaces_existing_target_file() {
    // Regression for Windows: std::fs::rename fails when the destination
    // exists, so trim must move the current file aside before renaming.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    fs::write(&path, "old-content\n").unwrap();
    let tmp = path.with_extension("jsonl.tmp");
    fs::write(&tmp, "new-content\n").unwrap();

    assert!(replace_path(&tmp, &path));
    assert_eq!(fs::read_to_string(&path).unwrap(), "new-content\n");
    assert!(!tmp.exists(), "temp file should be consumed by the rename");
    assert!(
        !path.with_extension("jsonl.bak").exists(),
        "backup should be cleaned up on success"
    );
}

#[test]
fn replace_path_restores_target_when_rename_fails() {
    // If the final rename fails (here: the tmp file vanished), the
    // original target must survive untouched.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    fs::write(&path, "keep-me\n").unwrap();
    let missing_tmp = dir.path().join("vanished.jsonl.tmp");

    assert!(!replace_path(&missing_tmp, &path));
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep-me\n");
    assert!(!path.with_extension("jsonl.bak").exists());
}

// -----------------------------------------------------------------------
// U-3: Windows replaces the target in one atomic step, even while the
// writer's own append handle is open (no backup -> rename -> rollback window)
// -----------------------------------------------------------------------

/// Replacement probe: 100 consecutive overwrites of an existing target must
/// each leave the new content at the target path, consume the temp file, and
/// never create a `.bak` sidecar. At least every 20th round is run while an
/// append handle is held open on the target — the state the live writer is in
/// when it trims, and the state the old two-step strategy could not survive.
#[cfg(windows)]
#[test]
fn replace_path_windows_probe_repeated_replacement() {
    const ROUNDS: usize = 100;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let tmp = path.with_extension("jsonl.tmp");
    let bak = path.with_extension("jsonl.bak");
    fs::write(&path, "seed\n").unwrap();

    let mut held_open_rounds = 0usize;
    for round in 0..ROUNDS {
        let content = format!("round-{round}-content\n");
        fs::write(&tmp, &content).unwrap();

        // Hold the target open for appending across the replacement.
        let held = if round % 20 == 7 {
            held_open_rounds += 1;
            Some(open_append(&path).expect("append handle on target"))
        } else {
            None
        };

        assert!(
            replace_path(&tmp, &path),
            "round {round} replacement failed"
        );
        drop(held);

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            content,
            "round {round} left the wrong content at the target path"
        );
        assert!(!tmp.exists(), "round {round} left the temp file behind");
        assert!(
            !bak.exists(),
            "round {round} created a .bak sidecar; Windows must replace in one step"
        );
    }
    assert!(
        held_open_rounds > 0,
        "probe must have replaced the target while an append handle was open"
    );
}

/// Failure shape 1: the temp file is gone. Nothing may be replaced — the
/// target keeps its content and stays readable, and the call says `false`.
#[cfg(windows)]
#[test]
fn replace_path_windows_returns_false_when_tmp_missing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    fs::write(&path, "keep-me\n").unwrap();
    let missing_tmp = dir.path().join("vanished.jsonl.tmp");

    assert!(
        !replace_path(&missing_tmp, &path),
        "a missing temp file must report failure, not success"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep-me\n");
    assert!(!missing_tmp.exists());
    assert!(!path.with_extension("jsonl.bak").exists());
}

/// Failure shape 2: the temp file exists but the replacement is refused —
/// here because a handle holds the target without `FILE_SHARE_DELETE`, so the
/// destination cannot be deleted into. The target must survive untouched and
/// readable, the temp file must still be there for a later attempt, and no
/// `.bak` may appear. Once the lock is released the same replacement works.
#[cfg(windows)]
#[test]
fn replace_path_windows_keeps_target_and_tmp_when_replace_refused() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let tmp = path.with_extension("jsonl.tmp");
    fs::write(&path, "original\n").unwrap();
    fs::write(&tmp, "replacement\n").unwrap();

    let blocker = OpenOptions::new()
        .append(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)
        .expect("handle without delete sharing");

    assert!(
        !replace_path(&tmp, &path),
        "replacement must fail while the target cannot be deleted into"
    );
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "original\n",
        "a refused replacement must leave the target content untouched"
    );
    assert!(
        tmp.exists(),
        "the temp file must survive a refused replacement"
    );
    assert!(!path.with_extension("jsonl.bak").exists());

    drop(blocker);
    assert!(
        replace_path(&tmp, &path),
        "the same replacement must succeed once the lock is gone"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "replacement\n");
    assert!(!tmp.exists());
}

/// End-to-end shape: the writer thread trimming a file it currently has open
/// for appending. `LogWriterCore` holds the append handle across `trim_now`,
/// so this is the real production sequence — the trim must both replace the
/// file and reopen it, without a single `trim_error` and without residue.
#[cfg(windows)]
#[test]
fn replace_path_windows_writer_trim_with_live_append_handle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "seed-1\nseed-2\n").unwrap();

    let mut core = LogWriterCore::open(&path, 32, Arc::clone(&health)).expect("open log core");
    assert!(core.file.is_some(), "the writer holds an append handle");

    // 14 bytes on disk + a 36-byte batch crosses the 46-byte trim budget.
    assert!(
        core.write_batch(
            b"batch-line-1\nbatch-line-2\nbatch-line-3\nbatch-line-4\n",
            true
        ),
        "the batch that triggers the trim must still report success"
    );

    let after = fs::read_to_string(&path).unwrap();
    assert!(
        !after.contains("seed-1"),
        "trim should have dropped the oldest lines, got {after:?}"
    );
    assert!(
        core.file.is_some(),
        "the post-trim reopen must succeed while the pre-trim handle is still alive"
    );
    assert!(!core.degraded);
    assert_eq!(
        health.trim_errors.load(Ordering::Relaxed),
        0,
        "neither the replacement nor the reopen may fail"
    );
    assert!(!path.with_extension("jsonl.bak").exists());
    assert!(!path.with_extension("jsonl.tmp").exists());
}

// -----------------------------------------------------------------------
// U-1: trim reopen failure must not keep writing through the old handle
// -----------------------------------------------------------------------

#[test]
fn trim_reopen_failure_drops_stale_handle_and_discards_batches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    // 28 bytes: trimming keeps only the last line ("drop-2\n"), so the
    // file on disk is demonstrably replaced.
    fs::write(&path, "keep-1\nkeep-2\ndrop-1\ndrop-2\n").unwrap();

    let mut core = LogWriterCore::open(&path, 64, Arc::clone(&health)).expect("open log core");
    assert_eq!(core.written, 28);

    // Fail exactly the reopen that follows a successful trim (U-1 scenario).
    core.fail_next_reopen = true;
    core.trim_now();

    assert!(
        core.file.is_none(),
        "the pre-trim handle must not survive a failed reopen"
    );
    assert!(core.degraded, "core must be in the degraded state");
    assert_eq!(
        health.trim_errors.load(Ordering::Relaxed),
        1,
        "the failed reopen counts one trim_error"
    );
    assert_eq!(core.written, 0, "no handle => nothing buffered");
    assert_eq!(
        core.next_trim_at, 64,
        "no handle => trim threshold restarts from the budget"
    );

    let after_trim = fs::read_to_string(&path).unwrap();
    assert!(
        after_trim.contains("drop-2") && !after_trim.contains("keep-1"),
        "trim must have replaced the on-disk file, got {after_trim:?}"
    );

    // Degraded: each batch attempts at most ONE reopen, then drops.
    for batch in 0..2 {
        core.fail_next_reopen = true;
        assert!(
            !core.write_batch(b"while-degraded\n", true),
            "batch {batch} must report failure while degraded"
        );
    }
    assert_eq!(
        health.write_errors.load(Ordering::Relaxed),
        2,
        "each discarded batch counts one write_error"
    );
    assert_eq!(
        health.trim_errors.load(Ordering::Relaxed),
        3,
        "exactly one reopen attempt per batch (1 from trim + 2 batches)"
    );
    assert_eq!(
        health.written_bytes.load(Ordering::Relaxed),
        0,
        "discarded batches must not be counted as written"
    );

    let still = fs::read_to_string(&path).unwrap();
    assert_eq!(
        still, after_trim,
        "dropped batches must not reach the live file"
    );
    let bak = path.with_extension("jsonl.bak");
    if let Ok(bak) = fs::read_to_string(&bak) {
        assert!(
            !bak.contains("while-degraded"),
            "wrote through the stale pre-trim handle: {bak:?}"
        );
    }

    // Recovery: the next batch reopens and lands on the live file.
    assert!(core.write_batch(b"after-recovery\n", true));
    assert!(core.file.is_some(), "handle restored after recovery");
    assert!(!core.degraded, "degraded flag must clear on recovery");
    let recovered = fs::read_to_string(&path).unwrap();
    assert!(
        recovered.starts_with(&after_trim) && recovered.ends_with("after-recovery\n"),
        "recovered write must append to the live file, got {recovered:?}"
    );
    assert!(!recovered.contains("while-degraded"));
    assert_eq!(
        health.written_bytes.load(Ordering::Relaxed),
        b"after-recovery\n".len() as u64
    );
    assert_eq!(
        core.written,
        recovered.len() as u64,
        "`written` tracks the handle"
    );
    assert_eq!(
        core.next_trim_at,
        after_trim.len() as u64 + 64,
        "`next_trim_at` restarts from the size observed at reopen"
    );
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 3);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 2);
}

#[test]
fn degraded_writer_reopens_once_per_batch_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "aaaa\nbbbb\n").unwrap();
    let mut core = LogWriterCore::open(&path, 32, Arc::clone(&health)).expect("open log core");

    core.fail_next_reopen = true;
    core.trim_now();
    assert!(core.file.is_none());

    // One failed batch, then a successful one: the reopen counter advances by
    // exactly one while degraded, and the successful batch reopens the file.
    core.fail_next_reopen = true;
    assert!(!core.write_batch(b"lost\n", false));
    let trim_errors_after_failure = health.trim_errors.load(Ordering::Relaxed);
    assert_eq!(trim_errors_after_failure, 2);

    assert!(core.write_batch(b"kept\n", false));
    assert_eq!(
        health.trim_errors.load(Ordering::Relaxed),
        trim_errors_after_failure,
        "a successful reopen must not count a trim_error"
    );
    assert!(fs::read_to_string(&path).unwrap().ends_with("kept\n"));
}

// -----------------------------------------------------------------------
// U-2: shutdown helper (flush + health report)
// -----------------------------------------------------------------------

/// `MakeWriter` sink so the shutdown warning text can be asserted.
#[derive(Clone, Default)]
struct CaptureSink(Arc<std::sync::Mutex<Vec<u8>>>);

impl CaptureSink {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap_or_default()
    }
}

impl std::io::Write for CaptureSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureSink {
    type Writer = CaptureSink;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Run `f` with a WARN-only capturing subscriber, returning everything logged.
fn capture_warnings(f: impl FnOnce()) -> String {
    let sink = CaptureSink::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(sink.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    tracing::subscriber::with_default(subscriber, f);
    sink.text()
}

#[test]
fn shutdown_summary_flags_losses_or_failed_flush_only() {
    let healthy = WriterHealthSnapshot {
        written_bytes: 42,
        dropped_messages: 0,
        write_errors: 0,
        trim_errors: 0,
        flushes: 3,
        capacity: 1024,
    };
    assert!(shutdown_summary(true, &healthy).is_none());
    assert!(
        shutdown_summary(false, &healthy)
            .expect("failed flush must be reported")
            .contains("flushed=false")
    );

    for mutate in [
        |h: &mut WriterHealthSnapshot| h.write_errors = 2,
        |h: &mut WriterHealthSnapshot| h.trim_errors = 1,
        |h: &mut WriterHealthSnapshot| h.dropped_messages = 7,
    ] {
        let mut bad = healthy.clone();
        mutate(&mut bad);
        let summary = shutdown_summary(true, &bad).expect("unhealthy counters must be reported");
        assert!(summary.contains("shutdown flush incomplete"), "{summary}");
    }
}

#[test]
fn shutdown_flush_and_report_warns_when_flush_times_out() {
    // Full channel, no consumer => the shutdown flush hits its deadline.
    let (tx, rx) = mpsc::sync_channel::<WriterMsg>(1);
    let _keepalive = rx;
    let health = HealthCounters::new();
    append_line(&tx, &health, "fill");

    let captured = capture_warnings(|| {
        shutdown_flush_and_report_inner(&tx, &health, 1, Duration::from_millis(150));
    });
    assert!(
        captured.contains("shutdown flush incomplete"),
        "expected a summary warning, got {captured:?}"
    );
    assert!(captured.contains("flushed=false"), "{captured}");
    let snapshot = health.snapshot(1);
    assert_eq!(
        snapshot.flushes, 0,
        "timeout must not count a completed flush"
    );
}

#[test]
fn shutdown_flush_and_report_is_silent_for_healthy_writer() {
    let dir = tempfile::tempdir().unwrap();
    let writer = spawn_test_writer(dir.path(), 64);
    append_line(&writer.tx, &writer.health, "line-0");

    let captured = capture_warnings(|| {
        shutdown_flush_and_report_inner(&writer.tx, &writer.health, 64, Duration::from_secs(2));
    });
    assert_eq!(captured, "", "healthy shutdown must stay silent");
    assert_eq!(
        fs::read_to_string(dir.path().join("unified.jsonl")).unwrap(),
        "line-0\n",
        "shutdown flush must put the queued tail on disk"
    );

    let TestWriter { tx, handle, .. } = writer;
    drop(tx);
    handle.join().unwrap();
}

#[test]
fn shutdown_helper_does_not_initialize_an_unused_writer() {
    if LazyLock::get(&WRITER).is_some() {
        // Another test already force-initialized the process-wide writer, so
        // the "creates no file" guarantee is no longer observable here.
        eprintln!("skip: process-wide unified log writer already initialized");
        return;
    }
    let path = log_path();
    let existed = path.exists();
    shutdown_flush_and_report();
    assert!(
        LazyLock::get(&WRITER).is_none(),
        "shutdown helper must not force-initialize the writer"
    );
    assert_eq!(
        path.exists(),
        existed,
        "shutdown helper must not create a unified log file"
    );
}

#[test]
fn health_snapshot_reports_counters() {
    let health = HealthCounters::new();
    health.written_bytes.store(100, Ordering::Relaxed);
    health.dropped_messages.store(2, Ordering::Relaxed);
    health.write_errors.store(3, Ordering::Relaxed);
    health.trim_errors.store(4, Ordering::Relaxed);
    health.flushes.store(5, Ordering::Relaxed);
    let snap = health.snapshot(1024);
    assert_eq!(snap.written_bytes, 100);
    assert_eq!(snap.dropped_messages, 2);
    assert_eq!(snap.write_errors, 3);
    assert_eq!(snap.trim_errors, 4);
    assert_eq!(snap.flushes, 5);
    assert_eq!(snap.capacity, 1024);
}
