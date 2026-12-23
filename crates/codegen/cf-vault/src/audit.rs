//! Append-only, secret-free vault audit log (`audit.jsonl`).

use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_AUDIT_BYTES: u64 = 512 * 1024;
const RETAIN_LINES: usize = 500;

#[derive(Debug, Serialize)]
pub struct AuditEntry<'a> {
    pub ts: u64,
    pub action: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<&'a str>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<&'a str>,
}

impl<'a> AuditEntry<'a> {
    pub fn new(action: &'a str, ok: bool) -> Self {
        Self {
            ts: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            action,
            account: None,
            tool: None,
            ok,
            detail: None,
        }
    }

    pub fn account(mut self, account: &'a str) -> Self {
        self.account = Some(account);
        self
    }

    pub fn tool(mut self, tool: &'a str) -> Self {
        self.tool = Some(tool);
        self
    }

    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = Some(detail);
        self
    }
}

/// Best-effort append; failures are logged and never block vault operations.
pub fn append_audit(path: &Path, entry: &AuditEntry<'_>) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    rotate_if_needed(path);
    let line = match serde_json::to_string(entry) {
        Ok(line) => line,
        Err(err) => {
            tracing::debug!(error = %err, "vault audit serialization failed");
            return;
        }
    };
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(mut file) => {
            if let Err(err) = writeln!(file, "{line}") {
                tracing::debug!(error = %err, "vault audit write failed");
            }
        }
        Err(err) => {
            tracing::debug!(error = %err, "vault audit open failed");
        }
    }
}

fn rotate_if_needed(path: &Path) {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size <= MAX_AUDIT_BYTES {
        return;
    }
    let Ok(content) = fs::read_to_string(path) else {
        return;
    };
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(RETAIN_LINES);
    let kept = lines[start..].join("\n");
    let _ = crate::store::atomic_write(path, format!("{kept}\n").as_bytes());
}
