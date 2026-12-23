#![cfg_attr(rustfmt, rustfmt::skip)]
#![allow(unused_imports)]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use agent_client_protocol as acp;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use crate::extensions::notification::{SessionNotification, SessionUpdate};
use crate::session::{
    self, SessionCommand, SessionHandle, SessionThread,
    commands::{PromptCompletionKind, PromptTurnResult as SubagentPromptTurnResult},
    fs_watch::FsWatchCapabilities, info::Info as SessionInfo,
};
use crate::terminal::AsyncTerminalRunner;
use crate::tools::ToolContext;
use crate::upload::trace::{
    GCS_SCHEMA_VERSION, PromptMetadata, SubagentSpawnedRef, TurnResultMetadata,
    local_sandbox_telemetry, upload_config, upload_metadata, upload_session_state,
    upload_subagent_metadata, upload_turn_result,
};
use crate::upload::turn::{PromptTraceContext, complete_prompt_trace};
use cf_acp_lib::AcpAgentGatewaySender as GatewaySender;
use cf_tools::implementations::qidi_build::task::types::*;
use cf_workspace::file_system::AsyncFileSystem;
use cf_hunk_tracker::HunkTrackerHandle;
use super::*;

/// Stage 2: how long an interrupted (idle-resident) subagent may wait for a
/// wake message before its parked handler cancels and finishes it.
pub(super) const IDLE_RESIDENT_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);

impl SubagentCoordinator {
    /// Synchronous lookup of a subagent by ID.
    ///
    /// Returns a three-way result so the caller can drop the `RefCell` borrow
    /// before awaiting the signals handle for running subagents.
    ///
    /// - `Ready` — completed/failed/cancelled snapshot, no async work needed.
    /// - `NeedsSignals` — subagent is running; caller must await
    ///   `resolve_snapshot()` after dropping the coordinator borrow.
    /// - `None` — ID not found in active, completed, or pending maps.
    pub(crate) fn lookup(&self, id: &str) -> Option<SnapshotLookup> {
        if let Some(tracker) = self.active.get(id) {
            return Some(
                SnapshotLookup::NeedsSignals(RunningSnapshotSeed {
                    subagent_id: tracker.subagent_id.clone(),
                    description: tracker.description.clone(),
                    subagent_type: tracker.subagent_type.clone(),
                    started_at_epoch_ms: instant_to_epoch_ms(tracker.started_at),
                    duration_ms: tracker.started_at.elapsed().as_millis() as u64,
                    persona: tracker.persona.clone(),
                    signals_handle: tracker.child_handle.signals_handle.clone(),
                }),
            );
        }
        if let Some(completed) = self.completed.get(id) {
            let status = if completed.result.cancelled {
                SubagentSnapshotStatus::Cancelled {
                    reason: completed.result.error.clone(),
                }
            } else if completed.result.success {
                SubagentSnapshotStatus::Completed {
                    output: completed.result.output.to_string(),
                    tool_calls: completed.result.tool_calls,
                    turns: completed.result.turns,
                    worktree_path: completed.result.worktree_path.clone(),
                }
            } else {
                SubagentSnapshotStatus::Failed {
                        error: completed
                            .result
                            .error
                            .clone()
                            .unwrap_or_else(|| "Unknown error".to_string()),
                    }
            };
            return Some(
                SnapshotLookup::Ready(SubagentSnapshot {
                    subagent_id: completed.subagent_id.clone(),
                    description: completed.description.clone(),
                    subagent_type: completed.subagent_type.clone(),
                    status,
                    started_at_epoch_ms: instant_to_epoch_ms(completed.started_at),
                    duration_ms: completed.result.duration_ms,
                    persona: completed.persona.clone(),
                }),
            );
        }
        if let Some(pending) = self.pending.get(id) {
            return Some(
                SnapshotLookup::Ready(SubagentSnapshot {
                    subagent_id: pending.subagent_id.clone(),
                    description: pending.description.clone(),
                    subagent_type: pending.subagent_type.clone(),
                    status: SubagentSnapshotStatus::Initializing,
                    started_at_epoch_ms: instant_to_epoch_ms(pending.started_at),
                    duration_ms: pending.started_at.elapsed().as_millis() as u64,
                    persona: pending.persona.clone(),
                }),
            );
        }
        None
    }
    /// Return `(parent_session_id, child_session_id)` for a given subagent.
    ///
    /// Checks active first, then completed. Returns `None` if not found.
    pub(crate) fn session_ids_for(&self, id: &str) -> Option<(String, String)> {
        if let Some(t) = self.active.get(id) {
            return Some((t.parent_session_id.clone(), t.child_session_id.0.to_string()));
        }
        if let Some(c) = self.completed.get(id) {
            return Some((c.parent_session_id.clone(), c.child_session_id.clone()));
        }
        None
    }
    /// Mark a subagent as block-waited so auto-wake is suppressed on completion.
    pub(crate) fn mark_block_waited(&mut self, id: &str) {
        if let Some(t) = self.active.get_mut(id) {
            t.block_waited = true;
        } else if let Some(c) = self.completed.get_mut(id) {
            c.block_waited = true;
        }
    }
    /// Clear the block-waited flag after a block timed out without receiving
    /// the completion, so auto-wake can still fire when the subagent finishes.
    pub(crate) fn clear_block_waited(&mut self, id: &str) {
        if let Some(t) = self.active.get_mut(id) {
            t.block_waited = false;
        } else if let Some(c) = self.completed.get_mut(id) {
            c.block_waited = false;
        }
    }
    /// Whether a block-waiter already consumed this subagent's result.
    pub(crate) fn is_block_waited(&self, id: &str) -> bool {
        self.active.get(id).is_some_and(|t| t.block_waited)
            || self.completed.get(id).is_some_and(|c| c.block_waited)
    }
    /// Register a live blocking-query reply slot and mark `block_waited`.
    ///
    /// The slot lets `block_wait_delivered_or_live` verify at completion
    /// time that the waiter can still receive the result — the flag alone
    /// can be stale when the waiting turn was cancelled moments before the
    /// subagent finished.
    pub(crate) fn register_block_wait(&mut self, id: &str, slot: BlockWaitSlot) {
        self.mark_block_waited(id);
        self.block_wait_slots.entry(id.to_string()).or_default().push(slot);
    }
    /// Drop a previously registered reply slot (query poll loop exited).
    pub(crate) fn unregister_block_wait(&mut self, id: &str, slot: &BlockWaitSlot) {
        if let Some(slots) = self.block_wait_slots.get_mut(id) {
            slots.retain(|s| !std::rc::Rc::ptr_eq(s, slot));
            if slots.is_empty() {
                self.block_wait_slots.remove(id);
            }
        }
    }
    /// Decision-time gate for the completion auto-wake: returns true when
    /// the result was already delivered to a blocking waiter, or a live
    /// waiter is still parked and will receive it. When every registered
    /// waiter is gone (receivers dropped by a cancelled turn), clears
    /// `block_waited` and returns false so the auto-wake fires.
    ///
    /// This closes the race where the query poll loop clears the flag up to
    /// one poll interval *after* the caller cancelled — the completion
    /// handler could read the stale flag in that window and skip the wake.
    /// Consumes the id's slot registrations (completion is terminal).
    pub(crate) fn block_wait_delivered_or_live(&mut self, id: &str) -> bool {
        let slots = self.block_wait_slots.remove(id).unwrap_or_default();
        if !self.is_block_waited(id) {
            return false;
        }
        let delivered_or_live = slots.is_empty()
            || slots
                .iter()
                .any(|s| s.borrow().as_ref().is_none_or(|tx| !tx.is_closed()));
        if !delivered_or_live {
            self.clear_block_waited(id);
        }
        delivered_or_live
    }
    /// Mark a subagent as explicitly killed so auto-wake is suppressed on completion.
    pub(crate) fn mark_explicitly_killed(&mut self, id: &str) {
        if let Some(t) = self.active.get_mut(id) {
            t.explicitly_killed = true;
        } else if let Some(c) = self.completed.get_mut(id) {
            c.explicitly_killed = true;
        }
    }
    /// Whether the model explicitly killed this subagent via the kill tool.
    pub(crate) fn is_explicitly_killed(&self, id: &str) -> bool {
        self.active.get(id).is_some_and(|t| t.explicitly_killed)
            || self.completed.get(id).is_some_and(|c| c.explicitly_killed)
    }
    /// Return fork provenance for a given subagent.
    pub(crate) fn provenance_for(&self, id: &str) -> SubagentProvenance {
        if let Some(t) = self.active.get(id) {
            return SubagentProvenance {
                fork_parent_prompt_id: t.parent_prompt_id.clone(),
                resumed_from: t.resumed_from.clone(),
            };
        }
        if let Some(c) = self.completed.get(id) {
            return SubagentProvenance {
                fork_parent_prompt_id: c.parent_prompt_id.clone(),
                resumed_from: c.resumed_from.clone(),
            };
        }
        SubagentProvenance::default()
    }
    /// Resolve a completed subagent scoped to the requesting parent session.
    ///
    /// Returns `None` if the subagent is not found, still active, or belongs
    /// to a different parent session (prevents cross-session context bleed).
    ///
    /// Fast path: checks the in-memory `completed` map first. When that
    /// misses (e.g. after TTL eviction), falls back to on-disk metadata
    /// in `{parent_session_dir}/subagents/{id}/meta.json`.
    pub(crate) fn resumable_source_for(
        &self,
        id: &str,
        parent_session_id: &str,
        parent_cwd: &Path,
    ) -> Option<ResumeSourceData> {
        if let Some(completed) = self.completed.get(id) {
            if completed.parent_session_id != parent_session_id {
                return None;
            }
            return Some(ResumeSourceData {
                subagent_id: completed.subagent_id.clone(),
                child_session_id: completed.child_session_id.clone(),
                child_cwd: completed.child_cwd.clone(),
                worktree_path: completed.worktree_path.clone(),
                snapshot_ref: completed.snapshot_ref.clone(),
                subagent_type: completed.subagent_type.clone(),
                persona: completed.persona.clone(),
                model_id: Some(completed.effective_model_id.clone()),
            });
        }
        let parent_info = SessionInfo {
            id: acp::SessionId::new(parent_session_id),
            cwd: parent_cwd.to_string_lossy().to_string(),
        };
        let meta_path = session::persistence::session_dir(&parent_info)
            .join("subagents")
            .join(id)
            .join("meta.json");
        let data = std::fs::read_to_string(&meta_path).ok()?;
        let meta: SubagentMeta = serde_json::from_str(&data).ok()?;
        if meta.parent_session_id != parent_session_id {
            return None;
        }
        match meta.status.as_str() {
            "completed" | "failed" | "cancelled" => {}
            _ => return None,
        }
        Some(ResumeSourceData {
            subagent_id: meta.subagent_id,
            child_session_id: meta.child_session_id,
            child_cwd: meta.child_cwd.unwrap_or_default(),
            worktree_path: meta.worktree_path.map(PathBuf::from),
            snapshot_ref: meta.snapshot_ref,
            subagent_type: meta.subagent_type,
            persona: meta.persona,
            model_id: meta.effective_model_id,
        })
    }
    /// Check whether an ID refers to a currently-active (running) subagent.
    pub(crate) fn is_active(&self, id: &str) -> bool {
        self.active.contains_key(id)
    }
    /// Whether the coordinator still has this id in flight (spawning or running).
    /// Orphan reconcile skips these — there is nothing stuck to heal.
    pub(crate) fn is_active_or_pending(&self, id: &str) -> bool {
        self.active.contains_key(id) || self.pending.contains_key(id)
    }
    /// The terminal `SubagentFinished` for an id the coordinator already holds in
    /// `completed`, else `None`. Lets orphan reconcile re-emit a subagent's real
    /// outcome when only its terminal meta write was lost (reconnect race: entry
    /// in `completed` but the on-disk meta is still `running`) instead of
    /// force-cancelling it and discarding the result.
    pub(crate) fn completed_finish(&self, id: &str) -> Option<SessionUpdate> {
        let c = self.completed.get(id)?;
        let duration_ms = c
            .completed_at
            .saturating_duration_since(c.started_at)
            .as_millis() as u64;
        Some(SessionUpdate::SubagentFinished {
            subagent_id: c.subagent_id.clone(),
            child_session_id: c.child_session_id.clone(),
            status: c.result.status().to_string(),
            error: c.result.error.clone(),
            tool_calls: c.result.tool_calls,
            turns: c.result.turns,
            duration_ms,
            tokens_used: 0,
            output: None,
            will_wake: false,
        })
    }
    /// TTL cleanup: remove completed entries older than 30 minutes.
    pub fn evict_stale_completed(&mut self) {
        let cutoff = std::time::Duration::from_secs(30 * 60);
        let before: Vec<String> = self.completed.keys().cloned().collect();
        self.completed.retain(|_, entry| entry.completed_at.elapsed() < cutoff);
        for id in before {
            if !self.completed.contains_key(&id) {
                // Evicted completed targets can no longer be restored by
                // name; release their reservations so the name is reusable.
                self.release_name(&id);
            }
        }
    }
    /// Snapshot all currently-running subagents for compaction state context.
    ///
    /// Returns one `ActiveSubagentSummary` per entry in the `active` map.
    /// Completed/failed/cancelled subagents are NOT included — they live in
    /// the `completed` map and are irrelevant for post-compaction reminders
    /// (the model already saw their tool results before compaction).
    ///
    /// The `elapsed_ms` field is computed from `started_at.elapsed()` at call
    /// time, so the values are a snapshot of "right now" — appropriate for
    /// compaction since it happens once and the reminder is static.
    #[cfg(test)]
    pub fn active_summaries(&self) -> Vec<ActiveSubagentSummary> {
        self.active.values().map(tracker_to_summary).collect()
    }
    pub fn active_summaries_for(
        &self,
        parent_session_id: &str,
    ) -> Vec<ActiveSubagentSummary> {
        self.active
            .values()
            .filter(|t| t.parent_session_id == parent_session_id)
            .map(tracker_to_summary)
            .collect()
    }
    /// Return seeds for all running subagents belonging to `parent_session_id`.
    ///
    /// Each seed carries copied identity metadata plus a cloned
    /// `SessionSignalsHandle` so the caller can resolve live progress
    /// asynchronously after dropping the coordinator borrow.
    ///
    /// Returns an empty `Vec` if no active subagents match the given
    /// parent session ID. Callers (e.g. the `x.ai/subagent/list_running`
    /// ACP handler) should treat an empty result as a normal "no running
    /// subagents" response, not an error.
    pub(crate) fn list_running_for_parent(
        &self,
        parent_session_id: &str,
    ) -> Vec<RunningSubagentListSeed> {
        self.active
            .values()
            .filter(|t| t.parent_session_id == parent_session_id)
            .map(|t| RunningSubagentListSeed {
                subagent_id: t.subagent_id.clone(),
                parent_session_id: t.parent_session_id.clone(),
                child_session_id: t.child_session_id.0.to_string(),
                subagent_type: t.subagent_type.clone(),
                description: t.description.clone(),
                started_at_epoch_ms: instant_to_epoch_ms(t.started_at),
                duration_ms: t.started_at.elapsed().as_millis() as u64,
                signals_handle: t.child_handle.signals_handle.clone(),
            })
            .collect()
    }
    /// Validate a subagent name: lowercase a-z0-9, leading a-z, 1..=32
    /// chars, hyphens allowed; `main`/`lead` are reserved root names.
    pub(crate) fn validate_subagent_name(name: &str) -> Result<(), &'static str> {
        if name.is_empty() || name.len() > 32 {
            return Err("subagent_name_invalid");
        }
        if matches!(name, "main" | "lead") {
            return Err("subagent_name_invalid");
        }
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return Err("subagent_name_invalid");
        };
        if !first.is_ascii_lowercase() {
            return Err("subagent_name_invalid");
        }
        if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err("subagent_name_invalid");
        }
        Ok(())
    }
    /// Reserve a unique name for `subagent_id` under `parent_session_id`
    /// (synchronous check-and-record; auto `agent-N` when omitted).
    pub(crate) fn reserve_name(
        &mut self,
        parent_session_id: &str,
        requested: Option<&str>,
        subagent_id: &str,
    ) -> Result<String, &'static str> {
        let name = match requested {
            Some(raw) => {
                let trimmed = raw.trim();
                Self::validate_subagent_name(trimmed)?;
                let key = (parent_session_id.to_string(), trimmed.to_string());
                if let Some(owner) = self.name_owners.get(&key) {
                    if owner == subagent_id {
                        // Idempotent re-reserve: `begin_restore` rebinds the
                        // name to the restored (new) id before the restored
                        // subagent is admitted through `reserve_name`.
                        self.name_by_id
                            .insert(subagent_id.to_string(), trimmed.to_string());
                        return Ok(trimmed.to_string());
                    }
                    return Err("subagent_name_duplicate");
                }
                trimmed.to_string()
            }
            None => {
                let mut n = 1usize;
                loop {
                    let cand = format!("agent-{n}");
                    if !self
                        .name_owners
                        .contains_key(&(parent_session_id.to_string(), cand.clone()))
                    {
                        break cand;
                    }
                    n += 1;
                    if n > 10_000 {
                        return Err("subagent_name_invalid");
                    }
                }
            }
        };
        self.name_owners
            .insert((parent_session_id.to_string(), name.clone()), subagent_id.to_string());
        self.name_by_id.insert(subagent_id.to_string(), name.clone());
        Ok(name)
    }
    /// Release a reserved name (pre-spawn failure / cleanup).
    pub(crate) fn release_name(&mut self, subagent_id: &str) {
        if let Some(name) = self.name_by_id.remove(subagent_id) {
            self.name_owners
                .retain(|(_, n), id| !(n == &name && id == subagent_id));
        }
    }
    /// Name registered for a subagent id, if any.
    pub(crate) fn name_of(&self, subagent_id: &str) -> Option<String> {
        self.name_by_id.get(subagent_id).cloned()
    }
    /// Resolve a target input (id or name) within `parent_session_id`'s scope.
    pub(crate) fn resolve_target(&self, parent_session_id: &str, input: &str) -> Option<String> {
        let belongs = |id: &str| -> bool {
            self.active
                .get(id)
                .is_some_and(|t| t.parent_session_id == parent_session_id)
                || self
                    .pending
                    .get(id)
                    .is_some_and(|p| p.parent_session_id == parent_session_id)
                || self
                    .completed
                    .get(id)
                    .is_some_and(|c| c.parent_session_id == parent_session_id)
        };
        if belongs(input) {
            return Some(input.to_string());
        }
        if let Some(id) = self
            .name_owners
            .get(&(parent_session_id.to_string(), input.to_string()))
        {
            if belongs(id) {
                return Some(id.clone());
            }
        }
        // Also accept an exact id match when the id is only in name_by_id
        // (e.g. tester-inserted registries) but belongs to no other parent.
        if self.name_by_id.contains_key(input)
            && !self
                .pending
                .get(input)
                .is_some_and(|p| p.parent_session_id != parent_session_id)
            && !self
                .active
                .get(input)
                .is_some_and(|t| t.parent_session_id != parent_session_id)
            && !self
                .completed
                .get(input)
                .is_some_and(|c| c.parent_session_id != parent_session_id)
        {
            return Some(input.to_string());
        }
        None
    }
    /// Find the parent session of a child session/subagent id.
    fn child_parent_session(&self, session_id: &str) -> Option<String> {
        if let Some(t) = self
            .active
            .values()
            .find(|t| t.child_session_id.0.as_ref() == session_id || t.subagent_id == session_id)
        {
            return Some(t.parent_session_id.clone());
        }
        if let Some(p) = self.pending.values().find(|p| p.subagent_id == session_id) {
            return Some(p.parent_session_id.clone());
        }
        if let Some(c) = self.completed.values().find(|c| {
            c.child_session_id == session_id || c.subagent_id == session_id
        }) {
            return Some(c.parent_session_id.clone());
        }
        None
    }
    /// Climb parent_session_id links to the top-level root session id.
    pub(crate) fn root_scope_of(&self, session_id: &str) -> String {
        let mut cur = session_id.to_string();
        for _ in 0..8 {
            match self.child_parent_session(&cur) {
                Some(parent) if parent != cur => cur = parent,
                _ => break,
            }
        }
        cur
    }
    fn own_subagent_id(&self, session_id: &str) -> Option<String> {
        if let Some(t) = self
            .active
            .values()
            .find(|t| t.child_session_id.0.as_ref() == session_id || t.subagent_id == session_id)
        {
            return Some(t.subagent_id.clone());
        }
        if let Some(p) = self.pending.values().find(|p| p.subagent_id == session_id) {
            return Some(p.subagent_id.clone());
        }
        self.completed
            .values()
            .find(|c| c.child_session_id == session_id || c.subagent_id == session_id)
            .map(|c| c.subagent_id.clone())
    }
    /// Deliver a steer message to a subagent (Stage 3 authorization: same root
    /// tree only; self-send rejected; child -> root routed via RouteToRoot).
    pub(crate) fn send_message_to(
        &mut self,
        sender_session_id: &str,
        target: &str,
        message: &str,
    ) -> SubagentMessageOutcome {
        let scope = self.root_scope_of(sender_session_id);
        let sender_child = self.own_subagent_id(sender_session_id);
        let trimmed = target.trim();
        if trimmed == "main" || trimmed == scope {
            let Some(sender_id) = sender_child else {
                return SubagentMessageOutcome::SelfSendForbidden {
                    subagent_id: sender_session_id.to_string(),
                };
            };
            let sender_name = self
                .name_of(&sender_id)
                .unwrap_or_else(|| sender_id.clone());
            let message_id = uuid::Uuid::now_v7().to_string();
            return SubagentMessageOutcome::RouteToRoot {
                root_session_id: scope,
                sender_name,
                text: message.to_string(),
                message_id,
            };
        }
        let Some(subagent_id) = self.resolve_target(&scope, trimmed) else {
            return SubagentMessageOutcome::NotFound;
        };
        if sender_child.as_deref() == Some(subagent_id.as_str()) {
            return SubagentMessageOutcome::SelfSendForbidden { subagent_id };
        }
        if let Some(tracker) = self.active.get(&subagent_id) {
            let message_id = uuid::Uuid::now_v7().to_string();
            if let Some(wake_tx) = self.idle_wake.remove(&subagent_id) {
                self.idle_since.remove(&subagent_id);
                let sent = wake_tx.send(message.to_string()).is_ok();
                self.sync_running_gauge();
                return if sent {
                    SubagentMessageOutcome::Delivered {
                        subagent_id,
                        status: "idle".to_string(),
                        message_id,
                    }
                } else {
                    SubagentMessageOutcome::NotRunning {
                        subagent_id,
                        status: "closed".to_string(),
                    }
                };
            }
            let sender_name = match &sender_child {
                Some(child_id) => self
                    .name_of(child_id)
                    .unwrap_or_else(|| child_id.clone()),
                None => SUBAGENT_PARENT_SENDER_NAME.to_string(),
            };
            let sent = tracker
                .child_handle
                .cmd_tx
                .send(SessionCommand::AgentMessage {
                    sender_name,
                    text: message.to_string(),
                    message_id: message_id.clone(),
                })
                .is_ok();
            return if sent {
                SubagentMessageOutcome::Delivered {
                    subagent_id,
                    status: "running".to_string(),
                    message_id,
                }
            } else {
                SubagentMessageOutcome::NotRunning {
                    subagent_id,
                    status: "closed".to_string(),
                }
            };
        }
        if let Some(completed) = self.completed.get(&subagent_id) {
            return SubagentMessageOutcome::NotRunning {
                subagent_id,
                status: completed.result.status().to_string(),
            };
        }
        if self.pending.contains_key(&subagent_id) {
            return SubagentMessageOutcome::NotRunning {
                subagent_id,
                status: "initializing".to_string(),
            };
        }
        SubagentMessageOutcome::NotFound
    }
    /// List subagents for `parent_session_id` (Stage 1: capacity + root +
    /// on-disk meta fallback when `parent_session_dir` is provided).
    pub(crate) fn list_for_parent_in_dir(
        &self,
        parent_session_id: &str,
        parent_session_dir: Option<&std::path::Path>,
    ) -> SubagentListOutcome {
        let scope = self.root_scope_of(parent_session_id);
        let parent_session_id = scope.as_str();
        let mut out = Vec::new();
        let mut memory_ids = std::collections::HashSet::new();
        let mut running = 0usize;
        for p in self.pending.values() {
            if p.parent_session_id == parent_session_id {
                running += 1;
                memory_ids.insert(p.subagent_id.clone());
                out.push(SubagentSummary {
                    subagent_id: p.subagent_id.clone(),
                    name: self.name_of(&p.subagent_id),
                    status: "initializing".to_string(),
                    description: p.description.clone(),
                    subagent_type: p.subagent_type.clone(),
                });
            }
        }
        for t in self.active.values() {
            if t.parent_session_id == parent_session_id {
                running += 1;
                memory_ids.insert(t.subagent_id.clone());
                out.push(SubagentSummary {
                    subagent_id: t.subagent_id.clone(),
                    name: self.name_of(&t.subagent_id),
                    status: "running".to_string(),
                    description: t.description.clone(),
                    subagent_type: t.subagent_type.clone(),
                });
            }
        }
        for c in self.completed.values() {
            if c.parent_session_id == parent_session_id {
                memory_ids.insert(c.subagent_id.clone());
                out.push(SubagentSummary {
                    subagent_id: c.subagent_id.clone(),
                    name: self.name_of(&c.subagent_id),
                    status: c.result.status().to_string(),
                    description: c.description.clone(),
                    subagent_type: c.subagent_type.clone(),
                });
            }
        }
        if let Some(dir) = parent_session_dir {
            let subagents_dir = dir.join("subagents");
            if let Ok(entries) = std::fs::read_dir(&subagents_dir) {
                for entry in entries.flatten() {
                    let meta_path = entry.path().join("meta.json");
                    let Ok(bytes) = std::fs::read(&meta_path) else {
                        continue;
                    };
                    match serde_json::from_slice::<SubagentMeta>(&bytes) {
                        Ok(meta) => {
                            if meta.parent_session_id != parent_session_id
                                || memory_ids.contains(&meta.subagent_id)
                                || !matches!(
                                    meta.status.as_str(),
                                    "completed" | "failed" | "cancelled"
                                )
                            {
                                continue;
                            }
                            out.push(SubagentSummary {
                                subagent_id: meta.subagent_id,
                                name: meta.name,
                                status: meta.status,
                                description: meta.description,
                                subagent_type: meta.subagent_type,
                            });
                        }
                        Err(e) => {
                            tracing::warn!(
                                path = %meta_path.display(),
                                error = %e,
                                "skipping corrupt subagent meta.json"
                            );
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.subagent_id.cmp(&b.subagent_id));
        SubagentListOutcome {
            subagents: out,
            running,
            limit: self.max_concurrent,
        }
    }
    #[cfg(test)]
    pub(crate) fn max_concurrent_for_tests(&self) -> usize {
        self.max_concurrent
    }
    /// Backwards-compatible helper (no disk fallback).
    pub(crate) fn list_for_parent(&self, parent_session_id: &str) -> SubagentListOutcome {
        self.list_for_parent_in_dir(parent_session_id, None)
    }

    pub(crate) fn interrupt_target(
        &mut self,
        parent_session_id: &str,
        target: &str,
    ) -> SubagentInterruptOutcome {
        let Some(id) = self.resolve_target(parent_session_id, target) else {
            return SubagentInterruptOutcome::NotFound;
        };
        if self.idle_since.contains_key(&id) || self.idle_wake.contains_key(&id) {
            return SubagentInterruptOutcome::Noop { subagent_id: id };
        }
        if self.pending.contains_key(&id) || self.completed.contains_key(&id) {
            return SubagentInterruptOutcome::Noop { subagent_id: id };
        }
        let Some(tracker) = self.active.get(&id) else {
            return SubagentInterruptOutcome::NotFound;
        };
        let sent = tracker
            .child_handle
            .cmd_tx
            .send(SessionCommand::InterruptTurn {
                trigger: Some("interrupt_turn".to_string()),
            })
            .is_ok();
        if sent {
            self.interrupted_ids.insert(id.clone());
            SubagentInterruptOutcome::Accepted { subagent_id: id }
        } else {
            SubagentInterruptOutcome::Noop { subagent_id: id }
        }
    }
    pub(crate) fn take_interrupted(&mut self, id: &str) -> bool {
        self.interrupted_ids.remove(id)
    }
    pub(crate) fn clear_interrupted(&mut self, id: &str) {
        self.interrupted_ids.remove(id);
    }
    pub(crate) fn park_idle(
        &mut self,
        id: &str,
        wake_tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) {
        self.idle_since.insert(id.to_string(), std::time::Instant::now());
        self.idle_wake.insert(id.to_string(), wake_tx);
        self.sync_running_gauge();
    }
    pub(crate) fn unpark_idle(&mut self, id: &str) {
        self.idle_wake.remove(id);
        self.idle_since.remove(id);
        self.sync_running_gauge();
    }
    pub(crate) fn clear_idle(&mut self, id: &str) {
        self.idle_wake.remove(id);
        self.idle_since.remove(id);
        self.sync_running_gauge();
    }
    pub(crate) fn is_idle_resident(&self, id: &str) -> bool {
        self.idle_since.contains_key(id)
    }
    pub(crate) fn evict_stale_idle(
        &mut self,
        now: std::time::Instant,
        ttl: std::time::Duration,
    ) -> Vec<String> {
        let expired: Vec<String> = self
            .idle_since
            .iter()
            .filter(|(_, since)| now.saturating_duration_since(**since) >= ttl)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &expired {
            self.idle_wake.remove(id);
            self.idle_since.remove(id);
            if let Some(tracker) = self.active.get(id) {
                let _ = tracker.child_handle.cmd_tx.send(SessionCommand::Cancel {
                    cancel_subagents: true,
                    kill_background_tasks: true,
                    rewind_if_pristine: false,
                    trigger: Some("idle_ttl".to_string()),
                });
            }
            let desc = self.active.get(id).map(|t| t.description.clone()).unwrap_or_default();
            let stype = self.active.get(id).map(|t| t.subagent_type.clone()).unwrap_or_default();
            let child_sid = self
                .active
                .get(id)
                .map(|t| t.child_session_id.0.to_string())
                .unwrap_or_default();
            let result = SubagentResult {
                success: false,
                cancelled: true,
                error: Some("Subagent idle residency TTL expired".to_string()),
                subagent_id: id.clone(),
                child_session_id: child_sid,
                ..Default::default()
            };
            let _ = self.move_to_completed(id, desc, stype, result);
        }
        self.sync_running_gauge();
        expired
    }
    pub(crate) fn bump_inbox(&self) {
        self.inbox_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inbox_notify.notify_waiters();
    }
    pub(crate) fn inbox_handle(&self) -> (Arc<std::sync::atomic::AtomicU64>, Arc<Notify>) {
        (Arc::clone(&self.inbox_seq), Arc::clone(&self.inbox_notify))
    }
    pub(crate) fn begin_restore(
        &mut self,
        parent_session_id: &str,
        target: &str,
        message: &str,
    ) -> Result<(SubagentRequest, String), &'static str> {
        let Some(old_id) = self.resolve_target(parent_session_id, target) else {
            return Err("subagent_not_found");
        };
        if self.restoring.contains(&old_id) {
            return Err("restoring");
        }
        let Some(c) = self.completed.get(&old_id) else {
            return Err("not_completed");
        };
        let status = c.result.status();
        if !matches!(status, "completed" | "failed" | "cancelled") {
            return Err("not_terminal");
        }
        let description = c.description.clone();
        let subagent_type = c.subagent_type.clone();
        let persona = c.persona.clone();
        let old_name = self.name_of(&old_id);
        let new_id = uuid::Uuid::now_v7().to_string();
        if let Some(name) = old_name.clone() {
            self.name_by_id.remove(&old_id);
            self.name_by_id.insert(new_id.clone(), name.clone());
            if let Some(v) = self
                .name_owners
                .get_mut(&(parent_session_id.to_string(), name))
            {
                *v = new_id.clone();
            }
        }
        self.restoring.insert(old_id.clone());
        let (dummy_tx, _) = oneshot::channel();
        let req = SubagentRequest {
            id: new_id.clone(),
            prompt: message.to_string(),
            description,
            subagent_type,
            name: old_name,
            parent_session_id: parent_session_id.to_string(),
            parent_prompt_id: None,
            resume_from: Some(old_id),
            cwd: None,
            runtime_overrides: cf_tools::implementations::qidi_build::task::types::SubagentRuntimeOverrides {
                persona,
                ..Default::default()
            },
            run_in_background: true,
            surface_completion: true,
            fork_context: false,
            result_tx: dummy_tx,
        };
        Ok((req, new_id))
    }
    pub(crate) fn clear_restoring(&mut self, old_id: &str) {
        self.restoring.remove(old_id);
    }
    /// Finish a restore attempt. On success the restored id keeps the rebound
    /// name; on failure the new name is released and the original name is
    /// re-pointed at the source entry so it stays addressable for a retry.
    pub(crate) fn finish_restore(
        &mut self,
        parent_session_id: &str,
        old_id: &str,
        new_id: &str,
    ) {
        self.restoring.remove(old_id);
        let failed = self
            .completed
            .get(new_id)
            .is_none_or(|entry| !entry.result.success);
        if !failed {
            return;
        }
        if let Some(name) = self.name_by_id.remove(new_id) {
            let key = (parent_session_id.to_string(), name.clone());
            if self.name_owners.get(&key) == Some(&new_id.to_string()) {
                self.name_owners.remove(&key);
            }
            if self.completed.contains_key(old_id) {
                self.name_by_id.insert(old_id.to_string(), name.clone());
                self.name_owners.insert(key, old_id.to_string());
            }
        }
    }

    /// Stage 2: wait for the next inbox sequence change (polling helper kept
    /// small so it can be driven by real tests with short timeouts).
    pub(crate) async fn wait_for_inbox_sequence(
        seq: Arc<std::sync::atomic::AtomicU64>,
        timeout_ms: u64,
    ) -> cf_tools::implementations::qidi_build::task::types::SubagentWaitInputOutcome {
        let base = seq.load(std::sync::atomic::Ordering::SeqCst);
        let start = std::time::Instant::now();
        loop {
            if seq.load(std::sync::atomic::Ordering::SeqCst) != base {
                return cf_tools::implementations::qidi_build::task::types::SubagentWaitInputOutcome::Input {
                    waited_ms: start.elapsed().as_millis() as u64,
                };
            }
            let elapsed = start.elapsed();
            if elapsed >= std::time::Duration::from_millis(timeout_ms) {
                return cf_tools::implementations::qidi_build::task::types::SubagentWaitInputOutcome::TimedOut {
                    waited_ms: elapsed.as_millis() as u64,
                };
            }
            let remaining = std::time::Duration::from_millis(timeout_ms) - elapsed;
            tokio::time::sleep(remaining.min(std::time::Duration::from_millis(10))).await;
        }
    }
}
