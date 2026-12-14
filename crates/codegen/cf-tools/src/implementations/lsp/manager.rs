//! Manages multiple LSP servers, routes by file extension, collects diagnostics.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_lsp::lsp_types::{DiagnosticSeverity, Url};

use super::client::LspClient;
use super::config::LspServerConfig;
use super::{DiagnosticsNotify, FileDiagnostics, file_uri, uri_to_display_path};

#[cfg(test)]
use super::format::{format_locations_labeled, format_symbols};

pub struct DiagnosticsSummary {
    pub text: String,
    pub file_count: usize,
    pub diagnostic_count: usize,
}

/// A file whose diagnostics have not yet answered the last edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingUri {
    /// Document version sent with the edit; a versioned publish must reach it.
    pub doc_version: i32,
    /// Per-URI publish seq captured before the edit; a versionless publish
    /// must exceed it.
    pub expected_seq: u64,
}

#[derive(Default)]
pub struct PendingDiagnosticsState {
    lifecycle_id: u64,
    uris: BTreeMap<String, PendingUri>,
}

/// Result of `collect_pending_diagnostics` — pure data, no state mutation.
#[derive(Default)]
struct CollectedDiagnostics {
    lines: Vec<String>,
    file_count: usize,
    diagnostic_count: usize,
    servers_without_diagnostics: Vec<String>,
    /// Servers whose pending URIs were all answered by a publish that applies
    /// to the edit — clearable even when those answers carry no errors.
    settled_servers: Vec<String>,
}

/// Whether a published entry answers the edit recorded in `pending`.
///
/// Versioned servers are authoritative: a publish older than the document
/// version we sent must not settle the marker, otherwise a late answer from
/// before the edit would clear it. Versionless servers fall back to the
/// per-URI publish sequence.
///
/// Known narrow race (recorded in the fix spec, D1 §2.3): with a versionless
/// server, a publish for the *previous* document state that lands after the
/// marker captured `expected_seq` is indistinguishable from the answer to the
/// new edit. Servers that report a version (rust-analyzer et al.) are
/// unaffected; skip-publish servers are covered by the planned TTL backlog.
fn diagnostics_answer_pending(entry: &FileDiagnostics, pending: &PendingUri) -> bool {
    match entry.version {
        Some(version) => version >= pending.doc_version,
        None => entry.seq > pending.expected_seq,
    }
}

/// Publish seq currently stored for `path` (0 when the server never published).
fn current_diag_seq(client: &LspClient, path: &Path) -> u64 {
    let Ok(uri) = file_uri(path) else {
        return 0;
    };
    client
        .diagnostics
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&uri.to_string())
        .map(|entry| entry.seq)
        .unwrap_or(0)
}

pub struct LspManager {
    pub servers: BTreeMap<String, LspServerConfig>,
    pub clients: HashMap<String, LspClient>,
    pub workspace_root: PathBuf,
    pub initialized: bool,
    pub tools_enabled: bool,
    pub pending_diagnostics_by_server: HashMap<String, PendingDiagnosticsState>,
    pub diagnostics_ready: DiagnosticsNotify,
    pub shutting_down: bool,
    pub next_lifecycle_id: u64,
    pub notification_handle: crate::notification::ToolNotificationHandle,
}

impl Default for LspManager {
    fn default() -> Self {
        Self {
            servers: BTreeMap::new(),
            clients: HashMap::new(),
            workspace_root: PathBuf::from("/tmp"),
            initialized: false,
            tools_enabled: false,
            pending_diagnostics_by_server: HashMap::new(),
            diagnostics_ready: Arc::new(tokio::sync::Notify::new()),
            shutting_down: false,
            next_lifecycle_id: 1,
            notification_handle: crate::notification::ToolNotificationHandle::noop(),
        }
    }
}

impl LspManager {
    pub fn new(
        servers: BTreeMap<String, LspServerConfig>,
        workspace_root: PathBuf,
        tools_enabled: bool,
        notification_handle: crate::notification::ToolNotificationHandle,
    ) -> Self {
        Self {
            servers,
            workspace_root,
            tools_enabled,
            notification_handle,
            ..Self::default()
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub fn alloc_lifecycle_id(&mut self) -> u64 {
        let lifecycle_id = self.next_lifecycle_id;
        self.next_lifecycle_id = self.next_lifecycle_id.saturating_add(1);
        lifecycle_id
    }

    pub fn mark_uri_pending_diagnostics(
        &mut self,
        server_name: &str,
        lifecycle_id: u64,
        uri: Url,
        doc_version: i32,
        expected_seq: u64,
    ) {
        let pending = self
            .pending_diagnostics_by_server
            .entry(server_name.to_string())
            .or_default();
        if pending.lifecycle_id != lifecycle_id {
            pending.lifecycle_id = lifecycle_id;
            pending.uris.clear();
        }
        pending.uris.insert(
            uri.to_string(),
            PendingUri {
                doc_version,
                expected_seq,
            },
        );
    }

    pub fn mark_path_pending_diagnostics(
        &mut self,
        server_name: &str,
        lifecycle_id: u64,
        path: &Path,
        doc_version: i32,
        expected_seq: u64,
    ) {
        if let Ok(uri) = file_uri(path) {
            self.mark_uri_pending_diagnostics(
                server_name,
                lifecycle_id,
                uri,
                doc_version,
                expected_seq,
            );
        }
    }

    pub async fn ensure_initialized(&mut self) {
        if self.initialized {
            return;
        }
        self.initialized = true;

        let configs: Vec<_> = self
            .servers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (name, server_config) in configs {
            self.notification_handle
                .send_lsp_starting(crate::notification::LspServerStarting {
                    server_name: name.clone(),
                    command: server_config.command.clone(),
                });
            let lifecycle_id = self.alloc_lifecycle_id();
            match LspClient::start(
                name.clone(),
                lifecycle_id,
                server_config,
                &self.workspace_root,
                self.diagnostics_ready.clone(),
            )
            .await
            {
                Ok(client) => {
                    tracing::info!(server = %name, "LSP server ready");
                    self.notification_handle
                        .send_lsp_ready(crate::notification::LspServerReady {
                            server_name: name.clone(),
                        });
                    self.clients.insert(name, client);
                }
                Err(e) => {
                    tracing::warn!(server = %name, error = %e, "failed to start LSP server, skipping");
                    self.notification_handle.send_lsp_failed(
                        crate::notification::LspServerFailed {
                            server_name: name.clone(),
                            error: e.to_string(),
                            attempts: 0,
                        },
                    );
                }
            }
        }
    }

    pub async fn shutdown(&mut self) {
        self.shutting_down = true;
        for (name, client) in self.clients.drain() {
            tracing::info!(server = %name, "shutting down LSP server");
            client.shutdown().await;
        }
    }

    pub fn tools_enabled(&self) -> bool {
        self.tools_enabled && !self.clients.is_empty()
    }

    pub fn restartable_servers(&self) -> Vec<String> {
        self.servers
            .iter()
            .filter(|(name, cfg)| cfg.restart_on_crash() && self.clients.contains_key(*name))
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Called after any tracked file edit (`search_replace`, `edit`, `write`,
    /// `apply_patch`); bash/git mutations are not tracked.
    pub fn notify_file_changed(&mut self, path: &Path, content: &str) {
        let (server_name, lang_id) = match super::config::resolve_server(&self.servers, path) {
            Some(pair) => pair,
            None => return,
        };
        let client = match self.clients.get_mut(&server_name) {
            Some(c) => c,
            None => return,
        };
        let lifecycle_id = client.lifecycle_id;
        // Capture the baseline *before* sending: a publish that races in
        // afterwards must still look newer than the marker.
        let expected_seq = current_diag_seq(client, path);
        let Some(doc_version) = client.notify_file_change(path, content, &lang_id) else {
            return;
        };
        self.mark_path_pending_diagnostics(
            &server_name,
            lifecycle_id,
            path,
            doc_version,
            expected_seq,
        );
    }

    pub fn has_pending_diagnostics(&self) -> bool {
        self.pending_diagnostics_by_server
            .values()
            .any(|pending| !pending.uris.is_empty())
    }

    fn pending_file_count(&self) -> usize {
        self.pending_diagnostics_by_server
            .values()
            .map(|pending| pending.uris.len())
            .sum()
    }

    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        self.pending_file_count()
    }

    #[cfg(test)]
    pub fn is_uri_pending(&self, path: &Path) -> bool {
        file_uri(path)
            .map(|uri| {
                self.pending_diagnostics_by_server
                    .values()
                    .any(|pending| pending.uris.contains_key(uri.as_str()))
            })
            .unwrap_or(false)
    }

    /// Drop markers whose client is gone or belongs to an older lifecycle.
    ///
    /// A crashed/restarted server never answers the pre-restart markers, so
    /// leaving them in place would keep the drain timeout tax alive forever
    /// (the collect pass skips them, but `has_pending_diagnostics` stays true).
    fn prune_stale_pending(&mut self) {
        let clients = &self.clients;
        self.pending_diagnostics_by_server
            .retain(|server_name, pending| match clients.get(server_name) {
                Some(client) => client.lifecycle_id == pending.lifecycle_id,
                None => false,
            });
    }

    fn build_pending_diagnostics_summary(&mut self) -> Option<DiagnosticsSummary> {
        self.prune_stale_pending();
        if !self.has_pending_diagnostics() {
            return None;
        }

        let collected = self.collect_pending_diagnostics();

        if collected.lines.is_empty() {
            // Marker served its purpose: the server answered for every pending
            // URI and reported nothing worth surfacing. Drop those markers so
            // later tool calls stop paying the drain timeout. URIs that were
            // never answered keep their marker (timeout semantics unchanged).
            for server_name in &collected.settled_servers {
                self.pending_diagnostics_by_server.remove(server_name);
            }
            if self.has_pending_diagnostics() {
                tracing::debug!(
                    pending_servers = collected.servers_without_diagnostics.len(),
                    pending_file_count = self.pending_file_count(),
                    settled_servers = ?collected.settled_servers,
                    servers = ?collected.servers_without_diagnostics,
                    "no LSP diagnostics available for pending files"
                );
            } else {
                tracing::debug!(
                    settled_servers = ?collected.settled_servers,
                    "pending diagnostics settled clean, markers cleared"
                );
            }
            None
        } else {
            self.pending_diagnostics_by_server.clear();
            Some(DiagnosticsSummary {
                text: format!(
                    "<lsp-diagnostics>\n{}\n</lsp-diagnostics>",
                    collected.lines.join("\n")
                ),
                file_count: collected.file_count,
                diagnostic_count: collected.diagnostic_count,
            })
        }
    }

    /// Pure data collection — reads from clients and pending state without mutation.
    fn collect_pending_diagnostics(&self) -> CollectedDiagnostics {
        let mut result = CollectedDiagnostics::default();

        for (server_name, pending) in &self.pending_diagnostics_by_server {
            let Some(client) = self.clients.get(server_name) else {
                continue;
            };
            if client.lifecycle_id != pending.lifecycle_id {
                continue;
            }

            let map = client.diagnostics.read().unwrap_or_else(|e| e.into_inner());
            let mut server_had_diagnostics = false;
            let mut all_settled = true;

            for (uri, pending_uri) in &pending.uris {
                let Some(entry) = map.get(uri.as_str()) else {
                    // The server has not published anything for this file yet.
                    all_settled = false;
                    continue;
                };
                if !diagnostics_answer_pending(entry, pending_uri) {
                    // The stored publish predates the edit it would settle, so
                    // its messages describe an older document state. Keep the
                    // marker (the timeout path still guards it) but do not
                    // render possibly-fixed errors.
                    all_settled = false;
                    continue;
                }
                server_had_diagnostics = true;
                let display_path = uri_to_display_path(uri);
                let mut has_header = false;

                for d in &entry.items {
                    let label = match d.severity {
                        Some(DiagnosticSeverity::ERROR) => "error",
                        Some(DiagnosticSeverity::WARNING) => "warn",
                        _ => continue,
                    };
                    if !has_header {
                        result.lines.push(format!("{display_path}:"));
                        has_header = true;
                        result.file_count += 1;
                    }
                    result.diagnostic_count += 1;
                    let msg = d
                        .message
                        .replace("</lsp-diagnostics>", "&lt;/lsp-diagnostics&gt;")
                        .replace("</system-reminder>", "&lt;/system-reminder&gt;");
                    result
                        .lines
                        .push(format!("  {label}[L{}]: {msg}", d.range.start.line + 1));
                }
            }

            if all_settled {
                result.settled_servers.push(server_name.clone());
            }

            if !server_had_diagnostics {
                result.servers_without_diagnostics.push(server_name.clone());
            }
        }

        result
    }

    /// Auto-open file if needed, return cloned socket for lock-free dispatch.
    /// Single resolve — no double lookup.
    pub async fn socket_for_file(&mut self, path: &Path) -> Option<async_lsp::ServerSocket> {
        let (server_name, lang_id) = super::config::resolve_server(&self.servers, path)?;
        // Auto-open if not yet tracked.
        let needs_open = self
            .clients
            .get(&server_name)
            .and_then(|c| {
                file_uri(path)
                    .ok()
                    .map(|uri| !c.open_documents.contains_key(&uri.to_string()))
            })
            .unwrap_or(false);
        if needs_open
            && let Ok(content) = tokio::fs::read_to_string(path).await
            && let Some(client) = self.clients.get_mut(&server_name)
        {
            let _ = client.notify_file_change(path, &content, &lang_id);
            tokio::task::yield_now().await;
        }
        self.clients.get(&server_name).map(|c| c.socket.clone())
    }

    pub fn all_sockets(&self) -> Vec<async_lsp::ServerSocket> {
        self.clients.values().map(|c| c.socket.clone()).collect()
    }

    #[cfg(test)]
    pub fn client_for_file_mut(&mut self, path: &Path) -> Option<&mut LspClient> {
        let (server_name, _) = super::config::resolve_server(&self.servers, path)?;
        self.clients.get_mut(&server_name)
    }

    #[cfg(test)]
    pub async fn dispatch_tool_typed(
        &mut self,
        input: &super::LspToolInput,
    ) -> super::LspToolResult {
        use super::{LspOperation, LspToolResult};

        let err = |msg: String| LspToolResult {
            text: msg,
            is_error: true,
        };

        let result = match input.operation {
            LspOperation::GoToDefinition
            | LspOperation::FindReferences
            | LspOperation::Hover
            | LspOperation::GoToImplementation => {
                let (Some(fp), Some(line), Some(col)) =
                    (&input.file_path, input.line, input.character)
                else {
                    return err("Required: file_path (string), line (int), character (int).".into());
                };
                let path = PathBuf::from(fp);
                let Some(client) = self.client_for_file_mut(&path) else {
                    return err(format!("No LSP server configured for {}", path.display()));
                };
                match input.operation {
                    LspOperation::GoToDefinition => client
                        .goto_definition(&path, line, col)
                        .await
                        .map(|l| format_locations_labeled("Definition", &l)),
                    LspOperation::FindReferences => client
                        .goto_references(&path, line, col)
                        .await
                        .map(|l| format_locations_labeled("References", &l)),
                    LspOperation::GoToImplementation => client
                        .goto_implementation(&path, line, col)
                        .await
                        .map(|l| format_locations_labeled("Implementations", &l)),
                    LspOperation::Hover => client.hover(&path, line, col).await.map(|opt| {
                        opt.unwrap_or_else(|| "No hover information available.".to_string())
                    }),
                    _ => unreachable!(),
                }
            }
            LspOperation::DocumentSymbol => {
                let Some(ref file_path) = input.file_path else {
                    return err("Required: file_path (string).".into());
                };
                let path = PathBuf::from(file_path);
                let Some(client) = self.client_for_file_mut(&path) else {
                    return err(format!("No LSP server configured for {}", path.display()));
                };
                client
                    .document_symbols(&path)
                    .await
                    .map(|s| format_symbols(&s))
            }
            LspOperation::WorkspaceSymbol => {
                let Some(ref query) = input.query else {
                    return err("Required: query (string).".into());
                };
                if self.clients.is_empty() {
                    return err("No LSP servers are running.".into());
                }
                let mut all_symbols = Vec::new();
                let mut last_err = None;
                for client in self.clients.values_mut() {
                    match client.workspace_symbols(query).await {
                        Ok(symbols) => all_symbols.extend(symbols),
                        Err(e) => {
                            last_err = Some(e);
                        }
                    }
                }
                if all_symbols.is_empty() {
                    match last_err {
                        Some(e) => Err(e),
                        None => Ok(format_symbols(&[])),
                    }
                } else {
                    Ok(format_symbols(&all_symbols))
                }
            }
            // Phase-1 read-only ops are exercised through the production router
            // (`LspBackendAdapter::dispatch`), not this legacy test helper.
            LspOperation::PrepareRename | LspOperation::CallHierarchy => {
                return err(format!(
                    "{} is not routed through dispatch_tool_typed; use LspBackendAdapter::dispatch",
                    input.operation
                ));
            }
        };

        match result {
            Ok(text) => LspToolResult {
                text,
                is_error: false,
            },
            Err(e) => {
                tracing::warn!(error = %e, "LSP tool failed");
                LspToolResult {
                    text: format!("LSP error: {e}"),
                    is_error: true,
                }
            }
        }
    }
}

/// Drops the lock during the Notify wait so `notify_file_changed` isn't blocked.
pub async fn drain_lsp_diagnostics(
    lsp_manager: &tokio::sync::Mutex<LspManager>,
    timeout: std::time::Duration,
) -> Option<DiagnosticsSummary> {
    let mut lsp = lsp_manager.lock().await;
    if !lsp.has_pending_diagnostics() {
        return None;
    }

    if let Some(summary) = lsp.build_pending_diagnostics_summary() {
        return Some(summary);
    }

    // The build may have settled and cleared every marker while reporting
    // nothing (a clean file). Nothing is pending any more, so waiting for a
    // publish that will never come would only add the timeout to the tool
    // call. Re-check instead of sleeping out the full timeout.
    if !lsp.has_pending_diagnostics() {
        return None;
    }

    // Register waiter before dropping lock so notify_one() isn't lost.
    let notify = lsp.diagnostics_ready.clone();
    let notified = notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    drop(lsp);

    let _ = tokio::time::timeout(timeout, &mut notified).await;

    let mut lsp = lsp_manager.lock().await;
    let result = lsp.build_pending_diagnostics_summary();
    if result.is_none() {
        tracing::debug!(
            pending_file_count = lsp.pending_file_count(),
            timeout_ms = timeout.as_millis() as u64,
            "LSP diagnostics not available after timeout, preserving pending state"
        );
    }
    result
}
