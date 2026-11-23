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
    infer, SymbolBackend, SymbolDef, SymbolHit, SymbolIndexStatus, SymbolKind, SymbolQueryError,
};
use parking_lot::Mutex;

use crate::file_system::get_index_cache_path;

#[derive(Default)]
struct LazyIndex {
    handle: Option<Arc<IndexManagerHandle>>,
    spawn_attempted: bool,
}

/// Re-spell a path with this platform's separator (index keys are produced by
/// walking the tree, so on Windows they use `\`).
fn native_separators(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Code-graph backed [`SymbolBackend`].
///
/// Manual `Debug`: the engine handle is not `Debug`, and the handle is an
/// implementation detail anyway.
///
/// `Clone` (cheap): every field is a path or an `Arc`, so a clone shares the
/// same actor and readiness flag. The async trait methods need it to hand an
/// owned backend to `spawn_blocking`.
#[derive(Clone)]
pub struct GraphSymbolBackend {
    root: PathBuf,
    cache_path: PathBuf,
    /// `Arc` so clones share one lazy actor (a clone must not double-spawn).
    lazy: Arc<Mutex<LazyIndex>>,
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
            lazy: Arc::new(Mutex::new(LazyIndex::default())),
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

    /// Path forms that may match an index key.
    ///
    /// Slice B1 finding (real-index probe): the engine stores
    /// `to_relative_path(root, walked_path)` (`manager/builder.rs`), which on
    /// Windows carries **backslash** separators — so the workspace-relative
    /// argument as typed (`src/lib.rs`) matches nothing until it is re-spelled
    /// with native separators and joined to the root. Candidates are tried in
    /// order and the first one the snapshot recognises wins.
    fn path_candidates(&self, file: &Path) -> Vec<PathBuf> {
        let mut out = vec![file.to_path_buf(), self.root.join(file)];
        // NOTE: compare the **string** forms, not the `Path`s — on Windows
        // `Path` equality treats `/` and `\` as the same separator, so a
        // `Path` comparison would report "unchanged" and skip the re-spelling
        // that the index keys actually need.
        let native = native_separators(file);
        if native.to_string_lossy() != file.to_string_lossy() {
            out.push(self.root.join(&native));
            out.push(native);
        }
        if let Ok(canonical) = dunce::canonicalize(self.root.join(file)) {
            out.push(canonical);
        }
        out.dedup();
        out
    }

    /// §四.1: single-file incremental reindex on staleness (mtime/size check
    /// lives in the snapshot); the current snapshot still serves queries.
    ///
    /// `key` is an **index key**, not a filesystem path: the fast builder
    /// stores `to_relative_path(root, walked_path)` (`manager/builder.rs`),
    /// so it is root-relative with native separators. Handing it straight to
    /// `fs::metadata` resolves it against the **process CWD** — under
    /// `cargo test` that is the crate directory, so a different file that
    /// happens to share the relative path (`src\lib.rs`) compares as stale and
    /// gets reindexed *over the queried file's slot*. The index then answers
    /// `outline` from one file and `find` from another (the two query paths
    /// disagree on the very same key). Anchor first, then probe the disk.
    fn refresh_if_stale(&self, handle: &Arc<IndexManagerHandle>, key: &Path) {
        let Ok(snapshot) = handle.get_snapshot() else {
            return;
        };
        // `get_file_meta`, not `is_file_stale`: the latter takes a single path
        // and uses it both as the index key and as the disk probe, which is
        // exactly the conflation that caused the bug. Look the cached meta up
        // by key, compare against the root-anchored path.
        let Some(cached) = snapshot.get_file_meta(&key.to_string_lossy()) else {
            return;
        };
        let fs_path = if key.is_absolute() {
            key.to_path_buf()
        } else {
            self.root.join(key)
        };
        if cached.is_stale(&fs_path) {
            tracing::debug!(
                path = % key.display(),
                "symbol index stale -> sending single-file reindex event"
            );
            // Send the **absolute** path — `reindex_file` re-derives the index
            // key from it via `to_relative_path`, so the key stays stable.
            let _ = handle.send_event(FileEvent::modified(fs_path));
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

    /// Slice B1 kind/container annotation for an outline.
    ///
    /// `defs` must already be sorted by line. The kind is inferred from the
    /// definition's own source line. The container is the enclosing
    /// `impl`/`trait`/`mod` block label found by scanning the source upward
    /// with brace tracking — the graph cannot answer this (`impl_item` is a
    /// *reference* capture, not a definition), and `None` means top-level (the
    /// tool layer renders the file stem in that case).
    fn annotate_outline_defs(defs: &mut [SymbolDef], source: &[u8]) {
        let text = String::from_utf8_lossy(source);
        let lines: Vec<&str> = text.lines().collect();
        for def in defs.iter_mut() {
            let Some(line_text) = lines.get(def.line.saturating_sub(1)).copied() else {
                continue; // stale index entry — leave Unknown / no container
            };
            def.kind = infer::derive_kind_from_line(line_text);
            def.container = infer::find_container_label(&lines, def.line);
        }
    }

    /// Blocking body of [`SymbolBackend::outline`] (also exercised by tests).
    ///
    /// Slice B1: reads the file's symbols through
    /// [`ScopeGraphIndex::definitions_in_file`] — the fast builder never
    /// materializes per-file `ScopeGraph`s, so `get_graph` is a dead end on
    /// every real index (verified against a live index in the tests below).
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
            .find(|candidate| snapshot.has_file_meta(candidate))
            .ok_or_else(|| SymbolQueryError::FileNotIndexed(file.to_string()))?;

        self.refresh_if_stale(&handle, &key);

        let source = std::fs::read(self.root.join(rel))
            .map_err(|err| SymbolQueryError::Backend(format!("read {file}: {err}")))?;

        // The index stores `(name, line)` only — no kind, no range. Kind and
        // container are **inferred** from the definition's own source line
        // (spec §三: 不许虚构 kind); unreadable lines stay `Unknown` and the
        // tool renders them as `kind=?`. `end_line` is therefore unknown.
        let mut defs: Vec<SymbolDef> = snapshot
            .definitions_in_file(&key)
            .into_iter()
            .map(|(name, line)| SymbolDef {
                name,
                kind: SymbolKind::Unknown,
                line,
                end_line: None,
                container: None,
            })
            .collect();
        Self::annotate_outline_defs(&mut defs, &source);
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

    /// Blocking body of [`SymbolBackend::implementations`] (spec §三.4).
    ///
    /// The graph index stores no trait→impl relation (the fast builder records
    /// `impl_item` as a *reference* capture, never a queryable impl edge), so
    /// this is a name-based **textual scan** of the indexed files — the
    /// in-engine equivalent of `rg 'impl .* for'`. The tool tags every result
    /// `[approximate]` (spec §三.4). Enumeration is gitignore-aware
    /// (`file_paths_with_meta`); `target/` is outside the index by the gate.
    pub fn implementations_blocking(
        &self,
        trait_name: &str,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        let handle = self.require_ready()?;
        let snapshot = handle
            .get_snapshot()
            .map_err(|err| SymbolQueryError::Backend(err.to_string()))?;
        let root = self.root.clone();
        // Lazily read each indexed file (reading stops once the cap is hit).
        let files = snapshot.file_paths_with_meta().filter_map(move |(rel, _meta)| {
            let bytes = std::fs::read(root.join(rel)).ok()?;
            Some((rel.to_string(), String::from_utf8_lossy(&bytes).into_owned()))
        });
        Ok(collect_impl_hits(files, trait_name, IMPL_SCAN_CAP)
            .into_iter()
            .take(limit)
            .collect())
    }
}

/// Cap on impl hits gathered per query (bounds memory/IO; the tool reports
/// "… and M more" against this, mirroring `symbol_find`'s fetch cap).
const IMPL_SCAN_CAP: usize = 5000;

/// Collect `impl <…> <trait_name> <…> for <Type>` hits from `(path, contents)`
/// pairs. Pure (no IO) so it is unit-tested without a live index. Stops at
/// `cap` — the caller's iterator is lazy, so unread files are never opened.
fn collect_impl_hits<I>(files: I, trait_name: &str, cap: usize) -> Vec<SymbolHit>
where
    I: Iterator<Item = (String, String)>,
{
    let mut hits = Vec::new();
    for (rel, contents) in files {
        for (idx, line) in contents.lines().enumerate() {
            if line_impls_trait(line, trait_name) {
                hits.push(SymbolHit {
                    file: rel.clone(),
                    line: idx + 1,
                    matched_symbol: None,
                });
                if hits.len() >= cap {
                    return hits;
                }
            }
        }
    }
    hits
}

/// Does `line` read as `impl <…> <trait_name> <…> for <Type>`?
///
/// Approximate + textual (mirrors `rg 'impl .* for'`): requires the `impl`
/// keyword, then `trait_name` as a **whole identifier token**, then ` for `.
/// Whole-token matching avoids `Tool` matching inside `ToolCall`; false
/// negatives on macro / blanket / fully-qualified impls are expected and are
/// exactly what the tool's `[approximate]` tag documents.
fn line_impls_trait(line: &str, trait_name: &str) -> bool {
    if trait_name.is_empty() {
        return false;
    }
    let l = line.trim();
    if l.starts_with("//") || l.starts_with("/*") || l.starts_with('*') {
        return false;
    }
    let Some(for_idx) = l.find(" for ") else {
        return false;
    };
    let Some(impl_idx) = l.find("impl") else {
        return false;
    };
    if impl_idx >= for_idx {
        return false;
    }
    token_present(&l[impl_idx..for_idx], trait_name)
}

/// Is `needle` present in `hay` as a whole identifier token (not glued to
/// other identifier characters)? Byte-safe: `hay.get(from..)` never panics on
/// a non-char-boundary offset.
fn token_present(hay: &str, needle: &str) -> bool {
    let bytes = hay.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || nb.len() > bytes.len() {
        return false;
    }
    let mut from = 0usize;
    while from <= bytes.len() {
        let Some(sub) = hay.get(from..) else {
            return false;
        };
        let Some(rel) = sub.find(needle) else {
            return false;
        };
        let start = from + rel;
        let end = start + nb.len();
        let before_ok = start == 0 || !is_ident_byte(bytes[start - 1]);
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod impl_scan_tests {
    use super::*;

    #[test]
    fn line_impls_trait_matches_the_impl_for_form() {
        assert!(line_impls_trait("impl LspBackend for LspBackendAdapter {", "LspBackend"));
        assert!(line_impls_trait("    impl<T> Handler<T> for Foo {", "Handler"));
        assert!(line_impls_trait("unsafe impl Send for X {}", "Send"));
        assert!(line_impls_trait("impl foo::Tool for Bar {}", "Tool"));
    }

    #[test]
    fn line_impls_trait_rejects_non_matches() {
        // Trait on the wrong side of `for`.
        assert!(!line_impls_trait("impl Foo for LspBackend {}", "LspBackend"));
        // Substring of a longer identifier is not a whole token.
        assert!(!line_impls_trait("impl ToolCall for X {}", "Tool"));
        // Comments are skipped.
        assert!(!line_impls_trait("// impl Foo for Bar", "Foo"));
        assert!(!line_impls_trait("/// impl Foo for Bar", "Foo"));
        // No ` for `.
        assert!(!line_impls_trait("impl Foo {}", "Foo"));
        // Empty trait name never matches.
        assert!(!line_impls_trait("impl Foo for Bar", ""));
    }

    #[test]
    fn collect_impl_hits_scans_contents_and_caps() {
        let files = vec![
            (
                "src/a.rs".to_string(),
                "impl Tool for A {}\nfn x() {}\nimpl Tool for B {}\n".to_string(),
            ),
            (
                "src/b.rs".to_string(),
                "struct C;\nimpl Tool for C {}\n".to_string(),
            ),
        ];
        let hits = collect_impl_hits(files.into_iter(), "Tool", 100);
        assert_eq!(hits.len(), 3, "{hits:?}");
        assert_eq!(
            hits[0],
            SymbolHit {
                file: "src/a.rs".into(),
                line: 1,
                matched_symbol: None
            }
        );
        assert_eq!(
            hits[1],
            SymbolHit {
                file: "src/a.rs".into(),
                line: 3,
                matched_symbol: None
            }
        );
        assert_eq!(
            hits[2],
            SymbolHit {
                file: "src/b.rs".into(),
                line: 2,
                matched_symbol: None
            }
        );

        // Cap short-circuits.
        let capped = collect_impl_hits(
            vec![(
                "a".to_string(),
                "impl Tool for A {}\nimpl Tool for B {}\n".to_string(),
            )]
            .into_iter(),
            "Tool",
            1,
        );
        assert_eq!(capped.len(), 1);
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

    // The `*_blocking` bodies park on `oneshot::blocking_recv()` inside the
    // actor handle (`index_manager.rs:277/294/302`), which panics with
    // "Cannot block the current thread from within a runtime" when polled
    // straight from a Tokio worker. Every async entry point therefore hands an
    // owned clone to the blocking pool and only awaits the join — never call
    // the blocking bodies from async context.
    //
    // Degrade semantics are unchanged: the first query still returns
    // `IndexBuilding` from inside the blocking pool (§四.3).
    async fn outline(&self, file: &str, limit: usize) -> Result<Vec<SymbolDef>, SymbolQueryError> {
        let file = file.to_owned();
        let backend = self.clone();
        tokio::task::spawn_blocking(move || backend.outline_blocking(&file, limit))
            .await
            .map_err(|err| SymbolQueryError::Backend(format!("symbol query task failed: {err}")))?
    }

    async fn find(&self, name: &str, limit: usize) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        let name = name.to_owned();
        let backend = self.clone();
        tokio::task::spawn_blocking(move || backend.find_blocking(&name, limit))
            .await
            .map_err(|err| SymbolQueryError::Backend(format!("symbol query task failed: {err}")))?
    }

    async fn references(
        &self,
        name: &str,
        file: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        let name = name.to_owned();
        let file = file.map(str::to_owned);
        let backend = self.clone();
        tokio::task::spawn_blocking(move || {
            backend.references_blocking(&name, file.as_deref(), limit)
        })
        .await
        .map_err(|err| SymbolQueryError::Backend(format!("symbol query task failed: {err}")))?
    }

    async fn implementations(
        &self,
        trait_name: &str,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
        let trait_name = trait_name.to_owned();
        let backend = self.clone();
        tokio::task::spawn_blocking(move || backend.implementations_blocking(&trait_name, limit))
            .await
            .map_err(|err| SymbolQueryError::Backend(format!("symbol query task failed: {err}")))?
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

    // ---- Slice B1: kind/container inference + real-index key matching ----

    #[test]
    fn annotate_outline_defs_infers_kind_and_impl_container() {
        let source = b"pub struct Alpha;\nimpl Trait for Alpha {\n    pub fn beta() {}\n}\n";
        let mut defs = vec![
            SymbolDef {
                name: "Alpha".into(),
                kind: SymbolKind::Unknown,
                line: 1,
                end_line: Some(1),
                container: None,
            },
            SymbolDef {
                name: "beta".into(),
                kind: SymbolKind::Unknown,
                line: 3,
                end_line: Some(3),
                container: None,
            },
        ];
        GraphSymbolBackend::annotate_outline_defs(&mut defs, source);
        assert_eq!(defs[0].kind, SymbolKind::Struct);
        assert_eq!(defs[0].container, None, "top-level def has no container");
        assert_eq!(defs[1].kind, SymbolKind::Fn);
        assert_eq!(
            defs[1].container.as_deref(),
            Some("impl Trait for Alpha"),
            "method must be attributed to its impl block"
        );
    }

    #[test]
    fn annotate_outline_defs_leaves_unknown_when_line_is_missing() {
        let mut defs = vec![SymbolDef {
            name: "ghost".into(),
            kind: SymbolKind::Unknown,
            line: 99,
            end_line: Some(100),
            container: None,
        }];
        GraphSymbolBackend::annotate_outline_defs(&mut defs, b"only one line\n");
        assert_eq!(defs[0].kind, SymbolKind::Unknown);
        assert_eq!(defs[0].container, None);
    }

    /// Real-index verification (slice A's open item): which path form does the
    /// snapshot key on, and does a **workspace-relative** `file` argument hit
    /// it? The contract under test is `outline("src/lib.rs")` — the probe
    /// lines below record which candidate form the index actually stores.
    #[test]
    fn outline_resolves_workspace_relative_path_against_a_real_index() {
        let root = temp_workspace("real-index");
        // Richer fixture than the shared helper: a top-level struct, a method
        // inside an impl block, and a top-level fn after the closed impl.
        std::fs::write(
            root.join("src/lib.rs"),
            "pub struct Alpha;\n\nimpl Shape for Alpha {\n    pub fn beta() {}\n}\n\npub fn gamma() {}\n",
        )
        .expect("write fixture");
        let backend =
            GraphSymbolBackend::for_test(&root, root.join("cache").join("goto_index.bin"));

        // First query degrades; poll the background build until ready.
        assert!(matches!(
            backend.outline_blocking("src/lib.rs", 50),
            Err(SymbolQueryError::IndexBuilding)
        ));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while backend.status() != SymbolIndexStatus::Ready {
            assert!(
                std::time::Instant::now() < deadline,
                "index build did not finish within 60s"
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
        }

        let handle = backend.ensure_handle();
        let snapshot = handle.get_snapshot().expect("snapshot");
        // Probe: the engine keys files by `to_relative_path(root, walked_path)`
        // (manager/builder.rs) — on Windows that is a **backslash** relative
        // path, so the as-typed forward-slash argument matches nothing until
        // `path_candidates` re-spells it with native separators (slice B1 fix).
        let rel = Path::new("src/lib.rs");
        let engine_key = native_separators(rel);
        let as_typed_defs = snapshot.definitions_in_file(rel);
        let engine_defs = snapshot.definitions_in_file(&engine_key);
        let diag: Vec<String> = snapshot
            .file_paths_with_meta()
            .map(|(path, _)| path.to_string())
            .collect();
        println!(
            "symbol index key probe: engine_relative_hits={} as_typed_hits={} file_count={} paths={:?}",
            engine_defs.len(),
            as_typed_defs.len(),
            snapshot.file_count(),
            diag
        );
        assert!(
            !engine_defs.is_empty(),
            "index must key files by root-relative paths (engine key form)"
        );
        #[cfg(windows)]
        assert!(
            as_typed_defs.is_empty(),
            "forward-slash spelling must NOT match on Windows — this is why path_candidates re-spells"
        );

        // The tool-facing contract: workspace-relative `file` resolves.
        let defs = backend
            .outline_blocking("src/lib.rs", 50)
            .expect("relative path must resolve after the build");
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"Alpha"), "defs: {names:?}");
        assert!(names.contains(&"beta"), "defs: {names:?}");
        assert!(names.contains(&"gamma"), "defs: {names:?}");
        let alpha = defs.iter().find(|d| d.name == "Alpha").expect("Alpha");
        assert_eq!(alpha.kind, SymbolKind::Struct, "kind inferred from source line");
        assert_eq!(alpha.container, None, "top-level def has no container");
        let beta = defs.iter().find(|d| d.name == "beta").expect("beta");
        assert_eq!(beta.kind, SymbolKind::Fn, "kind inferred from source line");
        assert_eq!(
            beta.container.as_deref(),
            Some("impl Shape for Alpha"),
            "method must be attributed to its impl block (impl is a *reference* capture in the graph, so this comes from the source scan)"
        );
        let gamma = defs.iter().find(|d| d.name == "gamma").expect("gamma");
        assert_eq!(
            gamma.container, None,
            "top-level fn after a closed impl must not inherit its container"
        );

        // `find` against the same live index: the engine resolves names through
        // the flat definitions table, so it works independently of the outline
        // path (slice B1 verification of both query surfaces).
        let hits = backend
            .find_blocking("beta", 10)
            .expect("find must resolve a live definition");
        assert!(
            hits.iter().any(|hit| hit.line == 4),
            "find must locate `beta` at its definition line: {hits:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn implementations_first_query_degrades_like_other_queries() {
        // Slice B2: `implementations` is now implemented (textual scan), so the
        // first query follows the same non-blocking degrade contract as
        // outline/find — `IndexBuilding`, never a block on the build (§四.3).
        let root = temp_workspace("impls");
        let backend =
            GraphSymbolBackend::for_test(&root, root.join("cache").join("goto_index.bin"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let err = runtime
            .block_on(SymbolBackend::implementations(&backend, "SymbolBackend", 10))
            .expect_err("first implementations query must degrade, not block");
        assert!(
            matches!(err, SymbolQueryError::IndexBuilding),
            "got {err:?}"
        );
        assert!(backend.spawn_attempted(), "first query must spawn the actor");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Regression (user-reported panic): the async trait methods ran the
    /// blocking bodies straight on the Tokio worker. `get_snapshot()` parks on
    /// `oneshot::blocking_recv()` (`index_manager.rs:273-280`), which aborts
    /// with "Cannot block the current thread from within a runtime".
    /// `#[tokio::test]` builds a current-thread runtime, so any direct blocking
    /// call made while polling the future fails this test.
    #[tokio::test]
    async fn async_queries_do_not_block_the_tokio_runtime() {
        let root = temp_workspace("async-runtime");
        // Trait + impl + a real call site: `references` must find gamma's call
        // to beta, so the expectation cannot ride on "the definition counts as
        // a reference".
        std::fs::write(
            root.join("src/lib.rs"),
            "\
pub trait Shape {\n\
    fn area(&self) -> f64;\n\
}\n\
\n\
pub struct Alpha {\n\
    pub w: f64,\n\
}\n\
\n\
impl Shape for Alpha {\n\
    fn area(&self) -> f64 {\n\
        self.w * self.w\n\
    }\n\
}\n\
\n\
pub fn beta() -> f64 {\n\
    1.0\n\
}\n\
\n\
pub fn gamma() -> f64 {\n\
    beta()\n\
}\n",
        )
        .expect("write fixture");

        let backend =
            GraphSymbolBackend::for_test(&root, root.join("cache").join("goto_index.bin"));

        // First query still degrades (§四.3) — and must not block doing it.
        let first = backend.outline("src/lib.rs", 50).await;
        assert!(
            matches!(first, Err(SymbolQueryError::IndexBuilding)),
            "first query must degrade with IndexBuilding, got {first:?}"
        );

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while backend.status() != SymbolIndexStatus::Ready {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("index build did not finish within 5s");

        let source = std::fs::read_to_string(root.join("src/lib.rs")).expect("read fixture");
        let line_of = |want: &str, matcher: fn(&str) -> bool| -> usize {
            source
                .lines()
                .position(|line| matcher(line))
                .unwrap_or_else(|| panic!("fixture line {want:?} missing"))
                + 1
        };
        let beta_def = line_of("pub fn beta", |line| line.starts_with("pub fn beta"));
        // The call site, not the definition: only the call line trims to `beta()`.
        let gamma_call = line_of("beta() call", |line| line.trim() == "beta()");
        let impl_line = line_of("impl Shape for Alpha", |line| {
            line.starts_with("impl Shape for Alpha")
        });

        let defs = backend.outline("src/lib.rs", 50).await.expect("outline");
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        for want in ["Alpha", "beta", "gamma"] {
            assert!(names.contains(&want), "outline missing {want}: {names:?}");
        }

        let found = backend.find("beta", 10).await.expect("find");
        assert!(
            found.iter().any(|hit| hit.line == beta_def),
            "find must locate beta at line {beta_def}: {found:?}"
        );

        // Index keys carry native separators on Windows — normalise before
        // comparing the workspace-relative suffix.
        let refs = backend
            .references("beta", Some("src/lib.rs"), 10)
            .await
            .expect("references");
        assert!(
            refs.iter().any(|hit| hit.line == gamma_call
                && hit.file.replace('\\', "/").ends_with("src/lib.rs")),
            "references must include gamma's call at line {gamma_call}: {refs:?}"
        );

        let impls = backend
            .implementations("Shape", 10)
            .await
            .expect("implementations");
        assert!(
            impls.iter().any(|hit| hit.line == impl_line
                && hit.file.replace('\\', "/").ends_with("src/lib.rs")),
            "implementations must include the impl at line {impl_line}: {impls:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
