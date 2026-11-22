//! `IndexManager`-backed implementation of the `symbol_*` tool backend.
//!
//! Spec: `docs/fix-plans/2026-11-22-codebase-graph-phase1-spec.md`.
//!
//! Why this lives in cf-workspace (not cf-tools): cf-tools declares the
//! [`SymbolBackend`] surface so the tool layer has no graph-engine dependency;
//! the concrete actor wiring belongs to the crate that already owns the index
//! lifecycle (`file_system::codebase_index`) **and** the canonical cache path
//! helper (`get_index_cache_path`), which spec §二.4 makes mandatory.
//!
//! Hard constraints honoured here:
//! * §二.1 in-process actor only — **no `code-graph` CLI subprocess** on the
//!   query path (1.4 s/query, no incrementality).
//! * §二.3 lazy: constructing the backend spawns nothing; the **first query**
//!   starts the background build.
//! * §二.4 cache path is always [`get_index_cache_path`] (grok_home). The
//!   engine default (`<repo root>/.goto_index.bin`) is never used — Phase 0
//!   tripped on it (stray file in repo root = AGENTS.md §1 violation).
//! * §四.1 staleness: a stale file pushes one `Modified` event (the actor's
//!   single-file incremental reindex); queries never wait for it.
//! * §四.3 degrade: while building, queries return `IndexBuilding` (never a
//!   silent empty result, never a blocking wait).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cf_codebase_graph::{
    FileEvent, IndexManager, IndexManagerConfig, IndexManagerHandle, SymbolLocation,
};
use cf_tools::implementations::symbols::{
    SymbolBackend, SymbolDef, SymbolHit, SymbolIndexStatus, SymbolKind, SymbolQueryError,
};
use parking_lot::Mutex;

use crate::file_system::get_index_cache_path;

#[derive(Default)]
struct LazyIndex {
    handle: Option<Arc<IndexManagerHandle>>,
    spawn_attempted: bool,
}

/// Code-graph backed [`SymbolBackend`].
///
/// Manual `Debug`: the engine handle is not `Debug`, and the handle is an
/// implementation detail anyway.
pub struct GraphSymbolBackend {
    root: PathBuf,
    cache_path: PathBuf,
    lazy: Mutex<LazyIndex>,
    /// Flipped once the actor answered a probe (cache loaded or build done).
    ready: Arc<AtomicBool>,
}

impl std::fmt::Debug for GraphSymbolBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphSymbolBackend")
            .field("root", &self.root)
            .field("cache_path", &self.cache_path)
            .field("status", &self.status())
            .field("spawn_attempted", &self.spawn_attempted())
            .finish()
    }
}

impl GraphSymbolBackend {
    /// Production constructor: the cache path is **always**
    /// [`get_index_cache_path`] (grok_home, §二.4). There is deliberately no
    /// public way to pass an arbitrary cache path.
    pub fn for_workspace(root: &Path) -> Self {
        Self::with_cache_path(root.to_path_buf(), get_index_cache_path(root))
    }

    fn with_cache_path(root: PathBuf, cache_path: PathBuf) -> Self {
        Self {
            root,
            cache_path,
            lazy: Mutex::new(LazyIndex::default()),
            ready: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Test-only: keep the cache in a temp dir so the real grok_home cache is
    /// never touched (spec §五).
    #[cfg(test)]
    pub(crate) fn for_test(root: &Path, cache_path: PathBuf) -> Self {
        Self::with_cache_path(root.to_path_buf(), cache_path)
    }

    /// Cache file actually in use (§二.4 assertion point).
    pub fn cache_path(&self) -> &Path {
        &self.cache_path
    }

    /// Workspace root the index is built over.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Did any query spawn the actor yet?
    pub fn spawn_attempted(&self) -> bool {
        self.lazy.lock().spawn_attempted
    }

    fn ensure_handle(&self) -> Arc<IndexManagerHandle> {
        let mut lazy = self.lazy.lock();
        if let Some(handle) = &lazy.handle {
            return handle.clone();
        }

        // §二.4: explicit cache path. `IndexManagerConfig::new(root)` alone
        // would default to `<repo root>/.goto_index.bin` — forbidden.
        let config =
            IndexManagerConfig::new(self.root.clone()).with_cache_path(self.cache_path.clone());
        let handle = IndexManager::spawn(config);
        lazy.handle = Some(handle.clone());
        lazy.spawn_attempted = true;
        drop(lazy);

        // Readiness probe: `get_file_count()` parks in the actor's command
        // channel until load/build finishes, then we flip the flag. Queries do
        // not wait on this thread (§四.3).
        let ready = self.ready.clone();
        let probe = handle.clone();
        std::thread::Builder::new()
            .name("symbol-index-ready".to_string())
            .spawn(move || {
                let _ = probe.get_file_count();
                ready.store(true, Ordering::SeqCst);
            })
            .ok();

        self.lazy.lock().handle.clone().expect("handle stored above")
    }

    /// Actor handle only when the index can answer right now; otherwise the
    /// caller degrades with "building".
    fn require_ready(&self) -> Result<Arc<IndexManagerHandle>, SymbolQueryError> {
        let status = self.status();
        let handle = self.ensure_handle();
        match status {
            SymbolIndexStatus::Ready => Ok(handle),
            // First query: the build was just kicked off in the background.
            _ => Err(SymbolQueryError::IndexBuilding),
        }
    }

    fn path_candidates(&self, file: &Path) -> Vec<PathBuf> {
        let mut out = vec![self.root.join(file), file.to_path_buf()];
        if let Ok(canonical) = dunce::canonicalize(self.root.join(file)) {
            out.push(canonical);
        }
        out
    }

    /// §四.1: single-file incremental reindex on staleness (mtime/size check
    /// lives in the snapshot); the current snapshot still serves queries.
    fn refresh_if_stale(&self, handle: &Arc<IndexManagerHandle>, key: &Path) {
        let Ok(snapshot) = handle.get_snapshot() else {
            return;
        };
        if snapshot.is_indexed(key) && snapshot.is_file_stale(key) {
            tracing::debug!(
                path = % key.display(),
                "symbol index stale -> sending single-file reindex event"
            );
            let _ = handle.send_event(FileEvent::modified(key.to_path_buf()));
        }
    }

    fn hits(locations: Vec<SymbolLocation>, limit: usize) -> Vec<SymbolHit> {
        locations
            .into_iter()
            .map(|loc| SymbolHit {
                file: loc.path,
                line: loc.line,
                matched_symbol: loc.matched_symbol,
            })
            .take(limit)
            .collect()
    }

    /// Blocking body of [`SymbolBackend::outline`] (also exercised by tests).
    pub fn outline_blocking(
        &self,
        file: &str,
        limit: usize,
    ) -> Result<Vec<SymbolDef>, SymbolQueryError> {
        let handle = self.require_ready()?;
        let rel = Path::new(file);
        let snapshot = handle
            .get_snapshot()
            .map_err(|err| SymbolQueryError::Backend(err.to_string()))?;

        let key = self
            .path_candidates(rel)
            .into_iter()
            .find(|candidate| snapshot.is_indexed(candidate))
            .ok_or_else(|| SymbolQueryError::FileNotIndexed(file.to_string()))?;

        self.refresh_if_stale(&handle, &key);

        let source = std::fs::read(self.root.join(rel))
            .map_err(|err| SymbolQueryError::Backend(format!("read {file}: {err}")))?;
        let graph = snapshot
            .get_graph(&key)
            .ok_or_else(|| SymbolQueryError::FileNotIndexed(file.to_string()))?;

        // NOTE(slice B): the graph stores `(name, range)` only — no kind
        // metadata, so `SymbolKind::Unknown` for now.
        let mut defs: Vec<SymbolDef> = graph
            .get_definitions(&source)
            .into_iter()
            .map(|(name, range)| SymbolDef {
                name,
                kind: SymbolKind::Unknown,
                line: range.start_line_1indexed(),
                end_line: Some(range.end_line_1indexed()),
            })
            .collect();
        defs.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));
        defs.dedup();
        defs.truncate(limit);
        Ok(defs)
    }

    /// Blocking body of [`SymbolBackend::find`].
    pub fn find_blocking(
        &self,
        name: &str,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        let handle = self.require_ready()?;
        let locations = handle
            .find_definitions_blocking(name.to_string(), None)
            .map_err(|err| SymbolQueryError::Backend(err.to_string()))?;
        Ok(Self::hits(locations, limit))
    }

    /// Blocking body of [`SymbolBackend::references`].
    pub fn references_blocking(
        &self,
        name: &str,
        file: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        let handle = self.require_ready()?;
        let context = file.map(|file| self.root.join(file));
        let locations = handle
            .find_references_blocking(name.to_string(), context)
            .map_err(|err| SymbolQueryError::Backend(err.to_string()))?;
        Ok(Self::hits(locations, limit))
    }
}

#[async_trait::async_trait]
impl SymbolBackend for GraphSymbolBackend {
    fn status(&self) -> SymbolIndexStatus {
        let lazy = self.lazy.lock();
        if lazy.handle.is_none() {
            SymbolIndexStatus::NotStarted
        } else if self.ready.load(Ordering::SeqCst) {
            SymbolIndexStatus::Ready
        } else {
            SymbolIndexStatus::Building
        }
    }

    async fn outline(&self, file: &str, limit: usize) -> Result<Vec<SymbolDef>, SymbolQueryError> {
        self.outline_blocking(file, limit)
    }

    async fn find(&self, name: &str, limit: usize) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        self.find_blocking(name, limit)
    }

    async fn references(
        &self,
        name: &str,
        file: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        self.references_blocking(name, file, limit)
    }

    async fn implementations(
        &self,
        trait_name: &str,
        _limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        // Slice A scope: the engine has no impl-relation query (spec §三.4 left
        // this open: scope_graph feasibility unverified → rg fallback or P2).
        let _ = trait_name;
        Err(SymbolQueryError::Unsupported(
            "symbol_implementations（scope_graph 不提供 impl 关系查询，待 slice B 落地 rg 兜底）"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cf-workspace-symbol-{}-{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).expect("create temp workspace");
        std::fs::write(dir.join("src/lib.rs"), "pub struct Alpha;\npub fn beta() {}\n")
            .expect("write source");
        dir
    }

    #[test]
    fn backend_is_lazy_and_spawns_nothing_before_first_query() {
        let root = temp_workspace("lazy");
        let cache = root.join("cache").join("goto_index.bin");
        let backend = GraphSymbolBackend::for_test(&root, cache.clone());

        assert_eq!(backend.status(), SymbolIndexStatus::NotStarted);
        assert!(!backend.spawn_attempted(), "construction must not spawn");
        assert_eq!(backend.status(), SymbolIndexStatus::NotStarted);
        assert!(!backend.spawn_attempted(), "status() must not spawn");
        assert_eq!(backend.cache_path(), cache.as_path());
        assert_eq!(backend.root(), root.as_path());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn first_query_starts_background_build_and_degrades_instead_of_blocking() {
        let root = temp_workspace("first-query");
        let backend =
            GraphSymbolBackend::for_test(&root, root.join("cache").join("goto_index.bin"));
        assert!(!backend.spawn_attempted());

        let started = std::time::Instant::now();
        let result = backend.outline_blocking("src/lib.rs", 50);
        let elapsed = started.elapsed();

        assert!(backend.spawn_attempted(), "first query must spawn the actor");
        match result {
            Err(SymbolQueryError::IndexBuilding) => {}
            other => panic!("first query must degrade with IndexBuilding, got {other:?}"),
        }
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "query must not block on the build, took {elapsed:?}"
        );
        assert_ne!(backend.status(), SymbolIndexStatus::NotStarted);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_path_is_forced_to_grok_home_and_never_in_repo_root() {
        let root = temp_workspace("cache");
        let backend = GraphSymbolBackend::for_workspace(&root);
        let path = backend.cache_path().to_path_buf();

        assert_eq!(path, get_index_cache_path(&root), "§二.4: canonical path");
        assert!(
            path.starts_with(cf_tools::util::grok_home::grok_home()),
            "cache must live under grok_home, got {path:?}"
        );
        assert_eq!(
            path.file_name().and_then(|f| f.to_str()),
            Some("goto_index.bin")
        );
        // The forbidden engine default (`cache.rs:49`).
        assert_ne!(path, root.join(".goto_index.bin"));
        assert!(!path.starts_with(&root), "cache must not sit in the repo");
        assert!(!backend.spawn_attempted(), "cache path inspection must not spawn");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn implementations_reports_unsupported_with_a_next_step() {
        let root = temp_workspace("impls");
        let backend =
            GraphSymbolBackend::for_test(&root, root.join("cache").join("goto_index.bin"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let err = runtime
            .block_on(SymbolBackend::implementations(&backend, "SymbolBackend", 10))
            .expect_err("implementations is unsupported in slice A");
        match &err {
            SymbolQueryError::Unsupported(what) => assert!(what.contains("symbol_implementations")),
            other => panic!("expected Unsupported, got {other:?}"),
        }
        assert!(err.hint().contains("rg -n"), "hint must offer a next step");

        let _ = std::fs::remove_dir_all(&root);
    }
}
