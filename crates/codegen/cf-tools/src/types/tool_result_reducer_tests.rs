//! Tests for [`super`] (Phase 2A grep reducer).
//!
//! Kept in a sibling file so the production module stays under 1k lines.

use super::*;

// ---------------------------------------------------------------------------
// Test-only environment guard
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) static TEST_MODE: std::sync::Mutex<Option<ReducerMode>> = std::sync::Mutex::new(None);

/// Serialize tests that mutate the reducer env vars for the whole test.
#[cfg(test)]
pub(crate) fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// RAII override of the reducer flag for one test; also holds [`ENV_LOCK`] so
/// env-mutating tests stay serialized.
#[cfg(test)]
pub(crate) struct TestModeGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for TestModeGuard {
    fn drop(&mut self) {
        *TEST_MODE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

#[cfg(test)]
pub(crate) fn set_test_mode(mode: ReducerMode) -> TestModeGuard {
    let lock = env_lock();
    *TEST_MODE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(mode);
    TestModeGuard { _lock: lock }
}

use crate::types::output::{GrepFileMatch, GrepLineMatch};

fn file(path: &str, count: usize, pad: usize) -> GrepFileMatch {
    GrepFileMatch {
        path: path.to_owned(),
        matches: (0..count)
            .map(|i| GrepLineMatch {
                line_number: i + 1,
                content: format!("{path}-match-{i}-{}", "x".repeat(pad)),
            })
            .collect(),
    }
}

fn grep_output_with(file_matches: Vec<GrepFileMatch>, stdout: Vec<u8>) -> GrepSearchOutput {
    let match_count: usize = file_matches.iter().map(|f| f.matches.len()).sum();
    GrepSearchOutput {
        stdout,
        stderr: Vec::new(),
        exit_code: 0,
        match_count,
        file_matches,
    }
}

/// Build a realistic `content`-mode stdout body matching `file_matches`.
fn render_stdout(matches: &[GrepFileMatch]) -> Vec<u8> {
    let total: usize = matches.iter().map(|f| f.matches.len()).sum();
    let mut body =
        format!("<workspace_result workspace_path=\"/ws\">\nFound {total} matching lines\n");
    for f in matches {
        body.push_str(&f.path);
        body.push('\n');
        for m in &f.matches {
            body.push_str(&format!("{}:{}\n", m.line_number, m.content));
        }
        body.push('\n');
    }
    body.push_str("</workspace_result>");
    body.into_bytes()
}

fn large_grep() -> GrepSearchOutput {
    let files: Vec<GrepFileMatch> = (0..12)
        .map(|i| file(&format!("src/module_{i}.rs"), 10, 60 + i))
        .collect();
    let stdout = render_stdout(&files);
    grep_output_with(files, stdout)
}

fn dir_is_empty_or_missing(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => true,
    }
}

#[test]
fn reducer_mode_parsing_defaults_off() {
    assert_eq!(ReducerMode::parse(None), ReducerMode::Off);
    assert_eq!(ReducerMode::parse(Some("off")), ReducerMode::Off);
    assert_eq!(ReducerMode::parse(Some("0")), ReducerMode::Off);
    assert_eq!(ReducerMode::parse(Some("")), ReducerMode::Off);
    assert_eq!(ReducerMode::parse(Some("junk")), ReducerMode::Off);
    assert_eq!(ReducerMode::parse(Some("grep")), ReducerMode::Grep);
    assert_eq!(ReducerMode::parse(Some("1")), ReducerMode::Grep);
}

#[tokio::test]
async fn tool_result_reducer_flag_off_is_byte_identical() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let grep = large_grep();
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Off,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;
    assert_eq!(outcome.decision, ReducerDecision::FlagOff);
    assert_eq!(outcome.prompt_text, legacy);
    assert_eq!(outcome.model_visible_bytes, legacy.len());
    assert!(outcome.evidence_id.is_none());
    assert!(
        dir_is_empty_or_missing(dir.path()),
        "flag-off must not archive"
    );
}

#[tokio::test]
async fn tool_result_reducer_small_output_passthrough() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let grep = grep_output_with(
        vec![file("a.rs", 2, 5)],
        b"<workspace_result>\nsmall\n</workspace_result>".to_vec(),
    );
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;
    assert_eq!(outcome.decision, ReducerDecision::OutputTooSmall);
    assert_eq!(outcome.prompt_text, legacy);
    assert!(dir_is_empty_or_missing(dir.path()));
}

#[tokio::test]
async fn tool_result_reducer_error_and_stderr_passthrough() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());

    let mut failing = large_grep();
    failing.exit_code = 2;
    let legacy_error = String::from_utf8_lossy(&failing.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(failing),
        &legacy_error,
        None,
        &store,
    )
    .await;
    assert_eq!(outcome.decision, ReducerDecision::ErrorStatus);
    assert_eq!(outcome.prompt_text, legacy_error);

    let mut with_stderr = large_grep();
    with_stderr.stderr = b"rg: warning".to_vec();
    let legacy_stderr = String::from_utf8_lossy(&with_stderr.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(with_stderr),
        &legacy_stderr,
        None,
        &store,
    )
    .await;
    assert_eq!(outcome.decision, ReducerDecision::ErrorStatus);
    assert_eq!(outcome.prompt_text, legacy_stderr);
    assert!(dir_is_empty_or_missing(dir.path()));
}
#[tokio::test]
async fn tool_result_reducer_low_savings_passthrough() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    // 24 files with a single long match each: the summary can only drop a
    // few bytes, so it lands below the 10% saving gate.
    let files: Vec<GrepFileMatch> = (0..24)
        .map(|i| file(&format!("src/very_long_file_name_number_{i}.rs"), 1, 120))
        .collect();
    let stdout = render_stdout(&files);
    let grep = grep_output_with(files, stdout);
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    assert!(legacy.len() > MIN_REDUCE_BYTES);
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;
    assert_eq!(outcome.decision, ReducerDecision::LowSavings);
    assert_eq!(outcome.prompt_text, legacy);
    assert!(dir_is_empty_or_missing(dir.path()));
}

#[tokio::test]
async fn tool_result_reducer_large_grep_summary_and_archive() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let grep = large_grep();
    let raw_len = grep.stdout.len();
    let raw_stdout = grep.stdout.clone();
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        Some("session-42"),
        &store,
    )
    .await;

    assert!(
        outcome.applied(),
        "expected applied, got {:?}",
        outcome.decision
    );
    let summary = &outcome.prompt_text;
    assert!(
        summary.contains("retained 120 matches in 12 files"),
        "{summary}"
    );
    assert!(summary.contains("top files by matches:"), "{summary}");
    assert!(summary.contains("src/module_0.rs (10)"), "{summary}");
    assert!(summary.contains("[truncated: omitted"), "{summary}");
    let evidence_id = outcome.evidence_id.clone().expect("evidence id");
    assert!(evidence_id.starts_with("ev_"), "{evidence_id}");
    assert!(
        summary.contains(&format!("evidence_id={evidence_id}")),
        "{summary}"
    );
    assert!(summary.contains("src/module_0.rs:1:"), "{summary}");
    assert!(
        outcome.model_visible_bytes * 100 <= outcome.raw_bytes * 90,
        "savings below spec: {} -> {}",
        outcome.raw_bytes,
        outcome.model_visible_bytes
    );
    assert!(outcome.saved_bytes() > 0);

    let hash = &evidence_id[EVIDENCE_ID_PREFIX.len()..];
    let blob = std::fs::read(dir.path().join(format!("{hash}.txt"))).unwrap();
    assert_eq!(blob, raw_stdout);
    assert_eq!(blob.len(), raw_len);

    let meta_raw = std::fs::read(dir.path().join(format!("{hash}.json"))).unwrap();
    let meta: EvidenceMeta = serde_json::from_slice(&meta_raw).unwrap();
    assert_eq!(meta.evidence_id, evidence_id);
    assert_eq!(meta.tool, "grep");
    assert_eq!(meta.session_id.as_deref(), Some("session-42"));
    assert_eq!(meta.raw_bytes, raw_len);
    assert!(meta.complete);
    assert_eq!(meta.sha256, hash);
    assert!(meta.line_count > 0);
    assert!(meta.created_at.ends_with('Z'));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(format!("{hash}.txt")))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "evidence blob must be 0600");
    }
}

#[tokio::test]
async fn tool_result_reducer_evidence_write_failure_falls_back() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("not-a-dir");
    std::fs::write(&blocker, b"occupied").unwrap();
    let store = EvidenceStore::new(blocker.join("evidence"));
    let grep = large_grep();
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;
    assert_eq!(outcome.decision, ReducerDecision::EvidenceWriteFailed);
    assert_eq!(outcome.prompt_text, legacy);
    assert!(outcome.evidence_id.is_none());
}

#[tokio::test]
async fn tool_result_reducer_skips_non_grep_tool_and_output() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let grep = large_grep();
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();

    let other_tool = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "read_file",
        &ToolOutput::GrepSearch(grep.clone()),
        &legacy,
        None,
        &store,
    )
    .await;
    assert_eq!(other_tool.decision, ReducerDecision::ToolNotGrep);
    assert_eq!(other_tool.prompt_text, legacy);

    let other_output = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::Text(crate::types::output::TextOutput::from("not grep")),
        "not grep",
        None,
        &store,
    )
    .await;
    assert_eq!(other_output.decision, ReducerDecision::OutputNotGrepSearch);
    assert_eq!(other_output.prompt_text, "not grep");
}

#[test]
fn tool_result_reducer_evidence_retention_old_then_oversize_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path()).unwrap();

    for name in ["aaa", "bbb", "ccc"] {
        std::fs::write(dir.path().join(format!("{name}.txt")), b"0123456789").unwrap();
        std::fs::write(dir.path().join(format!("{name}.json")), b"{}").unwrap();
    }

    // Age cleanup: pretend "now" is 8 days later.
    let future =
        SystemTime::now() + Duration::from_secs(EVIDENCE_RETENTION_DAYS * 24 * 60 * 60 + 60);
    cleanup_dir_at(
        dir.path(),
        future,
        Duration::from_secs(EVIDENCE_RETENTION_DAYS * 24 * 60 * 60),
        EVIDENCE_MAX_BYTES,
        None,
    )
    .unwrap();
    for name in ["aaa", "bbb", "ccc"] {
        assert!(
            !dir.path().join(format!("{name}.txt")).exists(),
            "{name} should be aged out"
        );
        assert!(!dir.path().join(format!("{name}.json")).exists());
    }

    // Byte-cap cleanup: 3 x 10 bytes with a 20-byte cap keeps the newest
    // two and drops the oldest (write order, ties broken by name).
    for name in ["aaa", "bbb", "ccc"] {
        std::fs::write(dir.path().join(format!("{name}.txt")), b"0123456789").unwrap();
        std::fs::write(dir.path().join(format!("{name}.json")), b"{}").unwrap();
    }
    cleanup_dir_at(
        dir.path(),
        SystemTime::now(),
        Duration::from_secs(86_400),
        20,
        None,
    )
    .unwrap();
    assert!(
        !dir.path().join("aaa.txt").exists(),
        "oldest blob should be evicted first"
    );
    assert!(dir.path().join("bbb.txt").exists());
    assert!(dir.path().join("ccc.txt").exists());
}

#[test]
fn tool_result_reducer_evidence_id_validation_rejects_bad_values() {
    assert!(parse_evidence_hash("ev_").is_err());
    assert!(parse_evidence_hash("missing-prefix").is_err());
    assert!(parse_evidence_hash("ev_../escape").is_err());
    assert!(parse_evidence_hash(&format!("ev_{}", "A".repeat(64))).is_err());
    assert!(parse_evidence_hash(&format!("ev_{}", "a".repeat(64))).is_ok());
}

/// Source grep output can already be truncated by the tool itself. The
/// summary must say `retained` and `unknown` instead of presenting the
/// visible count as the total.
#[tokio::test]
async fn tool_result_reducer_source_truncation_marks_incomplete_and_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let base = large_grep();
    let stdout = String::from_utf8(base.stdout.clone()).unwrap().replace(
        "</workspace_result>",
        "... [at least 40 lines truncated] ...\n</workspace_result>",
    );
    let grep = grep_output_with(base.file_matches.clone(), stdout.into_bytes());
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;

    assert!(outcome.applied(), "got {:?}", outcome.decision);
    let summary = &outcome.prompt_text;
    assert!(summary.contains("retained 120 matches"), "{summary}");
    assert!(
        summary.contains("source tool output was already truncated"),
        "{summary}"
    );
    assert!(
        summary.contains("omitted unknown matches and unknown files"),
        "{summary}"
    );

    let evidence_id = outcome.evidence_id.clone().expect("evidence id");
    let hash = &evidence_id[EVIDENCE_ID_PREFIX.len()..];
    let meta_raw = std::fs::read(dir.path().join(format!("{hash}.json"))).unwrap();
    let meta: EvidenceMeta = serde_json::from_slice(&meta_raw).unwrap();
    assert!(
        !meta.complete,
        "source-truncated evidence must be marked incomplete"
    );
}

fn content_fallback_stdout(files: &[(&str, usize)], pad: usize, with_headings: bool) -> Vec<u8> {
    let pad = "x".repeat(pad);
    let total: usize = files.iter().map(|(_, count)| *count).sum();
    let mut stdout =
        format!("<workspace_result workspace_path=\"/ws\">\nFound {total} matching lines\n");
    let mut line = 1usize;
    for (path, count) in files {
        if with_headings {
            stdout.push_str(path);
            stdout.push('\n');
        }
        for _ in 0..*count {
            stdout.push_str(&format!("{line}:line-{line}-{pad}\n"));
            line += 1;
        }
        stdout.push('\n');
    }
    stdout.push_str("</workspace_result>");
    stdout.into_bytes()
}

/// `content` fallback (no `file_matches`) must group by file headings, not
/// count every match line as a file.
#[tokio::test]
async fn tool_result_reducer_content_fallback_groups_files_not_lines() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let files = [("src/a.rs", 10usize), ("src/b.rs", 10), ("src/c.rs", 10)];
    let stdout = content_fallback_stdout(&files, 100, true);
    let mut grep = grep_output_with(Vec::new(), stdout);
    grep.match_count = 30;
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    assert!(legacy.len() > MIN_REDUCE_BYTES);

    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;
    assert!(outcome.applied(), "got {:?}", outcome.decision);
    let summary = &outcome.prompt_text;
    assert!(
        summary.contains("retained 30 matches in 3 files"),
        "{summary}"
    );
    assert!(summary.contains("src/a.rs (10)"), "{summary}");
    assert!(!summary.contains("30 files"), "{summary}");
}

/// Without headings the file count is unknowable: say so instead of guessing.
#[tokio::test]
async fn tool_result_reducer_content_fallback_unknown_files_when_no_heading() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let files = [("ignored", 30usize)];
    let stdout = content_fallback_stdout(&files, 100, false);
    let mut grep = grep_output_with(Vec::new(), stdout);
    grep.match_count = 30;
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();

    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;
    assert!(outcome.applied(), "got {:?}", outcome.decision);
    let summary = &outcome.prompt_text;
    assert!(
        summary.contains("retained 30 matches in an unknown number of files"),
        "{summary}"
    );
    assert!(
        summary.contains("omitted 10 matches and unknown files"),
        "{summary}"
    );
}

#[test]
fn tool_result_reducer_detects_all_known_truncation_markers() {
    for marker in [
        "Found at least 199 matching lines",
        "... [at least 40 lines truncated] ...",
        "showing first 20 of 199 results",
        "output capped at 200",
        "results truncated",
    ] {
        assert!(
            detect_source_truncation(marker),
            "marker not detected: {marker}"
        );
    }
    assert!(!detect_source_truncation(
        "Found 10 matching lines\nsrc/a.rs\n1:hit"
    ));
}

/// The real grep header (`Found at least N matching lines`) means the tool
/// already truncated: report `retained`, unknown totals, and `complete=false`.
#[tokio::test]
async fn tool_result_reducer_real_found_at_least_marker_marks_incomplete() {
    let dir = tempfile::tempdir().unwrap();
    let store = EvidenceStore::new(dir.path());
    let base = large_grep();
    let stdout = String::from_utf8(base.stdout.clone()).unwrap().replace(
        "Found 120 matching lines",
        "Found at least 199 matching lines",
    );
    assert!(stdout.contains("Found at least 199 matching lines"));
    let grep = grep_output_with(base.file_matches.clone(), stdout.into_bytes());
    let legacy = String::from_utf8_lossy(&grep.stdout).into_owned();
    let outcome = reduce_tool_output_with_store(
        ReducerMode::Grep,
        "grep",
        &ToolOutput::GrepSearch(grep),
        &legacy,
        None,
        &store,
    )
    .await;

    assert!(outcome.applied(), "got {:?}", outcome.decision);
    let summary = &outcome.prompt_text;
    assert!(summary.contains("retained 120 matches"), "{summary}");
    assert!(
        summary.contains("source tool output was already truncated"),
        "{summary}"
    );
    assert!(
        summary.contains("omitted unknown matches and unknown files"),
        "{summary}"
    );

    let evidence_id = outcome.evidence_id.clone().expect("evidence id");
    let hash = &evidence_id[EVIDENCE_ID_PREFIX.len()..];
    let meta_raw = std::fs::read(dir.path().join(format!("{hash}.json"))).unwrap();
    let meta: EvidenceMeta = serde_json::from_slice(&meta_raw).unwrap();
    assert!(
        !meta.complete,
        "Found at least N must mark evidence incomplete"
    );
}
