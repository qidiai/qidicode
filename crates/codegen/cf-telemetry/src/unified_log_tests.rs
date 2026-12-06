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

/// End-to-end shape: one batch triggers the writer's own trim inside
/// `write_batch`. The fresh per-batch handle is what the trim replaces, so
/// the batch must report success, the trim must apply, and no residue may
/// stay behind.
#[test]
fn writer_trim_inside_write_batch_leaves_no_residue() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "seed-1\nseed-2\n").unwrap();

    // 14 bytes on disk + a 36-byte batch crosses the 46-byte trim budget.
    let mut core = LogWriterCore::open(&path, 32, Arc::clone(&health)).expect("open log core");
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
    assert_eq!(
        health.trim_errors.load(Ordering::Relaxed),
        0,
        "the trim inside the batch must succeed"
    );
    assert_eq!(
        fs::read_to_string(&path).unwrap().len() as u64,
        core.written,
        "`written` must track the post-trim size"
    );
    assert!(!path.with_extension("jsonl.bak").exists());
    assert!(!path.with_extension("jsonl.tmp").exists());
}

// -----------------------------------------------------------------------
// U-1 (v4): per-batch fresh handle + persistent sidecar lock
// -----------------------------------------------------------------------

/// Deterministic control for the live bug (one process kept writing through a
/// handle another process had already trimmed): a raw append handle taken
/// before a trim must never land a row in the live file, while the same
/// core's fresh per-batch handle does.
#[test]
fn stale_handle_control_write_after_trim_never_reaches_live_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "seed-1\nseed-2\nseed-3\nseed-4\n").unwrap();

    // What the old writer did: keep one append handle across batches.
    let mut stale = open_append(&path).expect("stale append handle");

    // A competing writer (same lock protocol) trims the file mid-run.
    let mut core = LogWriterCore::open(&path, 32, Arc::clone(&health)).expect("open log core");
    // 28 bytes on disk + 33-byte batch crosses the 60-byte trim threshold.
    assert!(core.write_batch(b"fresh-0001\nfresh-0002\nfresh-0003\n", true));
    assert!(
        !fs::read_to_string(&path).unwrap().contains("seed-1"),
        "the trim must actually have replaced the file"
    );

    // The stale row goes to the replaced file object, not the live path.
    stale.write_all(b"stale-row\n").unwrap();
    stale.flush().unwrap();
    drop(stale);
    assert!(
        !fs::read_to_string(&path).unwrap().contains("stale-row"),
        "a handle opened before the trim must not reach the live path"
    );

    // The core's fresh per-batch handle does land on the live path.
    assert!(core.write_batch(b"fresh-1111\n", true));
    let live = fs::read_to_string(&path).unwrap();
    assert!(
        live.contains("fresh-1111"),
        "fresh per-batch handle row missing: {live:?}"
    );
    assert!(!live.contains("stale-row"));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 0);
}

// --- Real two-process regression ---------------------------------------
//
// The parent spawns this same test binary twice (exact ignored child entry)
// and choreographs them with ready/go/done marker files. The child that
// trims is a separate OS process using the same `LogWriterCore` lock
// protocol; its trim must not strand the peer's handle.

const CHILD_ENTRY: &str = "unified_log::tests::two_process_stale_handle_child_entry";
const CHILD_ROLE_ENV: &str = "QIDI_UNILOG_CHILD_ROLE";
const CHILD_DIR_ENV: &str = "QIDI_UNILOG_CHILD_DIR";

fn wait_for_marker(marker: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while !marker.exists() {
        if Instant::now() >= deadline {
            panic!(
                "marker {} never appeared within {timeout:?}",
                marker.display()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_marker_or_child(
    marker: &Path,
    timeout: Duration,
    child: &mut std::process::Child,
    label: &str,
) {
    let deadline = Instant::now() + timeout;
    while !marker.exists() {
        if let Ok(Some(status)) = child.try_wait() {
            let mut stderr = String::new();
            if let Some(mut pipe) = child.stderr.take() {
                use std::io::Read as _;
                let _ = pipe.read_to_string(&mut stderr);
            }
            panic!(
                "{label} child exited ({status:?}) before marker {}: {stderr}",
                marker.display()
            );
        }
        if Instant::now() >= deadline {
            // The owning ChildGuard reaps this child while unwinding.
            panic!(
                "marker {} missing after {timeout:?} for {label}",
                marker.display()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_child_exit(child: &mut std::process::Child, timeout: Duration, label: &str) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let mut stderr = String::new();
                    if let Some(mut pipe) = child.stderr.take() {
                        use std::io::Read as _;
                        let _ = pipe.read_to_string(&mut stderr);
                    }
                    panic!("{label} child failed ({status:?}): {stderr}");
                }
                return;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("{label} child did not exit within {timeout:?}; killed it");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("{label} child wait failed: {e}"),
        }
    }
}

fn spawn_child(role: &str, dir: &Path) -> std::process::Child {
    let exe = std::env::current_exe().expect("current test executable");
    std::process::Command::new(&exe)
        .args(["--exact", "--ignored", "--nocapture", CHILD_ENTRY])
        .env(CHILD_ROLE_ENV, role)
        .env(CHILD_DIR_ENV, dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("failed to spawn {role} child via {}: {e}", exe.display()))
}

/// Scoped owner of one child this test spawned. The normal path discharges
/// it with [`ChildGuard::wait_success`]; any panic/timeout in between drops
/// the guard, which kills and reaps exactly that child. It never touches a
/// process this test did not spawn.
struct ChildGuard {
    label: &'static str,
    child: Option<std::process::Child>,
}

impl ChildGuard {
    fn spawn(label: &'static str, dir: &Path) -> Self {
        Self {
            label,
            child: Some(spawn_child(label, dir)),
        }
    }

    fn child(&mut self) -> &mut std::process::Child {
        self.child.as_mut().expect("child guard already discharged")
    }

    /// Wait for a clean exit and discharge the guard.
    fn wait_success(&mut self, timeout: Duration) {
        let mut child = self.child.take().expect("child guard already discharged");
        wait_child_exit(&mut child, timeout, self.label);
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // Failure or timeout path: never leave our own child running.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Ignored child entry (spawned by `two_process_stale_handle_regression`):
/// `peer` writes before and after the sibling `trimmer` process trims.
#[test]
#[ignore = "child entry point for two_process_stale_handle_regression"]
fn two_process_stale_handle_child_entry() {
    let Ok(role) = std::env::var(CHILD_ROLE_ENV) else {
        return;
    };
    let dir = PathBuf::from(std::env::var(CHILD_DIR_ENV).expect("child dir env"));
    let path = dir.join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    let marker = |name: &str| -> PathBuf { dir.join(name) };

    match role.as_str() {
        "peer" => {
            let mut core = LogWriterCore::open_with_lock_timeout(
                &path,
                4096,
                Arc::clone(&health),
                Duration::from_secs(5),
            )
            .expect("peer log core");
            assert!(
                core.write_batch(b"peer-before\n", true),
                "peer before-write failed"
            );
            fs::write(marker("peer-ready"), std::process::id().to_string())
                .expect("peer ready marker");
            wait_for_marker(&marker("peer-go"), Duration::from_secs(30));
            assert!(
                core.write_batch(b"peer-after\n", true),
                "peer after-write failed"
            );
            fs::write(marker("peer-done"), std::process::id().to_string())
                .expect("peer done marker");
        }
        "trimmer" => {
            wait_for_marker(&marker("peer-ready"), Duration::from_secs(30));
            let mut core = LogWriterCore::open_with_lock_timeout(
                &path,
                64,
                Arc::clone(&health),
                Duration::from_secs(5),
            )
            .expect("trimmer log core");
            let batch = "trim-line-000\n".repeat(16);
            assert!(
                core.write_batch(batch.as_bytes(), true),
                "trimmer batch failed"
            );
            assert_eq!(
                health.trim_errors.load(Ordering::Relaxed),
                0,
                "trimmer must trim cleanly through the lock protocol"
            );
            fs::write(marker("trimmer-done"), std::process::id().to_string())
                .expect("trimmer done marker");
        }
        other => panic!("unknown child role {other}"),
    }
}

/// Two independent new-version processes: A writes, B trims, A writes again.
/// A's post-trim row must be present in the live file.
#[test]
fn two_process_stale_handle_regression() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");

    let mut peer = ChildGuard::spawn("peer", dir.path());
    wait_for_marker_or_child(
        &dir.path().join("peer-ready"),
        Duration::from_secs(30),
        peer.child(),
        "peer",
    );

    let mut trimmer = ChildGuard::spawn("trimmer", dir.path());
    wait_for_marker_or_child(
        &dir.path().join("trimmer-done"),
        Duration::from_secs(60),
        trimmer.child(),
        "trimmer",
    );
    trimmer.wait_success(Duration::from_secs(30));

    fs::write(dir.path().join("peer-go"), b"").expect("release peer");
    wait_for_marker_or_child(
        &dir.path().join("peer-done"),
        Duration::from_secs(30),
        peer.child(),
        "peer",
    );
    peer.wait_success(Duration::from_secs(30));

    let live = fs::read_to_string(&path).unwrap();
    assert!(
        !live.contains("peer-before\n"),
        "the sibling trim must actually have dropped the peer's early row: {live:?}"
    );
    assert!(
        live.contains("peer-after\n"),
        "peer's post-trim row missing from the live file: {live:?}"
    );

    // Both markers carry the writer's own pid: prove this really was two
    // independent OS processes, not the parent test process.
    let peer_pid: u32 = fs::read_to_string(dir.path().join("peer-done"))
        .expect("peer done marker contents")
        .trim()
        .parse()
        .expect("peer pid");
    let trimmer_pid: u32 = fs::read_to_string(dir.path().join("trimmer-done"))
        .expect("trimmer done marker contents")
        .trim()
        .parse()
        .expect("trimmer pid");
    assert_ne!(peer_pid, trimmer_pid, "peer and trimmer must differ");
    assert_ne!(peer_pid, std::process::id(), "peer must not be the parent");
    assert_ne!(
        trimmer_pid,
        std::process::id(),
        "trimmer must not be the parent"
    );
    eprintln!(
        "two-process regression: peer pid {peer_pid}, trimmer pid {trimmer_pid}, parent pid {}",
        std::process::id()
    );
}

// --- Failure paths (per-batch) -----------------------------------------

#[test]
fn write_batch_lock_timeout_counts_one_error_then_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "seed\n").unwrap();

    let holder = open_lock_file(&lock_path(&path)).expect("open sidecar");
    holder.try_lock().expect("hold the sidecar lock");

    let mut core = LogWriterCore::open_with_lock_timeout(
        &path,
        1024,
        Arc::clone(&health),
        Duration::from_millis(50),
    )
    .expect("open log core");
    assert!(!core.write_batch(b"blocked\n", true));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.written_bytes.load(Ordering::Relaxed), 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), "seed\n");

    holder.unlock().expect("release the sidecar lock");
    drop(holder);
    assert!(
        core.write_batch(b"recovered\n", true),
        "next batch opens a fresh sidecar handle and succeeds"
    );
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert!(fs::read_to_string(&path).unwrap().ends_with("recovered\n"));
}

#[test]
fn write_batch_sidecar_open_failure_counts_one_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "seed\n").unwrap();
    // A directory at the sidecar path makes `open_lock_file` fail for real.
    fs::create_dir(lock_path(&path)).unwrap();

    let mut core = LogWriterCore::open(&path, 1024, Arc::clone(&health)).expect("open log core");
    assert!(!core.write_batch(b"lost\n", true));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.written_bytes.load(Ordering::Relaxed), 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), "seed\n");
}

#[test]
fn write_batch_log_open_failure_counts_one_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    // The log path itself is a directory, so `open_append` fails for real.
    fs::create_dir(&path).unwrap();

    let mut core = LogWriterCore::open(&path, 1 << 40, Arc::clone(&health)).expect("open log core");
    assert!(!core.write_batch(b"lost\n", true));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.written_bytes.load(Ordering::Relaxed), 0);
}

#[test]
fn write_batch_write_failure_counts_one_error_and_no_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    let mut core = LogWriterCore::open(&path, 1024, Arc::clone(&health)).expect("open log core");

    inject_failure(InjectedFailure::Write);
    assert!(!core.write_batch(b"dropped\n", true));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.written_bytes.load(Ordering::Relaxed), 0);
    assert_eq!(core.written, 0);
    assert_eq!(
        fs::read(&path).map(|b| b.len()).unwrap_or(0),
        0,
        "a failed write must not extend the file"
    );

    assert!(core.write_batch(b"kept\n", true), "next batch proceeds");
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
}

#[test]
fn write_batch_caller_flush_failure_counts_one_error_but_keeps_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    let mut core = LogWriterCore::open(&path, 1024, Arc::clone(&health)).expect("open log core");

    inject_failure(InjectedFailure::Flush);
    assert!(!core.write_batch(b"flushed-later\n", true));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    // Bytes are counted before any flush, per spec step 4.
    assert_eq!(health.written_bytes.load(Ordering::Relaxed), 14);
    assert_eq!(core.written, 14);
}

#[test]
fn write_batch_pre_trim_flush_failure_skips_trim() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "seed-1\nseed-2\nseed-3\n").unwrap(); // 21 bytes

    let mut core = LogWriterCore::open(&path, 32, Arc::clone(&health)).expect("open log core");
    inject_failure(InjectedFailure::Flush);
    // No caller flush: only the pre-trim flush runs, and it fails.
    assert!(!core.write_batch(b"batch-1\nbatch-2\nbatch-3\nbatch-4\nbatch-5\n", false));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 0);
    let content = fs::read_to_string(&path).unwrap();
    assert!(
        content.starts_with("seed-1\n"),
        "a skipped trim must keep the pre-trim content: {content:?}"
    );
    assert!(content.contains("batch-5\n"));
    assert_eq!(core.written, content.len() as u64);
}

#[test]
fn write_batch_trim_failure_backs_off_without_failing_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "seed-1\nseed-2\nseed-3\n").unwrap(); // 21 bytes

    let mut core = LogWriterCore::open(&path, 32, Arc::clone(&health)).expect("open log core");
    inject_failure(InjectedFailure::Trim);
    assert!(
        core.write_batch(b"batch-1\nbatch-2\nbatch-3\nbatch-4\nbatch-5\n", false),
        "a failed trim alone must not fail the batch"
    );
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
    let content = fs::read_to_string(&path).unwrap();
    assert!(
        content.starts_with("seed-1\n"),
        "a failed trim must keep the file: {content:?}"
    );
    assert_eq!(core.written, content.len() as u64);
    assert_eq!(
        core.next_trim_at,
        content.len() as u64 + 32,
        "a failed trim advances the threshold so it backs off"
    );
}

#[test]
fn write_batch_success_path_unlock_failure_counts_one_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    let mut core = LogWriterCore::open(&path, 1024, Arc::clone(&health)).expect("open log core");

    inject_failure(InjectedFailure::Unlock);
    assert!(!core.write_batch(b"unlocked-late\n", true));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert!(fs::read_to_string(&path).unwrap().contains("unlocked-late"));

    // Dropping the local handle released the OS lock.
    assert!(core.write_batch(b"after\n", true));
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
}

#[test]
fn early_write_failure_with_drop_unlock_failure_counts_single_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    let mut core = LogWriterCore::open(&path, 1024, Arc::clone(&health)).expect("open log core");

    inject_failure(InjectedFailure::Write);
    inject_failure(InjectedFailure::Unlock);
    assert!(!core.write_batch(b"lost\n", true));
    assert_eq!(
        health.write_errors.load(Ordering::Relaxed),
        1,
        "guard-drop unlock failure must not count a second write_error"
    );
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 0);
    assert!(
        !injected_failure_pending(InjectedFailure::Unlock),
        "the guard drop must have consumed the injected unlock failure"
    );
    assert!(
        core.write_batch(b"kept\n", true),
        "the guard drop released the OS lock; the next batch succeeds"
    );
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
}

/// Spec wording: a *log-open* failure plus a guard-drop unlock failure must
/// still count exactly one `write_error`. The open failure is real (the log
/// path is a directory, so `open_append` fails after the sidecar lock was
/// already taken); only the unlock failure is injected.
#[test]
fn early_log_open_failure_with_drop_unlock_failure_counts_single_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    // Real log-open failure: the log path itself is a directory.
    fs::create_dir(&path).unwrap();
    let mut core = LogWriterCore::open(&path, 1 << 40, Arc::clone(&health)).expect("open log core");

    inject_failure(InjectedFailure::Unlock);
    assert!(!core.write_batch(b"lost\n", true));
    assert_eq!(
        health.write_errors.load(Ordering::Relaxed),
        1,
        "log-open failure plus guard-drop unlock failure counts exactly one write_error"
    );
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 0);
    assert_eq!(health.written_bytes.load(Ordering::Relaxed), 0);
    assert!(
        !injected_failure_pending(InjectedFailure::Unlock),
        "the guard drop must have consumed the injected unlock failure"
    );

    // The guard drop released the OS lock, so once the blocking directory is
    // gone the very next batch lands on disk.
    fs::remove_dir(&path).unwrap();
    assert!(
        core.write_batch(b"kept\n", true),
        "the guard drop released the OS lock; the next batch succeeds"
    );
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 1);
    assert!(fs::read_to_string(&path).unwrap().contains("kept\n"));
}

// --- Initial-open paths -------------------------------------------------

#[test]
fn open_parent_creation_failure_returns_none_without_counters() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "not a directory\n").unwrap();
    let path = blocker.join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());

    assert!(LogWriterCore::open(&path, 1024, Arc::clone(&health)).is_none());
    let snap = health.snapshot(0);
    assert_eq!(snap.write_errors, 0);
    assert_eq!(snap.trim_errors, 0);
    assert!(!path.exists());
}

#[test]
fn open_under_limit_does_not_trim_or_count() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "under-limit\n").unwrap();

    let core = LogWriterCore::open(&path, 1024, Arc::clone(&health)).expect("open log core");
    assert_eq!(core.written, 12);
    assert_eq!(core.next_trim_at, 12 + 1024);
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 0);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
    assert!(
        !lock_path(&path).exists(),
        "no lock acquisition below the limit"
    );
}

#[test]
fn open_lock_open_failure_counts_trim_error_and_keeps_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "x".repeat(100)).unwrap();
    fs::create_dir(lock_path(&path)).unwrap();

    let core = LogWriterCore::open(&path, 64, Arc::clone(&health)).expect("open log core");
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
    assert_eq!(core.written, 100);
    assert_eq!(core.next_trim_at, 164);
    assert_eq!(
        fs::read_to_string(&path).unwrap().len(),
        100,
        "a failed initial trim keeps the on-disk size"
    );
}

#[test]
fn open_lock_acquisition_failure_counts_trim_error_and_keeps_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "x".repeat(100)).unwrap();

    let holder = open_lock_file(&lock_path(&path)).expect("open sidecar");
    holder.try_lock().expect("hold the sidecar lock");

    let core = LogWriterCore::open_with_lock_timeout(
        &path,
        64,
        Arc::clone(&health),
        Duration::from_millis(30),
    )
    .expect("open log core");
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
    assert_eq!(core.written, 100);
    assert_eq!(core.next_trim_at, 164);
    assert_eq!(fs::read_to_string(&path).unwrap().len(), 100);

    holder.unlock().expect("release the sidecar lock");
}

#[test]
fn open_trim_failure_counts_trim_error_and_keeps_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "line-1\nline-2\nline-3\nline-4\n").unwrap(); // 28 bytes

    inject_failure(InjectedFailure::Trim);
    let core = LogWriterCore::open(&path, 16, Arc::clone(&health)).expect("open log core");
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
    assert_eq!(core.written, 28);
    assert_eq!(core.next_trim_at, 44);
    assert_eq!(fs::read_to_string(&path).unwrap().len(), 28);
}

#[test]
fn open_trim_success_with_unlock_failure_keeps_trim_and_counts_trim_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let health = Arc::new(HealthCounters::new());
    fs::write(&path, "line-1\nline-2\nline-3\nline-4\n").unwrap(); // 28 bytes

    inject_failure(InjectedFailure::Unlock);
    let core = LogWriterCore::open(&path, 16, Arc::clone(&health)).expect("open log core");
    assert_eq!(health.trim_errors.load(Ordering::Relaxed), 1);
    assert_eq!(health.write_errors.load(Ordering::Relaxed), 0);
    let disk = fs::read_to_string(&path).unwrap();
    assert!(
        disk.len() < 28,
        "the initial trim itself must have applied: {disk:?}"
    );
    assert_eq!(core.written, disk.len() as u64);
    assert_eq!(core.next_trim_at, disk.len() as u64 + 16);
}

#[test]
fn writer_loop_counts_one_error_per_flush_only_batch_when_core_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unified.jsonl");
    let (tx, rx) = mpsc::sync_channel::<WriterMsg>(8);
    let health = Arc::new(HealthCounters::new());
    let thread_health = Arc::clone(&health);
    let writer_path = path.clone();
    let handle = std::thread::Builder::new()
        .name("unified-log-writer".to_string())
        .spawn(move || writer_loop(rx, thread_health, writer_path, MAX_SIZE, failing_open))
        .expect("spawn writer loop");

    // Each flush-only batch must count exactly one error; the first call is
    // acked before the second is sent, so the batches cannot coalesce.
    assert!(!request_flush(&tx, Duration::from_secs(2)));
    assert!(!request_flush(&tx, Duration::from_secs(2)));
    assert_eq!(
        health.write_errors.load(Ordering::Relaxed),
        2,
        "one write_error per failed batch, not per queued command"
    );
    assert!(
        !path.exists(),
        "an unavailable core must not create a log file"
    );

    drop(tx);
    handle.join().unwrap();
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
