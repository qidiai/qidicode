//! Goal-private shared blackboard with lightweight git-like versioning.
//!
//! Storage lives under `<goal_scratch_root>/blackboard/` and is removed
//! automatically when the goal completes (the goal scratch root is wiped by
//! `GoalTracker::complete()`). It never touches global memory storage.
//!
//! Layout:
//! - `main.jsonl` — append-only event log for the main branch
//! - `branches/<branch>.jsonl` — append-only event log for a subagent branch
//! - `meta.json` — branch bases/heads
//! - `.lock` — exclusive file lock for mutating operations
//!
//! Replay tolerates a truncated/corrupted final line (crash recovery).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use fs2::FileExt;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub mod tools;
pub use tools::{
    BlackboardDiffTool, BlackboardListTool, BlackboardMergeTool, BlackboardReadTool,
    BlackboardRollbackTool, BlackboardSearchTool, BlackboardWriteTool,
};

pub const BLACKBOARD_DIR_NAME: &str = "blackboard";
pub const BLACKBOARD_MAIN_BRANCH: &str = "main";
pub const BLACKBOARD_MAX_BODY_BYTES: usize = 4096;
pub const BLACKBOARD_MAX_ENTRIES_PER_BRANCH: usize = 500;
pub const BLACKBOARD_MAX_TOTAL_BYTES: usize = 1024 * 1024;
pub const BLACKBOARD_MAX_KEY_CHARS: usize = 256;
pub const BLACKBOARD_MAX_REFS: usize = 32;
pub const BLACKBOARD_MAX_REF_CHARS: usize = 512;

pub const BLACKBOARD_WRITE_TOOL_NAME: &str = "blackboard_write";
pub const BLACKBOARD_READ_TOOL_NAME: &str = "blackboard_read";
pub const BLACKBOARD_LIST_TOOL_NAME: &str = "blackboard_list";
pub const BLACKBOARD_SEARCH_TOOL_NAME: &str = "blackboard_search";
pub const BLACKBOARD_MERGE_TOOL_NAME: &str = "blackboard_merge";
pub const BLACKBOARD_DIFF_TOOL_NAME: &str = "blackboard_diff";
pub const BLACKBOARD_ROLLBACK_TOOL_NAME: &str = "blackboard_rollback";

pub const BLACKBOARD_TOOL_NAMES: &[&str] = &[
    BLACKBOARD_WRITE_TOOL_NAME,
    BLACKBOARD_READ_TOOL_NAME,
    BLACKBOARD_LIST_TOOL_NAME,
    BLACKBOARD_SEARCH_TOOL_NAME,
    BLACKBOARD_MERGE_TOOL_NAME,
    BLACKBOARD_DIFF_TOOL_NAME,
    BLACKBOARD_ROLLBACK_TOOL_NAME,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlackboardKind {
    Finding,
    Decision,
    Todo,
    Evidence,
    Risk,
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlackboardStatus {
    Open,
    Verified,
    Resolved,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlackboardOp {
    Set,
    Delete,
    Resolve,
    Merge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlackboardEvent {
    pub rev: u64,
    #[serde(default)]
    pub parent_rev: Option<u64>,
    pub branch: String,
    pub author: String,
    pub ts: String,
    pub op: BlackboardOp,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub kind: Option<BlackboardKind>,
    #[serde(default)]
    pub status: Option<BlackboardStatus>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_base: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlackboardEntry {
    pub key: String,
    pub kind: BlackboardKind,
    pub status: BlackboardStatus,
    pub body: String,
    #[serde(default)]
    pub refs: Vec<String>,
    pub author: String,
    pub ts: String,
    pub rev: u64,
}

impl BlackboardEntry {
    fn same_content(&self, other: &BlackboardEntry) -> bool {
        self.kind == other.kind
            && self.status == other.status
            && self.body == other.body
            && self.refs == other.refs
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlackboardDiffEntry {
    pub key: String,
    pub change: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<BlackboardEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<BlackboardEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeConflict {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<BlackboardEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mine: Option<BlackboardEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theirs: Option<BlackboardEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeOutcome {
    pub branch: String,
    pub merged_keys: Vec<String>,
    pub conflicts: Vec<MergeConflict>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlackboardWriteInput {
    pub key: String,
    #[serde(default = "default_kind")]
    pub kind: BlackboardKind,
    #[serde(default = "default_status")]
    pub status: BlackboardStatus,
    pub body: String,
    #[serde(default)]
    pub refs: Vec<String>,
}

fn default_kind() -> BlackboardKind {
    BlackboardKind::Finding
}
fn default_status() -> BlackboardStatus {
    BlackboardStatus::Open
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlackboardRole {
    Main { goal_id: String },
    Subagent { goal_id: String, branch_id: String },
}

#[derive(Debug, Clone)]
pub struct BlackboardAccess {
    pub root: PathBuf,
    pub role: BlackboardRole,
    pub read_only: bool,
}

impl BlackboardAccess {
    pub fn goal_id(&self) -> &str {
        match &self.role {
            BlackboardRole::Main { goal_id } | BlackboardRole::Subagent { goal_id, .. } => {
                goal_id
            }
        }
    }

    pub fn branch_id(&self) -> &str {
        match &self.role {
            BlackboardRole::Main { .. } => BLACKBOARD_MAIN_BRANCH,
            BlackboardRole::Subagent { branch_id, .. } => branch_id,
        }
    }

    pub fn is_main(&self) -> bool {
        matches!(self.role, BlackboardRole::Main { .. })
    }
}

/// Shared handle registered in tool `Resources`. `None` means no active goal
/// (the per-turn defs projection hides blackboard tools in that case).
#[derive(Debug, Clone, Default)]
pub struct BlackboardHandle(pub Arc<RwLock<Option<BlackboardAccess>>>);

impl BlackboardHandle {
    pub fn new(access: Option<BlackboardAccess>) -> Self {
        Self(Arc::new(RwLock::new(access)))
    }

    pub fn set(&self, access: BlackboardAccess) {
        if let Ok(mut guard) = self.0.write() {
            *guard = Some(access);
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.0.write() {
            *guard = None;
        }
    }

    pub fn get(&self) -> Option<BlackboardAccess> {
        self.0.read().ok().and_then(|guard| guard.clone())
    }

    pub fn is_active(&self) -> bool {
        self.get().is_some()
    }
}

#[derive(thiserror::Error, Debug)]
pub enum BlackboardError {
    #[error("blackboard I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("blackboard JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid blackboard branch id: {0}")]
    InvalidBranch(String),
    #[error("blackboard branch not found: {0}")]
    BranchNotFound(String),
    #[error("blackboard key invalid: {0}")]
    InvalidKey(String),
    #[error("blackboard entry too large: {0}")]
    TooLarge(String),
    #[error("blackboard limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("blackboard log corrupted: {0}")]
    Corrupted(String),
    #[error("blackboard permission denied: {0}")]
    PermissionDenied(String),
    #[error("blackboard entry not found: {0}")]
    NotFound(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Meta {
    #[serde(default)]
    branches: BTreeMap<String, BranchMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BranchMeta {
    base_rev: u64,
    head_rev: u64,
    #[serde(default)]
    author: String,
}

struct FileLock {
    file: File,
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

#[derive(Debug, Clone)]
pub struct BlackboardStore {
    root: PathBuf,
}

impl BlackboardStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn main_log(&self) -> PathBuf {
        self.root.join("main.jsonl")
    }

    fn branches_dir(&self) -> PathBuf {
        self.root.join("branches")
    }

    fn branch_log(&self, branch: &str) -> PathBuf {
        self.branches_dir().join(format!("{branch}.jsonl"))
    }

    fn meta_path(&self) -> PathBuf {
        self.root.join("meta.json")
    }

    fn lock_path(&self) -> PathBuf {
        self.root.join(".lock")
    }

    fn ensure_layout(&self) -> Result<(), BlackboardError> {
        validate_root(&self.root)?;
        fs::create_dir_all(self.branches_dir())?;
        Ok(())
    }

    fn lock(&self) -> Result<FileLock, BlackboardError> {
        self.ensure_layout()?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(self.lock_path())?;
        file.lock_exclusive()?;
        Ok(FileLock { file })
    }

    fn read_meta(&self) -> Result<Meta, BlackboardError> {
        let path = self.meta_path();
        if !path.exists() {
            return Ok(Meta::default());
        }
        let text = fs::read_to_string(&path)?;
        if text.trim().is_empty() {
            return Ok(Meta::default());
        }
        match serde_json::from_str::<Meta>(&text) {
            Ok(mut meta) => {
                meta.branches.entry(BLACKBOARD_MAIN_BRANCH.to_string()).or_insert(
                    BranchMeta {
                        base_rev: 0,
                        head_rev: 0,
                        author: "main".to_string(),
                    },
                );
                Ok(meta)
            }
            Err(_) => Ok(Meta::default()),
        }
    }

    fn write_meta(&self, meta: &Meta) -> Result<(), BlackboardError> {
        let tmp = self.root.join("meta.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(meta)?)?;
        if self.meta_path().exists() {
            let _ = fs::remove_file(self.meta_path());
        }
        fs::rename(&tmp, self.meta_path())?;
        Ok(())
    }

    /// Read events from a JSONL log, tolerating a truncated/corrupted final
    /// line (crash recovery).
    fn read_events(&self, path: &Path) -> Result<Vec<BlackboardEvent>, BlackboardError> {
        if !path.exists() {
            return Ok(Vec::new());
        }
        let mut text = String::new();
        File::open(path)?.read_to_string(&mut text)?;
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let mut events = Vec::new();
        let mut prev_rev = 0u64;
        for (idx, line) in lines.iter().enumerate() {
            match serde_json::from_str::<BlackboardEvent>(line) {
                Ok(ev) => {
                    if ev.rev <= prev_rev {
                        return Err(BlackboardError::Corrupted(format!(
                            "non-monotonic rev {} after {} in {}",
                            ev.rev,
                            prev_rev,
                            path.display()
                        )));
                    }
                    prev_rev = ev.rev;
                    events.push(ev);
                }
                Err(_) if idx + 1 == lines.len() => {
                    // Truncated final line: ignore it (crash recovery).
                    break;
                }
                Err(e) => {
                    return Err(BlackboardError::Corrupted(format!(
                        "bad event at line {} in {}: {e}",
                        idx + 1,
                        path.display()
                    )));
                }
            }
        }
        Ok(events)
    }

    fn append_event(&self, path: &Path, event: &BlackboardEvent) -> Result<(), BlackboardError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let line = serde_json::to_string(event)?;
        let line_len = line.len() + 1;
        let existing_len = if path.exists() {
            fs::metadata(path)?.len() as usize
        } else {
            0
        };
        if existing_len + line_len > BLACKBOARD_MAX_TOTAL_BYTES {
            return Err(BlackboardError::LimitExceeded(format!(
                "log would exceed {BLACKBOARD_MAX_TOTAL_BYTES} bytes"
            )));
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_data()?;
        Ok(())
    }

    fn truncate_tail_if_corrupt(&self, path: &Path) -> Result<(), BlackboardError> {
        if !path.exists() {
            return Ok(());
        }
        let mut text = String::new();
        File::open(path)?.read_to_string(&mut text)?;
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if let Some(last) = lines.last()
            && serde_json::from_str::<BlackboardEvent>(last).is_err()
        {
            // Drop the corrupt tail line by rewriting the valid prefix.
            let valid_len = lines[..lines.len() - 1]
                .iter()
                .map(|l| l.len() + 1)
                .sum::<usize>();
            let mut file = OpenOptions::new().write(true).open(path)?;
            file.set_len(valid_len as u64)?;
            file.seek(SeekFrom::Start(valid_len as u64))?;
            file.sync_data()?;
        }
        Ok(())
    }

    fn replay(events: &[BlackboardEvent]) -> BTreeMap<String, BlackboardEntry> {
        let mut state = BTreeMap::new();
        for ev in events {
            match ev.op {
                BlackboardOp::Set => {
                    let Some(kind) = ev.kind.clone() else { continue };
                    let status = ev.status.clone().unwrap_or(BlackboardStatus::Open);
                    let body = ev.body.clone().unwrap_or_default();
                    state.insert(
                        ev.key.clone(),
                        BlackboardEntry {
                            key: ev.key.clone(),
                            kind,
                            status,
                            body,
                            refs: ev.refs.clone(),
                            author: ev.author.clone(),
                            ts: ev.ts.clone(),
                            rev: ev.rev,
                        },
                    );
                }
                BlackboardOp::Delete => {
                    state.remove(&ev.key);
                }
                BlackboardOp::Resolve => {
                    if let Some(entry) = state.get_mut(&ev.key) {
                        entry.status = BlackboardStatus::Resolved;
                        entry.author = ev.author.clone();
                        entry.ts = ev.ts.clone();
                        entry.rev = ev.rev;
                    }
                }
                BlackboardOp::Merge => {}
            }
        }
        state
    }

    fn main_events(&self) -> Result<Vec<BlackboardEvent>, BlackboardError> {
        self.read_events(&self.main_log())
    }

    fn branch_events(&self, branch: &str) -> Result<Vec<BlackboardEvent>, BlackboardError> {
        if branch == BLACKBOARD_MAIN_BRANCH {
            return self.main_events();
        }
        self.read_events(&self.branch_log(branch))
    }

    fn main_state_at(
        events: &[BlackboardEvent],
        rev: u64,
    ) -> BTreeMap<String, BlackboardEntry> {
        let subset: Vec<BlackboardEvent> = events
            .iter()
            .filter(|e| e.rev <= rev)
            .cloned()
            .collect();
        Self::replay(&subset)
    }

    pub fn main_state(&self) -> Result<BTreeMap<String, BlackboardEntry>, BlackboardError> {
        let events = self.main_events()?;
        Ok(Self::replay(&events))
    }

    pub fn branch_state(
        &self,
        branch: &str,
    ) -> Result<BTreeMap<String, BlackboardEntry>, BlackboardError> {
        if branch == BLACKBOARD_MAIN_BRANCH {
            return self.main_state();
        }
        let meta = self.read_meta()?;
        let Some(bmeta) = meta.branches.get(branch) else {
            return Err(BlackboardError::BranchNotFound(branch.to_string()));
        };
        let main_events = self.main_events()?;
        let mut state = Self::main_state_at(&main_events, bmeta.base_rev);
        let events = self.branch_events(branch)?;
        for ev in events {
            Self::apply_event(&mut state, &ev);
        }
        Ok(state)
    }

    fn apply_event(state: &mut BTreeMap<String, BlackboardEntry>, ev: &BlackboardEvent) {
        match ev.op {
            BlackboardOp::Set => {
                if let Some(kind) = ev.kind.clone() {
                    state.insert(
                        ev.key.clone(),
                        BlackboardEntry {
                            key: ev.key.clone(),
                            kind,
                            status: ev.status.clone().unwrap_or(BlackboardStatus::Open),
                            body: ev.body.clone().unwrap_or_default(),
                            refs: ev.refs.clone(),
                            author: ev.author.clone(),
                            ts: ev.ts.clone(),
                            rev: ev.rev,
                        },
                    );
                }
            }
            BlackboardOp::Delete => {
                state.remove(&ev.key);
            }
            BlackboardOp::Resolve => {
                if let Some(entry) = state.get_mut(&ev.key) {
                    entry.status = BlackboardStatus::Resolved;
                    entry.author = ev.author.clone();
                    entry.ts = ev.ts.clone();
                    entry.rev = ev.rev;
                }
            }
            BlackboardOp::Merge => {}
        }
    }

    pub fn state_for(&self, access: &BlackboardAccess) -> Result<BTreeMap<String, BlackboardEntry>, BlackboardError> {
        self.branch_state(access.branch_id())
    }

    /// Create the blackboard layout and main branch. Idempotent and never
    /// wipes existing content (goal resume must keep the blackboard).
    pub fn init(&self) -> Result<(), BlackboardError> {
        let _lock = self.lock()?;
        self.init_locked()
    }

    fn init_locked(&self) -> Result<(), BlackboardError> {
        let main = self.main_log();
        if !main.exists() {
            File::create(&main)?;
        }
        let mut meta = self.read_meta()?;
        let main_events = self.main_events()?;
        let head = main_events.last().map(|e| e.rev).unwrap_or(0);
        meta.branches
            .entry(BLACKBOARD_MAIN_BRANCH.to_string())
            .and_modify(|m| {
                m.head_rev = m.head_rev.max(head);
            })
            .or_insert(BranchMeta {
                base_rev: 0,
                head_rev: head,
                author: "main".to_string(),
            });
        self.write_meta(&meta)?;
        Ok(())
    }

    pub fn create_branch(&self, branch: &str, author: &str) -> Result<(), BlackboardError> {
        validate_branch(branch)?;
        if branch == BLACKBOARD_MAIN_BRANCH {
            return Err(BlackboardError::InvalidBranch(
                "cannot create branch named main".to_string(),
            ));
        }
        let _lock = self.lock()?;
        self.init_locked()?;
        let mut meta = self.read_meta()?;
        if meta.branches.contains_key(branch) {
            // Idempotent: keep the existing branch and its base.
            return Ok(());
        }
        let main_events = self.main_events()?;
        let base_rev = main_events.last().map(|e| e.rev).unwrap_or(0);
        meta.branches.insert(
            branch.to_string(),
            BranchMeta {
                base_rev,
                head_rev: 0,
                author: author.to_string(),
            },
        );
        self.write_meta(&meta)?;
        let log = self.branch_log(branch);
        if !log.exists() {
            File::create(&log)?;
        }
        Ok(())
    }

    pub fn write_entry(
        &self,
        branch: &str,
        author: &str,
        input: &BlackboardWriteInput,
    ) -> Result<BlackboardEntry, BlackboardError> {
        validate_key(&input.key)?;
        if input.body.len() > BLACKBOARD_MAX_BODY_BYTES {
            return Err(BlackboardError::TooLarge(format!(
                "body is {} bytes, max {BLACKBOARD_MAX_BODY_BYTES}",
                input.body.len()
            )));
        }
        if input.refs.len() > BLACKBOARD_MAX_REFS {
            return Err(BlackboardError::TooLarge(format!(
                "too many refs ({}), max {BLACKBOARD_MAX_REFS}",
                input.refs.len()
            )));
        }
        for r in &input.refs {
            if r.chars().count() > BLACKBOARD_MAX_REF_CHARS {
                return Err(BlackboardError::TooLarge(format!(
                    "ref too long ({} chars), max {BLACKBOARD_MAX_REF_CHARS}",
                    r.chars().count()
                )));
            }
        }
        let _lock = self.lock()?;
        self.init_locked()?;
        let meta = self.read_meta()?;
        if branch != BLACKBOARD_MAIN_BRANCH && !meta.branches.contains_key(branch) {
            return Err(BlackboardError::BranchNotFound(branch.to_string()));
        }
        self.truncate_tail_if_corrupt(&self.log_for_branch(branch))?;
        let existing = self.branch_events(branch)?;
        let state = self.branch_state(branch)?;
        if !state.contains_key(&input.key) && state.len() >= BLACKBOARD_MAX_ENTRIES_PER_BRANCH {
            return Err(BlackboardError::LimitExceeded(format!(
                "branch '{branch}' already has {} entries (max {BLACKBOARD_MAX_ENTRIES_PER_BRANCH})",
                state.len()
            )));
        }
        let last_rev = existing.last().map(|e| e.rev).unwrap_or(0);
        let event = BlackboardEvent {
            rev: last_rev + 1,
            parent_rev: (last_rev > 0).then_some(last_rev),
            branch: branch.to_string(),
            author: author.to_string(),
            ts: chrono::Utc::now().to_rfc3339(),
            op: BlackboardOp::Set,
            key: input.key.clone(),
            kind: Some(input.kind.clone()),
            status: Some(input.status.clone()),
            body: Some(input.body.clone()),
            refs: input.refs.clone(),
            merge_base: None,
            merged_branch: None,
            conflicts: Vec::new(),
        };
        self.append_event(&self.log_for_branch(branch), &event)?;
        self.update_head(branch, event.rev)?;
        Ok(BlackboardEntry {
            key: event.key,
            kind: input.kind.clone(),
            status: input.status.clone(),
            body: input.body.clone(),
            refs: input.refs.clone(),
            author: event.author,
            ts: event.ts,
            rev: event.rev,
        })
    }

    pub fn delete_entry(
        &self,
        branch: &str,
        author: &str,
        key: &str,
    ) -> Result<(), BlackboardError> {
        validate_key(key)?;
        let _lock = self.lock()?;
        self.init_locked()?;
        let meta = self.read_meta()?;
        if branch != BLACKBOARD_MAIN_BRANCH && !meta.branches.contains_key(branch) {
            return Err(BlackboardError::BranchNotFound(branch.to_string()));
        }
        self.truncate_tail_if_corrupt(&self.log_for_branch(branch))?;
        let existing = self.branch_events(branch)?;
        let last_rev = existing.last().map(|e| e.rev).unwrap_or(0);
        let event = BlackboardEvent {
            rev: last_rev + 1,
            parent_rev: (last_rev > 0).then_some(last_rev),
            branch: branch.to_string(),
            author: author.to_string(),
            ts: chrono::Utc::now().to_rfc3339(),
            op: BlackboardOp::Delete,
            key: key.to_string(),
            kind: None,
            status: None,
            body: None,
            refs: Vec::new(),
            merge_base: None,
            merged_branch: None,
            conflicts: Vec::new(),
        };
        self.append_event(&self.log_for_branch(branch), &event)?;
        self.update_head(branch, event.rev)?;
        Ok(())
    }

    pub fn resolve_entry(
        &self,
        branch: &str,
        author: &str,
        key: &str,
    ) -> Result<(), BlackboardError> {
        validate_key(key)?;
        let _lock = self.lock()?;
        self.init_locked()?;
        let meta = self.read_meta()?;
        if branch != BLACKBOARD_MAIN_BRANCH && !meta.branches.contains_key(branch) {
            return Err(BlackboardError::BranchNotFound(branch.to_string()));
        }
        self.truncate_tail_if_corrupt(&self.log_for_branch(branch))?;
        let state = self.branch_state(branch)?;
        if !state.contains_key(key) {
            return Err(BlackboardError::NotFound(key.to_string()));
        }
        let existing = self.branch_events(branch)?;
        let last_rev = existing.last().map(|e| e.rev).unwrap_or(0);
        let event = BlackboardEvent {
            rev: last_rev + 1,
            parent_rev: (last_rev > 0).then_some(last_rev),
            branch: branch.to_string(),
            author: author.to_string(),
            ts: chrono::Utc::now().to_rfc3339(),
            op: BlackboardOp::Resolve,
            key: key.to_string(),
            kind: None,
            status: Some(BlackboardStatus::Resolved),
            body: None,
            refs: Vec::new(),
            merge_base: None,
            merged_branch: None,
            conflicts: Vec::new(),
        };
        self.append_event(&self.log_for_branch(branch), &event)?;
        self.update_head(branch, event.rev)?;
        Ok(())
    }

    fn log_for_branch(&self, branch: &str) -> PathBuf {
        if branch == BLACKBOARD_MAIN_BRANCH {
            self.main_log()
        } else {
            self.branch_log(branch)
        }
    }

    fn update_head(&self, branch: &str, head_rev: u64) -> Result<(), BlackboardError> {
        let mut meta = self.read_meta()?;
        let entry = meta
            .branches
            .entry(branch.to_string())
            .or_insert(BranchMeta {
                base_rev: 0,
                head_rev: 0,
                author: String::new(),
            });
        entry.head_rev = head_rev;
        self.write_meta(&meta)?;
        Ok(())
    }

    pub fn diff_branch(
        &self,
        branch: &str,
    ) -> Result<Vec<BlackboardDiffEntry>, BlackboardError> {
        if branch == BLACKBOARD_MAIN_BRANCH {
            return Err(BlackboardError::InvalidBranch(
                "diff requires a subagent branch".to_string(),
            ));
        }
        let meta = self.read_meta()?;
        let Some(bmeta) = meta.branches.get(branch) else {
            return Err(BlackboardError::BranchNotFound(branch.to_string()));
        };
        let main_events = self.main_events()?;
        let base = Self::main_state_at(&main_events, bmeta.base_rev);
        let theirs = self.branch_state(branch)?;
        Ok(diff_states(&base, &theirs))
    }

    pub fn merge_branch(
        &self,
        branch: &str,
        author: &str,
    ) -> Result<MergeOutcome, BlackboardError> {
        validate_branch(branch)?;
        if branch == BLACKBOARD_MAIN_BRANCH {
            return Err(BlackboardError::InvalidBranch(
                "cannot merge main into main".to_string(),
            ));
        }
        let _lock = self.lock()?;
        self.init_locked()?;
        let meta = self.read_meta()?;
        let Some(bmeta) = meta.branches.get(branch) else {
            return Err(BlackboardError::BranchNotFound(branch.to_string()));
        };
        self.truncate_tail_if_corrupt(&self.main_log())?;
        self.truncate_tail_if_corrupt(&self.branch_log(branch))?;
        let main_events = self.main_events()?;
        let base = Self::main_state_at(&main_events, bmeta.base_rev);
        let mine = Self::replay(&main_events);
        let theirs = self.branch_state(branch)?;
        let keys: BTreeSet<String> = base
            .keys()
            .chain(mine.keys())
            .chain(theirs.keys())
            .cloned()
            .collect();
        let mut merged_keys = Vec::new();
        let mut conflicts = Vec::new();
        let mut last_rev = main_events.last().map(|e| e.rev).unwrap_or(0);
        for key in keys {
            let b = base.get(&key);
            let m = mine.get(&key);
            let t = theirs.get(&key);
            let mine_changed = !entry_opt_eq(m, b);
            let theirs_changed = !entry_opt_eq(t, b);
            if !mine_changed && !theirs_changed {
                continue;
            }
            if mine_changed && theirs_changed {
                if entry_opt_same_content(m, t) {
                    continue;
                }
                conflicts.push(MergeConflict {
                    key: key.clone(),
                    base: b.cloned(),
                    mine: m.cloned(),
                    theirs: t.cloned(),
                });
                continue;
            }
            if !theirs_changed {
                // Only main changed — keep mine.
                continue;
            }
            // Only the branch changed — apply theirs to main.
            last_rev += 1;
            let (op, kind, status, body, refs) = match t {
                Some(entry) => (
                    BlackboardOp::Set,
                    Some(entry.kind.clone()),
                    Some(entry.status.clone()),
                    Some(entry.body.clone()),
                    entry.refs.clone(),
                ),
                None => (BlackboardOp::Delete, None, None, None, Vec::new()),
            };
            let event = BlackboardEvent {
                rev: last_rev,
                parent_rev: (last_rev > 1).then_some(last_rev - 1),
                branch: BLACKBOARD_MAIN_BRANCH.to_string(),
                author: format!("merge:{author}"),
                ts: chrono::Utc::now().to_rfc3339(),
                op,
                key: key.clone(),
                kind,
                status,
                body,
                refs,
                merge_base: Some(bmeta.base_rev),
                merged_branch: Some(branch.to_string()),
                conflicts: Vec::new(),
            };
            self.append_event(&self.main_log(), &event)?;
            merged_keys.push(key);
        }
        // Record a merge event for auditability (state-neutral).
        last_rev += 1;
        let conflict_keys: Vec<String> = conflicts.iter().map(|c| c.key.clone()).collect();
        let merge_event = BlackboardEvent {
            rev: last_rev,
            parent_rev: (last_rev > 1).then_some(last_rev - 1),
            branch: BLACKBOARD_MAIN_BRANCH.to_string(),
            author: author.to_string(),
            ts: chrono::Utc::now().to_rfc3339(),
            op: BlackboardOp::Merge,
            key: String::new(),
            kind: None,
            status: None,
            body: None,
            refs: Vec::new(),
            merge_base: Some(bmeta.base_rev),
            merged_branch: Some(branch.to_string()),
            conflicts: conflict_keys,
        };
        self.append_event(&self.main_log(), &merge_event)?;
        self.update_head(BLACKBOARD_MAIN_BRANCH, last_rev)?;
        Ok(MergeOutcome {
            branch: branch.to_string(),
            merged_keys,
            conflicts,
        })
    }

    pub fn rollback_main(
        &self,
        target_rev: u64,
        author: &str,
    ) -> Result<Vec<String>, BlackboardError> {
        let _lock = self.lock()?;
        self.init_locked()?;
        self.truncate_tail_if_corrupt(&self.main_log())?;
        let main_events = self.main_events()?;
        let head = main_events.last().map(|e| e.rev).unwrap_or(0);
        if target_rev > head {
            return Err(BlackboardError::NotFound(format!(
                "revision {target_rev} does not exist (head {head})"
            )));
        }
        let target = Self::main_state_at(&main_events, target_rev);
        let current = Self::replay(&main_events);
        let mut changed = Vec::new();
        let mut last_rev = head;
        let keys: BTreeSet<String> = target
            .keys()
            .chain(current.keys())
            .cloned()
            .collect();
        for key in keys {
            let cur = current.get(&key);
            let tgt = target.get(&key);
            if entry_opt_same_content(cur, tgt) {
                continue;
            }
            last_rev += 1;
            let (op, kind, status, body, refs) = match tgt {
                Some(entry) => (
                    BlackboardOp::Set,
                    Some(entry.kind.clone()),
                    Some(entry.status.clone()),
                    Some(entry.body.clone()),
                    entry.refs.clone(),
                ),
                None => (BlackboardOp::Delete, None, None, None, Vec::new()),
            };
            let event = BlackboardEvent {
                rev: last_rev,
                parent_rev: (last_rev > 1).then_some(last_rev - 1),
                branch: BLACKBOARD_MAIN_BRANCH.to_string(),
                author: format!("rollback:{author}"),
                ts: chrono::Utc::now().to_rfc3339(),
                op,
                key: key.clone(),
                kind,
                status,
                body,
                refs,
                merge_base: None,
                merged_branch: None,
                conflicts: Vec::new(),
            };
            self.append_event(&self.main_log(), &event)?;
            changed.push(key);
        }
        if last_rev != head {
            self.update_head(BLACKBOARD_MAIN_BRANCH, last_rev)?;
        }
        Ok(changed)
    }

    pub fn index_summary(
        &self,
        access: &BlackboardAccess,
        max_entries: usize,
    ) -> Result<String, BlackboardError> {
        let state = self.state_for(access)?;
        let mut out = String::new();
        out.push_str(&format!(
            "Goal blackboard ({}, branch: {})\n",
            access.goal_id(),
            access.branch_id()
        ));
        if state.is_empty() {
            out.push_str("(empty)\n");
            return Ok(out);
        }
        for (i, entry) in state.values().enumerate() {
            if i >= max_entries {
                out.push_str(&format!("... ({} more entries)\n", state.len() - max_entries));
                break;
            }
            let body: String = entry.body.chars().take(120).collect();
            let body = body.replace('\n', " ");
            out.push_str(&format!(
                "- {} [{:?}/{:?}] by {}: {}\n",
                entry.key, entry.kind, entry.status, entry.author, body
            ));
        }
        Ok(out)
    }
}

fn entry_opt_eq(a: Option<&BlackboardEntry>, b: Option<&BlackboardEntry>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.same_content(y),
        _ => false,
    }
}

fn entry_opt_same_content(a: Option<&BlackboardEntry>, b: Option<&BlackboardEntry>) -> bool {
    entry_opt_eq(a, b)
}

fn diff_states(
    base: &BTreeMap<String, BlackboardEntry>,
    other: &BTreeMap<String, BlackboardEntry>,
) -> Vec<BlackboardDiffEntry> {
    let keys: BTreeSet<String> = base.keys().chain(other.keys()).cloned().collect();
    let mut out = Vec::new();
    for key in keys {
        let b = base.get(&key);
        let o = other.get(&key);
        if entry_opt_eq(b, o) {
            continue;
        }
        let change = match (b, o) {
            (None, Some(_)) => "added",
            (Some(_), None) => "deleted",
            (Some(x), Some(y)) if x.status != y.status && x.same_content(y) => "status_changed",
            (Some(_), Some(_)) => "modified",
            (None, None) => continue,
        };
        out.push(BlackboardDiffEntry {
            key,
            change: change.to_string(),
            before: b.cloned(),
            after: o.cloned(),
        });
    }
    out
}

fn validate_branch(branch: &str) -> Result<(), BlackboardError> {
    if branch.is_empty()
        || branch.len() > 128
        || branch == "."
        || branch == ".."
        || !branch
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(BlackboardError::InvalidBranch(branch.to_string()));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), BlackboardError> {
    if key.trim().is_empty() || key.chars().count() > BLACKBOARD_MAX_KEY_CHARS {
        return Err(BlackboardError::InvalidKey(key.to_string()));
    }
    if key.chars().any(|c| c.is_control()) {
        return Err(BlackboardError::InvalidKey(key.to_string()));
    }
    Ok(())
}

fn validate_root(root: &Path) -> Result<(), BlackboardError> {
    if root.as_os_str().is_empty() {
        return Err(BlackboardError::InvalidKey("empty blackboard root".to_string()));
    }
    if let Ok(meta) = fs::symlink_metadata(root)
        && meta.file_type().is_symlink()
    {
        return Err(BlackboardError::PermissionDenied(format!(
            "blackboard root must not be a symlink: {}",
            root.display()
        )));
    }
    Ok(())
}

/// Build the access for a main session's active goal.
pub fn main_access(root: impl Into<PathBuf>, goal_id: impl Into<String>) -> BlackboardAccess {
    BlackboardAccess {
        root: root.into(),
        role: BlackboardRole::Main {
            goal_id: goal_id.into(),
        },
        read_only: false,
    }
}

/// Build the access for a subagent branch.
pub fn subagent_access(
    root: impl Into<PathBuf>,
    goal_id: impl Into<String>,
    branch_id: impl Into<String>,
) -> BlackboardAccess {
    BlackboardAccess {
        root: root.into(),
        role: BlackboardRole::Subagent {
            goal_id: goal_id.into(),
            branch_id: branch_id.into(),
        },
        read_only: false,
    }
}

pub fn is_blackboard_tool_name(name: &str) -> bool {
    BLACKBOARD_TOOL_NAMES.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, BlackboardStore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = BlackboardStore::new(dir.path().join(BLACKBOARD_DIR_NAME));
        store.init().expect("init");
        (dir, store)
    }

    fn input(key: &str, body: &str) -> BlackboardWriteInput {
        BlackboardWriteInput {
            key: key.to_string(),
            kind: BlackboardKind::Finding,
            status: BlackboardStatus::Open,
            body: body.to_string(),
            refs: Vec::new(),
        }
    }

    #[test]
    fn main_write_read_and_replay_preserves_history() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("a", "first"))
            .expect("write");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("a", "second"))
            .expect("update");
        let state = store.main_state().expect("state");
        assert_eq!(state["a"].body, "second", "latest body wins");
        assert_eq!(state["a"].rev, 2, "update bumps rev");
        let events = store.main_events().expect("events");
        assert_eq!(events.len(), 2, "history kept append-only");
        assert_eq!(events[0].body.as_deref(), Some("first"), "old value retained");
    }

    #[test]
    fn branch_reads_base_snapshot_and_own_writes() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("base", "v1"))
            .expect("base");
        store.create_branch("sub-a", "sub-a").expect("branch");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("later", "after-branch"))
            .expect("later");
        store
            .write_entry("sub-a", "sub-a", &input("mine", "from-branch"))
            .expect("branch write");
        let state = store.branch_state("sub-a").expect("branch state");
        assert!(state.contains_key("base"), "branch sees base snapshot");
        assert!(state.contains_key("mine"), "branch sees own write");
        assert!(
            !state.contains_key("later"),
            "branch does not see main writes after base"
        );
    }

    #[test]
    fn merge_different_keys_auto_merges() {
        let (_d, store) = store();
        store.create_branch("sub-a", "sub-a").expect("branch");
        store
            .write_entry("sub-a", "sub-a", &input("a", "branch"))
            .expect("branch write");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("b", "main"))
            .expect("main write");
        let outcome = store.merge_branch("sub-a", "main").expect("merge");
        assert!(outcome.conflicts.is_empty(), "no conflicts: {:?}", outcome.conflicts);
        assert_eq!(outcome.merged_keys, vec!["a".to_string()], "merged a");
        let state = store.main_state().expect("state");
        assert_eq!(state["a"].body, "branch", "branch key merged");
        assert_eq!(state["b"].body, "main", "main key kept");
    }

    #[test]
    fn merge_same_key_different_values_reports_conflict_and_keeps_both() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("k", "base"))
            .expect("base");
        store.create_branch("sub-a", "sub-a").expect("branch");
        store
            .write_entry("sub-a", "sub-a", &input("k", "theirs"))
            .expect("branch write");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("k", "mine"))
            .expect("main write");
        let outcome = store.merge_branch("sub-a", "main").expect("merge");
        assert_eq!(outcome.conflicts.len(), 1, "one conflict");
        let c = &outcome.conflicts[0];
        assert_eq!(c.key, "k", "conflict key");
        assert_eq!(c.mine.as_ref().map(|e| e.body.as_str()), Some("mine"), "mine kept");
        assert_eq!(c.theirs.as_ref().map(|e| e.body.as_str()), Some("theirs"), "theirs kept");
        let state = store.main_state().expect("state");
        assert_eq!(state["k"].body, "mine", "conflict does not overwrite main");
    }

    #[test]
    fn merge_same_value_is_not_a_conflict() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("k", "base"))
            .expect("base");
        store.create_branch("sub-a", "sub-a").expect("branch");
        store
            .write_entry("sub-a", "sub-a", &input("k", "same"))
            .expect("branch write");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("k", "same"))
            .expect("main write");
        let outcome = store.merge_branch("sub-a", "main").expect("merge");
        assert!(outcome.conflicts.is_empty(), "identical change is no conflict");
        assert!(outcome.merged_keys.is_empty(), "no key needs applying");
    }

    #[test]
    fn merge_modify_vs_delete_conflicts() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("k", "base"))
            .expect("base");
        store.create_branch("sub-a", "sub-a").expect("branch");
        store
            .delete_entry("sub-a", "sub-a", "k")
            .expect("branch delete");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("k", "changed"))
            .expect("main write");
        let outcome = store.merge_branch("sub-a", "main").expect("merge");
        assert_eq!(outcome.conflicts.len(), 1, "modify/delete is a conflict");
        assert!(outcome.conflicts[0].theirs.is_none(), "delete intent preserved");
        assert_eq!(
            outcome.conflicts[0].mine.as_ref().map(|e| e.body.as_str()),
            Some("changed"),
            "modify value preserved"
        );
    }

    #[test]
    fn diff_lists_branch_changes() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("a", "base"))
            .expect("base");
        store.create_branch("sub-a", "sub-a").expect("branch");
        store
            .write_entry("sub-a", "sub-a", &input("a", "changed"))
            .expect("mod");
        store
            .write_entry("sub-a", "sub-a", &input("b", "new"))
            .expect("add");
        let diff = store.diff_branch("sub-a").expect("diff");
        assert_eq!(diff.len(), 2, "two changed keys: {diff:?}");
        let a = diff.iter().find(|d| d.key == "a").expect("a diff");
        assert_eq!(a.change, "modified", "a modified");
        let b = diff.iter().find(|d| d.key == "b").expect("b diff");
        assert_eq!(b.change, "added", "b added");
    }

    #[test]
    fn rollback_restores_target_state_without_deleting_history() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("a", "v1"))
            .expect("v1");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("a", "v2"))
            .expect("v2");
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("b", "added"))
            .expect("b");
        store.rollback_main(1, "main").expect("rollback");
        let state = store.main_state().expect("state");
        assert_eq!(state["a"].body, "v1", "a restored to v1");
        assert!(!state.contains_key("b"), "b removed by rollback");
        let events = store.main_events().expect("events");
        assert!(events.len() >= 4, "history preserved append-only");
    }

    #[test]
    fn truncated_last_line_is_ignored_on_replay() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("a", "v1"))
            .expect("write");
        let log = store.main_log();
        let mut content = fs::read_to_string(&log).expect("read log");
        content.push_str("{\"rev\":2,\"op\":\"set\",\"truncated");
        fs::write(&log, content).expect("append corrupt tail");
        let state = store.main_state().expect("replay tolerates truncated tail");
        assert_eq!(state["a"].body, "v1", "valid prefix survives");
    }

    #[test]
    fn oversized_body_and_entry_limits_are_rejected() {
        let (_d, store) = store();
        let big = "x".repeat(BLACKBOARD_MAX_BODY_BYTES + 1);
        let err = store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("big", &big))
            .expect_err("oversized body rejected");
        assert!(
            matches!(err, BlackboardError::TooLarge(_)),
            "expected TooLarge, got {err:?}"
        );
        for i in 0..BLACKBOARD_MAX_ENTRIES_PER_BRANCH {
            store
                .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input(&format!("k{i}"), "v"))
                .expect("within limit");
        }
        let err = store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("overflow", "v"))
            .expect_err("entry limit enforced");
        assert!(
            matches!(err, BlackboardError::LimitExceeded(_)),
            "expected LimitExceeded, got {err:?}"
        );
    }

    #[test]
    fn branch_id_validation_rejects_traversal() {
        let (_d, store) = store();
        for bad in ["../evil", "a/b", "", "main", "x y"] {
            assert!(
                store.create_branch(bad, "t").is_err(),
                "bad branch id should be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn init_preserves_existing_blackboard_on_resume() {
        let (_d, store) = store();
        store
            .write_entry(BLACKBOARD_MAIN_BRANCH, "main", &input("a", "keep"))
            .expect("write");
        store.init().expect("re-init");
        let state = store.main_state().expect("state");
        assert_eq!(state["a"].body, "keep", "resume must not wipe blackboard");
    }
}
