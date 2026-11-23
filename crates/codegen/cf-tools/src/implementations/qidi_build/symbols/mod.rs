//! `symbol_outline` / `symbol_find` — code-graph symbol tools (Phase 1, slice B1).
//!
//! Spec: `docs/fix-plans/2026-11-22-codebase-graph-phase1-spec.md` §三.1 / §三.2.
//!
//! Shape mirrors the `lsp` tool: a `QidiBuild`-namespaced `Tool` whose backend
//! (`Arc<dyn SymbolBackend>`) is injected into `Resources` by the shell **only**
//! when the enable gate (`QIDI_SYMBOL_TOOLS` / `[features] symbol_tools`) and
//! the file-count gate both pass. No backend → the tool answers with the
//! enable hint (never a silent empty result).
//!
//! Kind policy (spec §三 + slice-B1 decision): the graph index stores
//! `(name, range)` only, so `kind` is **inferred from the definition's own
//! source line** ([`crate::implementations::symbols::infer`]) and rendered as
//! `kind=?` when not inferable. Kinds are never fabricated.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use cf_tool_runtime::{ListToolsContext, ToolCallContext};
use cf_tool_types::ToolDescription;

use crate::implementations::symbols::{
    infer, SymbolBackend, SymbolDef, SymbolFindInput, SymbolHit, SymbolKindFilter,
    SymbolOutlineInput, SymbolQueryError, SYMBOL_TOOLS_ENABLE_HINT,
};
use crate::types::output::ToolOutput;
use crate::types::tool_metadata::{shared_resources, ToolMetadata};
use crate::types::tool::{ToolKind, ToolNamespace};

/// Default / clamp ceiling for `symbol_outline`'s `limit` (spec §三.1).
pub const OUTLINE_DEFAULT_LIMIT: usize = 200;
/// Hard ceiling for `symbol_outline`'s `limit` (spec §三.1).
pub const OUTLINE_MAX_LIMIT: usize = 1000;

/// Default / clamp ceiling for `symbol_find`'s `limit` (spec §三.2).
pub const FIND_DEFAULT_LIMIT: usize = 20;
/// Hard ceiling for `symbol_find`'s `limit` (spec §三.2).
pub const FIND_MAX_LIMIT: usize = 100;
/// Internal fetch cap for `symbol_find`.
///
/// The tool reports "… and M more", so it needs the total candidate count —
/// the backend truncates at the limit it is given. 5000 bounds memory and IO
/// (this repo's most ambiguous name, `new`, has 558 definitions per Phase 0).
const FIND_FETCH_CAP: usize = 5000;

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SymbolToolOutput(pub String);

impl cf_tool_runtime::ToolOutput for SymbolToolOutput {}

impl From<SymbolToolOutput> for ToolOutput {
    fn from(o: SymbolToolOutput) -> Self {
        ToolOutput::Text(o.0.into())
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Fetch the symbol backend from `Resources`, or `None` when the gate is off.
async fn symbol_backend(resources: &crate::types::resources::SharedResources) -> Option<Arc<dyn SymbolBackend>> {
    let res = resources.lock().await;
    res.get::<Arc<dyn SymbolBackend>>().cloned()
}

/// Map a backend error onto a tool error, carrying the corrective hint
/// (spec §四.3: the degrade path always states the next action).
fn backend_error(err: SymbolQueryError) -> cf_tool_runtime::ToolError {
    cf_tool_runtime::ToolError::custom("symbol_index", err.hint())
}

/// One annotated candidate row: kind + signature line, both read from disk.
#[derive(Clone)]
struct Annotated {
    kind: Option<crate::implementations::symbols::SymbolKind>,
    signature: Option<String>,
}

/// Read the definition line of each hit (grouped per file, one open per file)
/// and infer kind + signature. Unreadable rows degrade to `kind=?`.
fn annotate_rows(cwd: &Path, hits: &[SymbolHit], indices: &[usize]) -> Vec<Annotated> {
    let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
    for &idx in indices {
        by_file.entry(hits[idx].file.as_str()).or_default().push(idx);
    }
    let mut out: Vec<Annotated> = indices
        .iter()
        .map(|_| Annotated {
            kind: None,
            signature: None,
        })
        .collect();
    for (file, hit_indices) in by_file {
        let wanted: Vec<usize> = hit_indices.iter().map(|&i| hits[i].line).collect();
        let lines = infer::read_lines_at(&cwd.join(file), &wanted);
        for (slot, &hit_idx) in hit_indices.iter().enumerate() {
            let Some(text) = lines.get(&hits[hit_idx].line) else {
                continue;
            };
            out[slot] = Annotated {
                kind: Some(infer::derive_kind_from_line(text)),
                signature: Some(infer::normalize_signature(text)),
            };
        }
    }
    out
}

// ---------------------------------------------------------------------------
// symbol_outline
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct SymbolOutlineTool;

impl ToolMetadata for SymbolOutlineTool {
    fn kind(&self) -> ToolKind {
        // Code-intelligence family: shares `lsp`'s capability / residency
        // profile (read-only, imported). Deliberately no new `ToolKind`
        // variant — the exhaustive taxonomy tables stay untouched.
        ToolKind::Lsp
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        r#"Symbol skeleton of one file from the in-process code-graph index — the cheap replacement for reading a large file whole (a 300-token table instead of a 25K-token read).
Output: one row per definition, `kind name line [container]` (container = enclosing impl/trait/mod block, or the file name when top-level), plus a summary line. `kind` is inferred from each definition's source line (the index stores names+ranges only); `?` means not inferable.
The first query triggers a background index build (about 60s cold, about 14s with a warm cache); afterwards queries are served from the cache and updated incrementally when files change. While the index is building the tool says so and suggests `grep` / `read_file` instead — retry a few seconds later.
Only available when explicitly enabled (env QIDI_SYMBOL_TOOLS=1 or config `[features] symbol_tools = true`) and the workspace is under the file-count gate; otherwise the tool explains how to enable it. Use `symbol_find` to locate a name across the workspace."#
    }
}

impl cf_tool_runtime::Tool for SymbolOutlineTool {
    type Args = SymbolOutlineInput;
    type Output = SymbolToolOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new("symbol_outline").expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(
            "symbol_outline",
            ToolMetadata::description_template(self),
        )
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        ctx: ToolCallContext,
        input: SymbolOutlineInput,
    ) -> Result<SymbolToolOutput, cf_tool_runtime::ToolError> {
        let resources = shared_resources(&ctx)?;
        let Some(backend) = symbol_backend(&resources).await else {
            return Err(cf_tool_runtime::ToolError::custom(
                "symbol_index",
                SYMBOL_TOOLS_ENABLE_HINT.to_string(),
            ));
        };

        let requested = input.limit;
        let limit = requested.min(OUTLINE_MAX_LIMIT);
        let defs = backend
            .outline(input.file.trim(), limit)
            .await
            .map_err(backend_error)?;

        Ok(SymbolToolOutput(render_outline(
            &input.file, &defs, requested, limit,
        )))
    }
}

/// File name without directories or extension (`src/lib.rs` → `lib`) — the
/// top-level container column of `symbol_outline` (spec §三.1 example:
/// `struct LspManager 83 manager`).
fn file_stem(file: &str) -> String {
    let normalized = file.replace('\\', "/");
    let name = normalized.rsplit('/').next().unwrap_or(&normalized);
    name.rsplit_once('.')
        .map(|(stem, _)| stem.to_string())
        .unwrap_or_else(|| name.to_string())
}

/// Render the skeleton table (pure function — unit-tested without a backend).
fn render_outline(file: &str, defs: &[SymbolDef], requested: usize, limit: usize) -> String {
    if defs.is_empty() {
        return format!(
            "symbol_outline: `{file}` — 0 symbols in the index.\n\
             Either the file defines nothing indexable, or the path is not the workspace-relative path the index uses. \
             Confirm with list_dir / `rg -n '^(pub )?(fn|struct|enum|trait|impl|mod) ' {file}`."
        );
    }

    let mut out = format!(
        "symbol_outline: {file} — {} symbols (kind inferred from source lines; `?` = not inferable)\n",
        defs.len()
    );
    let stem = file_stem(file);
    for def in defs {
        // Spec §三.1 `[container]`: the enclosing impl/trait/mod block, or the
        // file stem when the definition is top-level.
        let container = def.container.clone().unwrap_or_else(|| stem.clone());
        out.push_str(&format!(
            "  {} {} {} {}\n",
            def.kind.token(),
            def.name,
            def.line,
            container
        ));
    }
    if requested > OUTLINE_MAX_LIMIT {
        out.push_str(&format!(
            "[note: limit clamped {requested} → {OUTLINE_MAX_LIMIT}]\n"
        ));
    }
    if defs.len() == limit {
        out.push_str(&format!(
            "[note: showing first {limit} rows — the file may define more; raise `limit` (max {OUTLINE_MAX_LIMIT})]\n"
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// symbol_find
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct SymbolFindTool;

impl ToolMetadata for SymbolFindTool {
    fn kind(&self) -> ToolKind {
        // See `SymbolOutlineTool::kind` — code-intelligence family.
        ToolKind::Lsp
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        r#"Find definitions by exact name across the workspace (in-process code-graph index).
Multiple matches are ambiguity, not an error: every candidate is listed as `file:line kind signature` (e.g. `new` has hundreds of definitions in a Rust repo). Optional `kind` filter (fn/struct/enum/trait/impl/mod/const — any other value is rejected, not ignored); `kind` is inferred from each definition's source line, so definitions whose kind cannot be inferred are excluded when the filter is set. Output is capped (default 20, max 100) and always says how many more candidates exist and how to refine.
The first query triggers a background index build (about 60s cold, about 14s with a warm cache); afterwards cached + incrementally updated. Only available when explicitly enabled (env QIDI_SYMBOL_TOOLS=1 or config `[features] symbol_tools = true`) and the workspace is under the file-count gate.
This tool finds definitions only — for references, call sites or any-mention search use `grep`."#
    }
}

impl cf_tool_runtime::Tool for SymbolFindTool {
    type Args = SymbolFindInput;
    type Output = SymbolToolOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new("symbol_find").expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(
            "symbol_find",
            ToolMetadata::description_template(self),
        )
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        ctx: ToolCallContext,
        input: SymbolFindInput,
    ) -> Result<SymbolToolOutput, cf_tool_runtime::ToolError> {
        let resources = shared_resources(&ctx)?;
        let Some(backend) = symbol_backend(&resources).await else {
            return Err(cf_tool_runtime::ToolError::custom(
                "symbol_index",
                SYMBOL_TOOLS_ENABLE_HINT.to_string(),
            ));
        };

        let requested = input.limit;
        let limit = requested.min(FIND_MAX_LIMIT);
        // Fetch more than we show so the output can report the true total
        // ("… and M more"); the cap keeps memory/IO bounded.
        let hits = backend
            .find(input.name.trim(), FIND_FETCH_CAP)
            .await
            .map_err(backend_error)?;

        if hits.is_empty() {
            return Ok(SymbolToolOutput(render_find_empty(&input.name)));
        }

        let cwd = crate::types::tool_metadata::resolve_cwd(&ctx, &resources).await?;
        Ok(SymbolToolOutput(render_find(
            &cwd,
            &input.name,
            input.kind,
            &hits,
            requested,
            limit,
        )))
    }
}

/// Empty result — never silent: states what the index covers and the next step.
fn render_find_empty(name: &str) -> String {
    format!(
        "symbol_find: no definitions named `{name}` in the symbol index.\n\
         The index stores definitions only (not locals, call sites or references). Next steps:\n\
         - any-mention search: `rg -n '{name}'`\n\
         - check spelling/case, or search a distinctive substring with `rg`\n\
         - if the workspace was just opened, the first query starts a background build (~60s) — retry shortly"
    )
}

/// Render the candidate list. Pure apart from the source-line reads needed for
/// kind/signature (grouped per file).
fn render_find(
    cwd: &Path,
    name: &str,
    kind_filter: Option<SymbolKindFilter>,
    hits: &[SymbolHit],
    requested: usize,
    limit: usize,
) -> String {
    let total = hits.len();
    let total_display = if total >= FIND_FETCH_CAP {
        format!("≥{FIND_FETCH_CAP}")
    } else {
        total.to_string()
    };

    // Filter pass (only when a kind filter is active): annotate every fetched
    // candidate, keep the matching ones.
    let mut annotations: HashMap<usize, Annotated> = HashMap::new();
    let mut kept: Vec<usize> = (0..hits.len()).collect();
    let mut uninferable = 0usize;
    if let Some(filter) = kind_filter {
        let all: Vec<Annotated> = annotate_rows(cwd, hits, &kept);
        let mut filtered = Vec::new();
        for (slot, &idx) in kept.iter().enumerate() {
            match all[slot].kind {
                Some(kind) if kind == filter.as_symbol_kind() => {
                    annotations.insert(idx, all[slot].clone());
                    filtered.push(idx);
                }
                None => uninferable += 1,
                Some(_) => {}
            }
        }
        kept = filtered;
    }

    let shown: Vec<usize> = kept.iter().take(limit).copied().collect();
    let unread: Vec<usize> = shown
        .iter()
        .copied()
        .filter(|idx| !annotations.contains_key(idx))
        .collect();
    for (idx, annotated) in unread
        .iter()
        .zip(annotate_rows(cwd, hits, &unread).into_iter())
    {
        annotations.insert(*idx, annotated);
    }

    let mut out = if let Some(filter) = kind_filter {
        format!(
            "symbol_find: `{name}` kind={} — {total_display} definitions total, {} match (showing {})\n",
            filter.as_str(),
            kept.len(),
            shown.len()
        )
    } else {
        format!(
            "symbol_find: `{name}` — {total_display} definitions (showing {})\n",
            shown.len()
        )
    };

    let mut unreadable_rows = 0usize;
    for &idx in &shown {
        let hit = &hits[idx];
        let annotated = &annotations[&idx];
        let kind = annotated.kind.map(|k| k.token()).unwrap_or("?");
        // The index records paths with native separators; display them with
        // forward slashes so rows are copy-pasteable into other tools.
        let file = hit.file.replace('\\', "/");
        match &annotated.signature {
            Some(signature) => out.push_str(&format!("  {kind} {file}:{}  {signature}\n", hit.line)),
            None => {
                unreadable_rows += 1;
                out.push_str(&format!("  {kind} {file}:{}  <line unreadable>\n", hit.line));
            }
        }
    }

    if let Some(filter) = kind_filter {
        out.push_str(&format!(
            "[note: kind is inferred from each definition's source line; {} definitions whose kind could not be inferred were excluded by kind={}]\n",
            uninferable,
            filter.as_str()
        ));
    }
    if requested > FIND_MAX_LIMIT {
        out.push_str(&format!(
            "[note: limit clamped {requested} → {FIND_MAX_LIMIT}]\n"
        ));
    }
    if kept.len() > shown.len() {
        out.push_str(&format!(
            "… and {} more (refine with kind= or a longer/more specific name)\n",
            kept.len() - shown.len()
        ));
    } else if total >= FIND_FETCH_CAP {
        out.push_str(&format!(
            "… at least {FIND_FETCH_CAP} definitions exist (fetch cap reached) — refine with kind= or a longer/more specific name\n"
        ));
    }
    if unreadable_rows > 0 {
        out.push_str(&format!(
            "[note: {unreadable_rows} rows could not be read from disk (stale index?) — shown as `?`]\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::implementations::symbols::{
        SymbolDef, SymbolIndexStatus, SymbolKind, SymbolQueryError,
    };
    use crate::types::resources::{Cwd, Resources};
    use crate::types::tool_metadata::test_ctx;

    /// In-memory backend — no index, no CLI, no grok_home cache (spec §五).
    #[derive(Debug)]
    struct MockBackend {
        status: SymbolIndexStatus,
        outline: Result<Vec<SymbolDef>, SymbolQueryError>,
        find: Result<Vec<SymbolHit>, SymbolQueryError>,
        last_outline_limit: std::sync::Mutex<Option<usize>>,
        last_find_limit: std::sync::Mutex<Option<usize>>,
    }

    impl MockBackend {
        fn new(
            status: SymbolIndexStatus,
            outline: Result<Vec<SymbolDef>, SymbolQueryError>,
            find: Result<Vec<SymbolHit>, SymbolQueryError>,
        ) -> Arc<Self> {
            Arc::new(Self {
                status,
                outline,
                find,
                last_outline_limit: std::sync::Mutex::new(None),
                last_find_limit: std::sync::Mutex::new(None),
            })
        }
    }

    #[async_trait::async_trait]
    impl SymbolBackend for MockBackend {
        fn status(&self) -> SymbolIndexStatus {
            self.status
        }

        async fn outline(
            &self,
            _file: &str,
            limit: usize,
        ) -> Result<Vec<SymbolDef>, SymbolQueryError> {
            *self.last_outline_limit.lock().unwrap() = Some(limit);
            self.outline
                .as_ref()
                .map(|defs| defs.iter().take(limit).cloned().collect())
                .map_err(|err| err.clone())
        }

        async fn find(
            &self,
            _name: &str,
            limit: usize,
        ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
            *self.last_find_limit.lock().unwrap() = Some(limit);
            self.find
                .as_ref()
                .map(|hits| hits.iter().take(limit).cloned().collect())
                .map_err(|err| err.clone())
        }

        async fn references(
            &self,
            _name: &str,
            _file: Option<&str>,
            _limit: usize,
        ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
            Err(SymbolQueryError::Unsupported("references".into()))
        }

        async fn implementations(
            &self,
            _trait_name: &str,
            _limit: usize,
        ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
            Err(SymbolQueryError::Unsupported("implementations".into()))
        }
    }

    fn def(name: &str, line: usize, container: Option<&str>) -> SymbolDef {
        SymbolDef {
            name: name.to_string(),
            kind: SymbolKind::Unknown,
            line,
            end_line: Some(line + 2),
            container: container.map(str::to_string),
        }
    }

    fn hit(file: &str, line: usize) -> SymbolHit {
        SymbolHit {
            file: file.to_string(),
            line,
            matched_symbol: None,
        }
    }

    fn ctx(backend: Option<Arc<dyn SymbolBackend>>, cwd: &Path) -> ToolCallContext {
        let mut resources = Resources::new();
        if let Some(backend) = backend {
            resources.insert(backend);
        }
        resources.insert(Cwd(cwd.to_path_buf()));
        test_ctx(resources.into_shared())
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cf-tools-symbol-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    // ---- symbol_outline ----

    #[tokio::test]
    async fn outline_renders_kind_name_line_container_table() {
        let backend = MockBackend::new(
            SymbolIndexStatus::Ready,
            Ok(vec![
                SymbolDef {
                    kind: SymbolKind::Struct,
                    ..def("Alpha", 1, None)
                },
                SymbolDef {
                    kind: SymbolKind::Fn,
                    ..def("beta", 2, Some("impl Alpha"))
                },
            ]),
            Ok(vec![]),
        );
        let out = cf_tool_runtime::Tool::run(
            &SymbolOutlineTool,
            ctx(Some(backend.clone() as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolOutlineInput {
                file: "src/lib.rs".into(),
                limit: 200,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert!(text.contains("symbol_outline: src/lib.rs — 2 symbols"), "{text}");
        assert!(
            text.contains("  struct Alpha 1 lib"),
            "top-level def gets the file stem as container: {text}"
        );
        assert!(text.contains("  fn beta 2 impl Alpha"), "{text}");
        assert!(!text.contains("clamped"), "{text}");
    }

    #[test]
    fn file_stem_strips_directories_and_extension() {
        assert_eq!(file_stem("src/lib.rs"), "lib");
        assert_eq!(file_stem("crates\\codegen\\cf-tools\\src\\lib.rs"), "lib");
        assert_eq!(file_stem("Makefile"), "Makefile");
    }

    #[tokio::test]
    async fn outline_clamps_limit_and_says_so() {
        let backend = MockBackend::new(SymbolIndexStatus::Ready, Ok(vec![def("a", 1, None)]), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolOutlineTool,
            ctx(Some(backend.clone() as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolOutlineInput {
                file: "src/lib.rs".into(),
                limit: 5000,
            },
        )
        .await
        .unwrap();
        assert_eq!(*backend.last_outline_limit.lock().unwrap(), Some(1000));
        assert!(out.0.contains("[note: limit clamped 5000 → 1000]"), "{}", out.0);
    }

    #[tokio::test]
    async fn outline_notes_truncation_when_at_limit() {
        let defs: Vec<SymbolDef> = (1..=200).map(|i| def(&format!("s{i}"), i, None)).collect();
        let backend = MockBackend::new(SymbolIndexStatus::Ready, Ok(defs), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolOutlineTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolOutlineInput {
                file: "src/lib.rs".into(),
                limit: 200,
            },
        )
        .await
        .unwrap();
        assert!(out.0.contains("[note: showing first 200 rows"), "{}", out.0);
    }

    #[tokio::test]
    async fn outline_empty_file_says_what_to_check() {
        let backend = MockBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolOutlineTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolOutlineInput {
                file: "src/empty.rs".into(),
                limit: 200,
            },
        )
        .await
        .unwrap();
        assert!(out.0.contains("0 symbols"), "{}", out.0);
        assert!(out.0.contains("rg -n"), "{}", out.0);
    }

    #[tokio::test]
    async fn outline_index_building_degrades_with_grep_advice() {
        let backend = MockBackend::new(
            SymbolIndexStatus::Building,
            Err(SymbolQueryError::IndexBuilding),
            Ok(vec![]),
        );
        let err = cf_tool_runtime::Tool::run(
            &SymbolOutlineTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolOutlineInput {
                file: "src/lib.rs".into(),
                limit: 200,
            },
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("构建中"), "{msg}");
        assert!(msg.contains("grep"), "{msg}");
        assert!(msg.contains("稍后重试"), "{msg}");
        assert!(!msg.contains("未启用"), "building must not claim disabled: {msg}");
        assert!(!msg.contains("QIDI_SYMBOL_TOOLS"), "building must not suggest re-enabling: {msg}");
    }

    #[tokio::test]
    async fn outline_file_not_indexed_names_the_file() {
        let backend = MockBackend::new(
            SymbolIndexStatus::Ready,
            Err(SymbolQueryError::FileNotIndexed("src/gone.rs".into())),
            Ok(vec![]),
        );
        let err = cf_tool_runtime::Tool::run(
            &SymbolOutlineTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolOutlineInput {
                file: "src/gone.rs".into(),
                limit: 200,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("src/gone.rs"), "{err}");
    }

    #[tokio::test]
    async fn outline_without_backend_returns_enable_hint() {
        let err = cf_tool_runtime::Tool::run(
            &SymbolOutlineTool,
            ctx(None, Path::new(".")),
            SymbolOutlineInput {
                file: "src/lib.rs".into(),
                limit: 200,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("QIDI_SYMBOL_TOOLS=1"), "{err}");
    }

    // ---- symbol_find ----

    #[tokio::test]
    async fn find_lists_every_candidate_and_counts_the_rest() {
        let hits: Vec<SymbolHit> = (1..=25).map(|i| hit("src/a.rs", i)).collect();
        let backend = MockBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(hits));
        let dir = temp_dir("find-ambiguity");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), (1..=25).map(|i| format!("line {i}\n")).collect::<String>())
            .unwrap();
        let out = cf_tool_runtime::Tool::run(
            &SymbolFindTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), &dir),
            SymbolFindInput {
                name: "new".into(),
                kind: None,
                limit: 20,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert!(text.contains("`new` — 25 definitions (showing 20)"), "{text}");
        assert_eq!(text.matches("src/a.rs:").count(), 20, "{text}");
        assert!(text.contains("… and 5 more (refine with kind="), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn find_reads_kind_and_signature_from_disk() {
        let dir = temp_dir("find-signature");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/a.rs"),
            "// header\npub fn make() -> Self {\n    Self\n}\nimpl Foo for Bar {\n    fn make() {}\n}\n",
        )
        .unwrap();
        let backend = MockBackend::new(
            SymbolIndexStatus::Ready,
            Ok(vec![]),
            Ok(vec![hit("src/a.rs", 2), hit("src/a.rs", 6)]),
        );
        let out = cf_tool_runtime::Tool::run(
            &SymbolFindTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), &dir),
            SymbolFindInput {
                name: "make".into(),
                kind: None,
                limit: 20,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert!(text.contains("fn src/a.rs:2  pub fn make() -> Self {"), "{text}");
        assert!(text.contains("fn src/a.rs:6  fn make() {}"), "{text}");
        assert!(!text.contains("<line unreadable>"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn find_kind_filter_keeps_only_matching_rows() {
        let dir = temp_dir("find-kind");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/a.rs"),
            "pub fn new() -> Self {}\npub struct New;\nimpl Foo for Bar {}\n",
        )
        .unwrap();
        let backend = MockBackend::new(
            SymbolIndexStatus::Ready,
            Ok(vec![]),
            Ok(vec![
                hit("src/a.rs", 1),
                hit("src/a.rs", 2),
                hit("src/a.rs", 3),
                // Unreadable row: proves uninferable defs are excluded AND counted.
                hit("src/missing.rs", 1),
            ]),
        );
        let out = cf_tool_runtime::Tool::run(
            &SymbolFindTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), &dir),
            SymbolFindInput {
                name: "new".into(),
                kind: Some(SymbolKindFilter::Fn),
                limit: 20,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert!(text.contains("kind=fn — 4 definitions total, 1 match"), "{text}");
        assert!(text.contains("fn src/a.rs:1  pub fn new() -> Self {}"), "{text}");
        assert!(!text.contains("struct New"), "{text}");
        assert!(!text.contains("impl Foo"), "{text}");
        assert!(
            text.contains("1 definitions whose kind could not be inferred were excluded"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn find_empty_result_is_not_silent() {
        let backend = MockBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolFindTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolFindInput {
                name: "NoSuchSymbol".into(),
                kind: None,
                limit: 20,
            },
        )
        .await
        .unwrap();
        assert!(out.0.contains("no definitions named `NoSuchSymbol`"), "{}", out.0);
        assert!(out.0.contains("rg -n 'NoSuchSymbol'"), "{}", out.0);
    }

    #[tokio::test]
    async fn find_clamps_limit_and_says_so() {
        let hits: Vec<SymbolHit> = (1..=300).map(|i| hit("src/a.rs", i)).collect();
        let backend = MockBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(hits));
        let dir = temp_dir("find-clamp");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), (1..=300).map(|i| format!("line {i}\n")).collect::<String>())
            .unwrap();
        let out = cf_tool_runtime::Tool::run(
            &SymbolFindTool,
            ctx(Some(backend.clone() as Arc<dyn SymbolBackend>), &dir),
            SymbolFindInput {
                name: "x".into(),
                kind: None,
                limit: 500,
            },
        )
        .await
        .unwrap();
        assert_eq!(*backend.last_find_limit.lock().unwrap(), Some(FIND_FETCH_CAP));
        let text = out.0;
        assert!(text.contains("[note: limit clamped 500 → 100]"), "{text}");
        assert!(text.contains("… and 200 more"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn find_index_building_degrades() {
        let backend = MockBackend::new(
            SymbolIndexStatus::NotStarted,
            Ok(vec![]),
            Err(SymbolQueryError::IndexBuilding),
        );
        let err = cf_tool_runtime::Tool::run(
            &SymbolFindTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolFindInput {
                name: "new".into(),
                kind: None,
                limit: 20,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("构建中"), "{err}");
    }

    #[tokio::test]
    async fn find_without_backend_returns_enable_hint() {
        let err = cf_tool_runtime::Tool::run(
            &SymbolFindTool,
            ctx(None, Path::new(".")),
            SymbolFindInput {
                name: "new".into(),
                kind: None,
                limit: 20,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("QIDI_SYMBOL_TOOLS=1"), "{err}");
    }
}

// ---------------------------------------------------------------------------
// symbol_references (spec §三.3 — approximate, tag is mandatory)
// ---------------------------------------------------------------------------

use crate::implementations::symbols::{SymbolImplementationsInput, SymbolReferencesInput};

/// Hard ceiling for `symbol_references`'s `limit` (spec §三.3: clamp 200).
pub const REFERENCES_MAX_LIMIT: usize = 200;
/// Hard ceiling for `symbol_implementations`'s `limit`. Spec §三.4 states only
/// the default (50); the ceiling mirrors `symbol_references` for symmetry.
pub const IMPLEMENTATIONS_MAX_LIMIT: usize = 200;
/// Fetch cap so "… and M more" reports a truthful total (mirrors
/// `FIND_FETCH_CAP`); bounds memory/IO on ambiguous names.
const REFERENCES_FETCH_CAP: usize = 5000;

/// Fixed first line for `symbol_references` (spec §三.3 — hard requirement:
/// Phase 0 measured `load_servers` false negatives, so this can never drop).
pub const REFERENCES_APPROX_TAG: &str =
    "[approximate: name-based matching, may miss method-call forms; verify with rg]";

/// Fixed first line for `symbol_implementations` (spec §三.4 — approximate).
pub const IMPLEMENTATIONS_APPROX_TAG: &str =
    "[approximate: name-based textual scan of indexed files (mirrors `rg 'impl .* for'`); may miss generic/qualified/macro forms — verify with rg]";

#[derive(Debug, Default)]
pub struct SymbolReferencesTool;

impl ToolMetadata for SymbolReferencesTool {
    fn kind(&self) -> ToolKind {
        // See `SymbolOutlineTool::kind` — code-intelligence family.
        ToolKind::Lsp
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        r#"Approximate reference (call-site) lookup for a name across the workspace (in-process code-graph index).
APPROXIMATE, name-based matching — the first output line is always tagged `[approximate: ...]` because the index matches the name textually and misses method-call / qualified / re-exported forms (Phase 0 measured false negatives, e.g. `load_servers`). An empty result is NOT proof the name is unused — always confirm with the `rg` command the tool prints.
Parameters: `name` (required), `file` (optional — narrows results to references inside one workspace-relative file), `limit` (default 50, clamped to 200).
The first query triggers a background index build (about 60s cold, about 14s warm); afterwards cached + incrementally updated. While building the tool says so and suggests `grep`. Only available when explicitly enabled (env QIDI_SYMBOL_TOOLS=1 or config `[features] symbol_tools = true`) and under the file-count gate. Use `symbol_find` for definitions."#
    }
}

impl cf_tool_runtime::Tool for SymbolReferencesTool {
    type Args = SymbolReferencesInput;
    type Output = SymbolToolOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new("symbol_references").expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(
            "symbol_references",
            ToolMetadata::description_template(self),
        )
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        ctx: ToolCallContext,
        input: SymbolReferencesInput,
    ) -> Result<SymbolToolOutput, cf_tool_runtime::ToolError> {
        let resources = shared_resources(&ctx)?;
        let Some(backend) = symbol_backend(&resources).await else {
            return Err(cf_tool_runtime::ToolError::custom(
                "symbol_index",
                SYMBOL_TOOLS_ENABLE_HINT.to_string(),
            ));
        };

        let name = input.name.trim();
        let file = input
            .file
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty());
        let requested = input.limit;
        let limit = requested.min(REFERENCES_MAX_LIMIT);
        // Fetch the full candidate set so "… and M more" is truthful.
        let hits = backend
            .references(name, file, REFERENCES_FETCH_CAP)
            .await
            .map_err(backend_error)?;

        Ok(SymbolToolOutput(render_references(
            name, file, &hits, requested, limit,
        )))
    }
}

/// Render reference sites. The approximate tag is ALWAYS the first line.
fn render_references(
    name: &str,
    file: Option<&str>,
    hits: &[SymbolHit],
    requested: usize,
    limit: usize,
) -> String {
    let mut out = format!("{REFERENCES_APPROX_TAG}\n");
    let total = hits.len();
    let total_display = if total >= REFERENCES_FETCH_CAP {
        format!("≥{REFERENCES_FETCH_CAP}")
    } else {
        total.to_string()
    };
    let scope = file.map(|f| format!(" in `{f}`")).unwrap_or_default();
    let shown: Vec<&SymbolHit> = hits.iter().take(limit).collect();

    out.push_str(&format!(
        "symbol_references: `{name}`{scope} — {total_display} reference site(s) (approximate; showing {})\n",
        shown.len()
    ));
    for hit in &shown {
        // Native separators → forward slashes so rows paste into other tools.
        let f = hit.file.replace('\\', "/");
        out.push_str(&format!("  {f}:{}\n", hit.line));
    }
    if shown.is_empty() {
        out.push_str(&format!(
            "No reference sites for `{name}`{scope} in the index — this is NOT proof of absence (approximate name matching). Confirm with rg below.\n"
        ));
    }
    if requested > REFERENCES_MAX_LIMIT {
        out.push_str(&format!(
            "[note: limit clamped {requested} → {REFERENCES_MAX_LIMIT}]\n"
        ));
    }
    if total > shown.len() {
        out.push_str(&format!(
            "… and {} more (raise `limit`, max {REFERENCES_MAX_LIMIT}, or narrow with `file`)\n",
            total - shown.len()
        ));
    }
    // Spec §三.3: one rg follow-up command (the false-negative guard).
    let rg = match file {
        Some(f) => format!("rg -n '{name}' {f}"),
        None => format!("rg -n '{name}'"),
    };
    out.push_str(&format!("[verify with rg: {rg}]\n"));
    out
}

// ---------------------------------------------------------------------------
// symbol_implementations (spec §三.4 — who implements a trait)
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct SymbolImplementationsTool;

impl ToolMetadata for SymbolImplementationsTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Lsp
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        r#"List `impl <Trait> for <Type>` sites for a trait across the workspace.
APPROXIMATE — the code-graph index stores no trait→impl relation, so the backend answers with a name-based textual scan of indexed files (the in-engine equivalent of `rg 'impl .* for'`). The first output line is always tagged `[approximate]`: blanket / macro-generated / fully-qualified impls can be missed, and an empty result is NOT proof the trait is unimplemented. Confirm with the printed `rg` command.
Parameters: `trait` (required trait name, e.g. `LspBackend`), `limit` (default 50, clamped to 200).
The first query triggers a background index build (about 60s cold, about 14s warm); afterwards cached + incrementally updated. Only available when explicitly enabled (env QIDI_SYMBOL_TOOLS=1 or config `[features] symbol_tools = true`) and under the file-count gate."#
    }
}

impl cf_tool_runtime::Tool for SymbolImplementationsTool {
    type Args = SymbolImplementationsInput;
    type Output = SymbolToolOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new("symbol_implementations").expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(
            "symbol_implementations",
            ToolMetadata::description_template(self),
        )
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        ctx: ToolCallContext,
        input: SymbolImplementationsInput,
    ) -> Result<SymbolToolOutput, cf_tool_runtime::ToolError> {
        let resources = shared_resources(&ctx)?;
        let Some(backend) = symbol_backend(&resources).await else {
            return Err(cf_tool_runtime::ToolError::custom(
                "symbol_index",
                SYMBOL_TOOLS_ENABLE_HINT.to_string(),
            ));
        };

        let trait_name = input.trait_name.trim();
        let requested = input.limit;
        let limit = requested.min(IMPLEMENTATIONS_MAX_LIMIT);
        let hits = backend
            .implementations(trait_name, REFERENCES_FETCH_CAP)
            .await
            .map_err(backend_error)?;

        let cwd = crate::types::tool_metadata::resolve_cwd(&ctx, &resources).await?;
        Ok(SymbolToolOutput(render_implementations(
            &cwd, trait_name, &hits, requested, limit,
        )))
    }
}

/// Read the source line behind each hit (grouped per file, one open per file).
/// Unreadable rows render as `<line unreadable>` (stale index / deleted file).
fn read_hit_lines(cwd: &Path, hits: &[&SymbolHit]) -> Vec<Option<String>> {
    let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, hit) in hits.iter().enumerate() {
        by_file.entry(hit.file.as_str()).or_default().push(i);
    }
    let mut out: Vec<Option<String>> = vec![None; hits.len()];
    for (file, idxs) in by_file {
        let wanted: Vec<usize> = idxs.iter().map(|&i| hits[i].line).collect();
        let lines = infer::read_lines_at(&cwd.join(file), &wanted);
        for &i in &idxs {
            if let Some(text) = lines.get(&hits[i].line) {
                out[i] = Some(text.to_string());
            }
        }
    }
    out
}

/// Render the `impl <Trait> for <Type>` list. Approximate tag is always first.
fn render_implementations(
    cwd: &Path,
    trait_name: &str,
    hits: &[SymbolHit],
    requested: usize,
    limit: usize,
) -> String {
    let mut out = format!("{IMPLEMENTATIONS_APPROX_TAG}\n");
    let total = hits.len();
    let total_display = if total >= REFERENCES_FETCH_CAP {
        format!("≥{REFERENCES_FETCH_CAP}")
    } else {
        total.to_string()
    };
    let shown: Vec<&SymbolHit> = hits.iter().take(limit).collect();
    out.push_str(&format!(
        "symbol_implementations: `impl {trait_name} for …` — {total_display} site(s) (approximate; showing {})\n",
        shown.len()
    ));

    let lines = read_hit_lines(cwd, &shown);
    let mut unreadable = 0usize;
    for (i, hit) in shown.iter().enumerate() {
        let f = hit.file.replace('\\', "/");
        match &lines[i] {
            Some(text) => out.push_str(&format!("  {f}:{}  {}\n", hit.line, text.trim())),
            None => {
                unreadable += 1;
                out.push_str(&format!("  {f}:{}  <line unreadable>\n", hit.line));
            }
        }
    }
    if shown.is_empty() {
        out.push_str(&format!(
            "No `impl {trait_name} for …` found by the textual scan — this is NOT proof of absence (blanket/macro/qualified impls are invisible to a name-based scan). Confirm with rg below.\n"
        ));
    }
    if requested > IMPLEMENTATIONS_MAX_LIMIT {
        out.push_str(&format!(
            "[note: limit clamped {requested} → {IMPLEMENTATIONS_MAX_LIMIT}]\n"
        ));
    }
    if total > shown.len() {
        out.push_str(&format!(
            "… and {} more (raise `limit`, max {IMPLEMENTATIONS_MAX_LIMIT})\n",
            total - shown.len()
        ));
    }
    if unreadable > 0 {
        out.push_str(&format!(
            "[note: {unreadable} row(s) could not be read from disk (stale index?)]\n"
        ));
    }
    out.push_str(&format!(
        "[verify with rg: rg -n 'impl .*{trait_name}.* for']\n"
    ));
    out
}

#[cfg(test)]
mod references_impl_tests {
    use super::*;
    use crate::implementations::symbols::{SymbolDef, SymbolIndexStatus, SymbolQueryError};
    use crate::types::resources::{Cwd, Resources};
    use crate::types::tool_metadata::test_ctx;

    /// In-memory backend serving references/implementations — no index, no CLI,
    /// no grok_home cache (spec §五).
    #[derive(Debug)]
    struct RefImplBackend {
        status: SymbolIndexStatus,
        references: Result<Vec<SymbolHit>, SymbolQueryError>,
        implementations: Result<Vec<SymbolHit>, SymbolQueryError>,
        seen_ref_file: std::sync::Mutex<Option<Option<String>>>,
        seen_impl_trait: std::sync::Mutex<Option<String>>,
    }

    impl RefImplBackend {
        fn new(
            status: SymbolIndexStatus,
            references: Result<Vec<SymbolHit>, SymbolQueryError>,
            implementations: Result<Vec<SymbolHit>, SymbolQueryError>,
        ) -> Arc<Self> {
            Arc::new(Self {
                status,
                references,
                implementations,
                seen_ref_file: std::sync::Mutex::new(None),
                seen_impl_trait: std::sync::Mutex::new(None),
            })
        }
    }

    #[async_trait::async_trait]
    impl SymbolBackend for RefImplBackend {
        fn status(&self) -> SymbolIndexStatus {
            self.status
        }
        async fn outline(
            &self,
            _file: &str,
            _limit: usize,
        ) -> Result<Vec<SymbolDef>, SymbolQueryError> {
            Ok(vec![])
        }
        async fn find(
            &self,
            _name: &str,
            _limit: usize,
        ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
            Ok(vec![])
        }
        async fn references(
            &self,
            _name: &str,
            file: Option<&str>,
            _limit: usize,
        ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
            *self.seen_ref_file.lock().unwrap() = Some(file.map(str::to_string));
            self.references
                .as_ref()
                .map(|h| h.clone())
                .map_err(|e| e.clone())
        }
        async fn implementations(
            &self,
            trait_name: &str,
            _limit: usize,
        ) -> Result<Vec<SymbolHit>, SymbolQueryError> {
            *self.seen_impl_trait.lock().unwrap() = Some(trait_name.to_string());
            self.implementations
                .as_ref()
                .map(|h| h.clone())
                .map_err(|e| e.clone())
        }
    }

    fn hit(file: &str, line: usize) -> SymbolHit {
        SymbolHit {
            file: file.to_string(),
            line,
            matched_symbol: None,
        }
    }

    fn ctx(backend: Option<Arc<dyn SymbolBackend>>, cwd: &Path) -> ToolCallContext {
        let mut resources = Resources::new();
        if let Some(backend) = backend {
            resources.insert(backend);
        }
        resources.insert(Cwd(cwd.to_path_buf()));
        test_ctx(resources.into_shared())
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cf-tools-symbolref-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    // ---- symbol_references ----

    #[tokio::test]
    async fn references_first_line_is_the_fixed_approximate_tag() {
        let backend = RefImplBackend::new(
            SymbolIndexStatus::Ready,
            Ok(vec![hit("src/a.rs", 10), hit("src/b.rs", 3)]),
            Ok(vec![]),
        );
        let out = cf_tool_runtime::Tool::run(
            &SymbolReferencesTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolReferencesInput {
                name: "load_servers".into(),
                file: None,
                limit: 50,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert_eq!(text.lines().next().unwrap(), REFERENCES_APPROX_TAG, "{text}");
        assert!(text.contains("src/a.rs:10"), "{text}");
        assert!(text.contains("src/b.rs:3"), "{text}");
        assert!(
            text.contains("[verify with rg: rg -n 'load_servers']"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn references_file_narrowing_reaches_backend_and_rg() {
        let backend =
            RefImplBackend::new(SymbolIndexStatus::Ready, Ok(vec![hit("src/a.rs", 1)]), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolReferencesTool,
            ctx(Some(backend.clone() as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolReferencesInput {
                name: "x".into(),
                file: Some("src/a.rs".into()),
                limit: 50,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            *backend.seen_ref_file.lock().unwrap(),
            Some(Some("src/a.rs".to_string()))
        );
        assert!(
            out.0.contains("[verify with rg: rg -n 'x' src/a.rs]"),
            "{}",
            out.0
        );
    }

    #[tokio::test]
    async fn references_clamps_limit_and_counts_the_rest() {
        let hits: Vec<SymbolHit> = (1..=300).map(|i| hit("src/a.rs", i)).collect();
        let backend = RefImplBackend::new(SymbolIndexStatus::Ready, Ok(hits), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolReferencesTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolReferencesInput {
                name: "x".into(),
                file: None,
                limit: 500,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert!(text.contains("[note: limit clamped 500 → 200]"), "{text}");
        assert_eq!(text.matches("src/a.rs:").count(), 200, "{text}");
        assert!(text.contains("… and 100 more"), "{text}");
    }

    #[tokio::test]
    async fn references_empty_still_tags_approximate_and_is_not_silent() {
        let backend = RefImplBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolReferencesTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolReferencesInput {
                name: "ghost".into(),
                file: None,
                limit: 50,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert_eq!(text.lines().next().unwrap(), REFERENCES_APPROX_TAG, "{text}");
        assert!(text.contains("NOT proof of absence"), "{text}");
        assert!(text.contains("rg -n 'ghost'"), "{text}");
    }

    #[tokio::test]
    async fn references_index_building_degrades_with_hint() {
        let backend = RefImplBackend::new(
            SymbolIndexStatus::Building,
            Err(SymbolQueryError::IndexBuilding),
            Ok(vec![]),
        );
        let err = cf_tool_runtime::Tool::run(
            &SymbolReferencesTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolReferencesInput {
                name: "x".into(),
                file: None,
                limit: 50,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("构建中"), "{err}");
    }

    #[tokio::test]
    async fn references_without_backend_returns_enable_hint() {
        let err = cf_tool_runtime::Tool::run(
            &SymbolReferencesTool,
            ctx(None, Path::new(".")),
            SymbolReferencesInput {
                name: "x".into(),
                file: None,
                limit: 50,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("QIDI_SYMBOL_TOOLS=1"), "{err}");
    }

    // ---- symbol_implementations ----

    #[tokio::test]
    async fn implementations_lists_impl_for_rows_and_tags_approximate() {
        let dir = temp_dir("impl-list");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/lsp.rs"),
            "pub trait LspBackend {}\nimpl LspBackend for LspBackendAdapter {\n    fn x() {}\n}\nimpl LspBackend for Other {\n}\n",
        )
        .unwrap();
        let backend = RefImplBackend::new(
            SymbolIndexStatus::Ready,
            Ok(vec![]),
            Ok(vec![hit("src/lsp.rs", 2), hit("src/lsp.rs", 5)]),
        );
        let out = cf_tool_runtime::Tool::run(
            &SymbolImplementationsTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), &dir),
            SymbolImplementationsInput {
                trait_name: "LspBackend".into(),
                limit: 50,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert_eq!(
            text.lines().next().unwrap(),
            IMPLEMENTATIONS_APPROX_TAG,
            "{text}"
        );
        assert!(
            text.contains("src/lsp.rs:2  impl LspBackend for LspBackendAdapter {"),
            "{text}"
        );
        assert!(text.contains("src/lsp.rs:5  impl LspBackend for Other {"), "{text}");
        assert!(
            text.contains("[verify with rg: rg -n 'impl .*LspBackend.* for']"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn implementations_passes_trait_name_to_backend() {
        let backend = RefImplBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(vec![]));
        let _ = cf_tool_runtime::Tool::run(
            &SymbolImplementationsTool,
            ctx(Some(backend.clone() as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolImplementationsInput {
                trait_name: "Tool".into(),
                limit: 50,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            *backend.seen_impl_trait.lock().unwrap(),
            Some("Tool".to_string())
        );
    }

    #[tokio::test]
    async fn implementations_clamps_limit() {
        let hits: Vec<SymbolHit> = (1..=300).map(|i| hit("src/a.rs", i)).collect();
        let dir = temp_dir("impl-clamp");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/a.rs"),
            (1..=300)
                .map(|i| format!("impl X for Y{i} {{}}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let backend = RefImplBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(hits));
        let out = cf_tool_runtime::Tool::run(
            &SymbolImplementationsTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), &dir),
            SymbolImplementationsInput {
                trait_name: "X".into(),
                limit: 500,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert!(text.contains("[note: limit clamped 500 → 200]"), "{text}");
        assert!(text.contains("… and 100 more"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn implementations_empty_is_not_silent() {
        let backend = RefImplBackend::new(SymbolIndexStatus::Ready, Ok(vec![]), Ok(vec![]));
        let out = cf_tool_runtime::Tool::run(
            &SymbolImplementationsTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolImplementationsInput {
                trait_name: "NoSuchTrait".into(),
                limit: 50,
            },
        )
        .await
        .unwrap();
        let text = out.0;
        assert_eq!(
            text.lines().next().unwrap(),
            IMPLEMENTATIONS_APPROX_TAG,
            "{text}"
        );
        assert!(text.contains("NOT proof of absence"), "{text}");
        assert!(
            text.contains("rg -n 'impl .*NoSuchTrait.* for'"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn implementations_index_building_degrades() {
        let backend = RefImplBackend::new(
            SymbolIndexStatus::NotStarted,
            Ok(vec![]),
            Err(SymbolQueryError::IndexBuilding),
        );
        let err = cf_tool_runtime::Tool::run(
            &SymbolImplementationsTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolImplementationsInput {
                trait_name: "X".into(),
                limit: 50,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("构建中"), "{err}");
    }

    #[tokio::test]
    async fn implementations_unsupported_backend_degrades_with_rg_advice() {
        let backend = RefImplBackend::new(
            SymbolIndexStatus::Ready,
            Ok(vec![]),
            Err(SymbolQueryError::Unsupported("implementations".into())),
        );
        let err = cf_tool_runtime::Tool::run(
            &SymbolImplementationsTool,
            ctx(Some(backend as Arc<dyn SymbolBackend>), Path::new(".")),
            SymbolImplementationsInput {
                trait_name: "X".into(),
                limit: 50,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("rg"), "{err}");
    }
}
