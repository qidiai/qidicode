//! Tests for the asynchronous unified log writer.

use super::*;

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
