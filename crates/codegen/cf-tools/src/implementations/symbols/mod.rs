//! Symbol graph backend for the `symbol_*` model tools (Phase 1, slice A).
//!
//! Spec: `docs/fix-plans/2026-11-22-codebase-graph-phase1-spec.md`.
//!
//! Architecture decisions that are **hard constraints** (§二 of the spec):
//!
//! 1. (§二.1) The backend is **in-process** — it wraps the
//!    `cf_codebase_graph::IndexManager` actor handle. The tool runtime path must
//!    **never** spawn the `code-graph` CLI (1.4 s/query, no incrementality).
//! 2. (§二.3) Nothing is spawned or indexed until the caller explicitly enables
//!    the tools (`QIDI_SYMBOL_TOOLS=1` / `[features] symbol_tools = true`) *and*
//!    the file-count gate in [`gate`] passes. Default state: no backend, no
//!    thread, no index.
//! 3. (§二.4) Cache path is forced to the grok_home location. The concrete
//!    `IndexManager`-backed implementation lives in
//!    `cf-workspace::symbol_backend::GraphSymbolBackend` (that crate owns
//!    `file_system::codebase_index::get_index_cache_path`); cf-tools only
//!    declares the surface so this crate stays free of the graph engine.
//!    **Never** use `IndexManagerConfig::default()`
//!    cache semantics (`cache.rs` defaults to `<repo root>/.goto_index.bin`) —
//!    that drops a stray file in the repository root (AGENTS.md §1 violation)
//!    and creates a mis-commit surface. Phase 0 hit exactly this trap.
//! 4. (§二.1 + §四.3) First query starts the background build and returns
//!    [`SymbolQueryError::IndexBuilding`] instead of blocking (cold build ≈ 60 s,
//!    warm ≈ 14 s per Phase 0). Queries never block on the build.
//! 5. (§四.1) Queries check per-file staleness first (`mtime`/`size` via the
//!    snapshot) and push a single-file `Modified` event so the actor reindexes
//!    just that file (ms-level increment).

pub mod gate;
pub mod infer;
pub mod types;

pub use gate::{
    count_indexable_source_files, resolve_symbol_tools, symbol_tools_gate, GateDecision,
    SYMBOL_MAX_INDEXABLE_FILES,
};
pub use types::{
    SymbolFindInput, SymbolImplementationsInput, SymbolOutlineInput, SymbolReferencesInput,
};

use std::fmt;

/// Status of the backing index, probed **without blocking** on the build.
///
/// Slice B tools turn `NotStarted` into "first query starts the build" and
/// `Building` / `Ready` into the degrade-or-answer branches (§四.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolIndexStatus {
    /// No index actor has been spawned yet (nothing was built — the default
    /// state of a session that never queried).
    NotStarted,
    /// The actor is loading a cached index or building a fresh one.
    Building,
    /// The index answered a probe and queries are being served.
    Ready,
}

/// Kind of a symbol definition.
///
/// `ScopeGraphIndex` stores definitions as `(name, range)` only — there is no
/// kind metadata in the graph. Slice B1 therefore **infers** the kind from the
/// definition's source line (see [`infer::derive_kind_from_line`]): the value is
/// a real reading of the file, never fabricated. When the line text does not
/// start with a recognisable definition keyword the kind stays `Unknown` and
/// the tool renders it as `kind=?` (spec §三: 不许虚构 kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Fn,
    Struct,
    Enum,
    Trait,
    Impl,
    Mod,
    Const,
    Static,
    Type,
    Macro,
    Field,
    /// Not inferable from the source line (or not read).
    Unknown,
}

impl SymbolKind {
    /// Wire name used by the tool layer (`fn`, `struct`, …, `unknown`).
    pub fn as_str(&self) -> &'static str {
        match self {
            SymbolKind::Fn => "fn",
            SymbolKind::Struct => "struct",
            SymbolKind::Enum => "enum",
            SymbolKind::Trait => "trait",
            SymbolKind::Impl => "impl",
            SymbolKind::Mod => "mod",
            SymbolKind::Const => "const",
            SymbolKind::Static => "static",
            SymbolKind::Type => "type",
            SymbolKind::Macro => "macro",
            SymbolKind::Field => "field",
            SymbolKind::Unknown => "unknown",
        }
    }

    /// Short display token for skeleton tables: `?` when not inferable.
    pub fn token(&self) -> &'static str {
        match self {
            SymbolKind::Unknown => "?",
            other => other.as_str(),
        }
    }
}

/// `kind=` filter for `symbol_find` (spec §三.2).
///
/// Semantic parameter: an unknown value is a **hard error** (serde rejects the
/// enum variant) — never silently clamped/ignored. Because the graph index
/// stores no kind metadata, the filter matches the **inferred** kind
/// ([`infer::derive_kind_from_line`]); definitions whose kind cannot be
/// inferred are excluded when a filter is active, and the tool says so.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKindFilter {
    Fn,
    Struct,
    Enum,
    Trait,
    Impl,
    Mod,
    Const,
}

impl SymbolKindFilter {
    /// Wire name (JSON value) of this filter.
    pub fn as_str(&self) -> &'static str {
        match self {
            SymbolKindFilter::Fn => "fn",
            SymbolKindFilter::Struct => "struct",
            SymbolKindFilter::Enum => "enum",
            SymbolKindFilter::Trait => "trait",
            SymbolKindFilter::Impl => "impl",
            SymbolKindFilter::Mod => "mod",
            SymbolKindFilter::Const => "const",
        }
    }

    /// The [`SymbolKind`] this filter selects.
    pub fn as_symbol_kind(&self) -> SymbolKind {
        match self {
            SymbolKindFilter::Fn => SymbolKind::Fn,
            SymbolKindFilter::Struct => SymbolKind::Struct,
            SymbolKindFilter::Enum => SymbolKind::Enum,
            SymbolKindFilter::Trait => SymbolKind::Trait,
            SymbolKindFilter::Impl => SymbolKind::Impl,
            SymbolKindFilter::Mod => SymbolKind::Mod,
            SymbolKindFilter::Const => SymbolKind::Const,
        }
    }
}

/// One definition inside a single file (`symbol_outline` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolDef {
    /// Symbol name as stored in the graph.
    pub name: String,
    /// Kind of definition — **inferred** from the definition's source line
    /// (see [`SymbolKind`]); `Unknown` renders as `kind=?`.
    pub kind: SymbolKind,
    /// 1-indexed line of the definition start.
    pub line: usize,
    /// 1-indexed line of the definition end, when known.
    pub end_line: Option<usize>,
    /// Enclosing `impl`/`trait`/`mod` block label when the definition is
    /// nested in one, else the file stem (spec §三.1 `[container]` column).
    pub container: Option<String>,
}

/// One location hit (`symbol_find` / `symbol_references` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolHit {
    /// Path as recorded in the index (relative to the index root).
    pub file: String,
    /// 1-indexed line number.
    pub line: usize,
    /// Matched symbol name when the graph resolved an alias.
    pub matched_symbol: Option<String>,
}

/// Query failure. Every variant carries a corrective direction (§四.3: the
/// degrade path must never hand the model an empty result without a next step).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolQueryError {
    /// The index is not ready yet — the caller should answer with the
    /// "building" degrade message and suggest `grep` / `read_file` meanwhile.
    IndexBuilding,
    /// The file is not present in the index (wrong path, ignored file, or
    /// unsupported language).
    FileNotIndexed(String),
    /// The query form is not implementable on the current engine.
    Unsupported(String),
    /// Transport/actor failure.
    Backend(String),
}

impl SymbolQueryError {
    /// Degrade text handed to the model: always states the next action.
    pub fn hint(&self) -> String {
        match self {
            SymbolQueryError::IndexBuilding => format!(
                "symbol 索引构建中（首次约 60s，热缓存约 15s）。请先用 `grep -n '^pub.*fn\\|struct ' <file>` 或 read_file 行范围，稍后重试。{}",
                SYMBOL_TOOLS_ENABLE_HINT
            ),
            SymbolQueryError::FileNotIndexed(file) => format!(
                "文件 `{file}` 不在符号索引中：确认路径是 workspace 相对路径、且未被 .gitignore 忽略（索引遵循 gitignore），或该语言不在 5 种支持语言内（rust/go/js/ts/python）。可先用 list_dir/grep 确认文件存在。"
            ),
            SymbolQueryError::Unsupported(what) => {
                format!("{what} 暂不可用：改用 `rg -n '<pattern>'` 兜底并注明依据。")
            }
            SymbolQueryError::Backend(detail) => format!(
                "符号索引后端不可用（{detail}）：改用 `rg -n '<pattern>'` 兜底；连续 3 次失败不要重试放大（§四.4）。"
            ),
        }
    }
}

impl fmt::Display for SymbolQueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SymbolQueryError::IndexBuilding => write!(f, "symbol index is still building"),
            SymbolQueryError::FileNotIndexed(p) => write!(f, "file not indexed: {p}"),
            SymbolQueryError::Unsupported(what) => write!(f, "unsupported query: {what}"),
            SymbolQueryError::Backend(detail) => write!(f, "symbol backend unavailable: {detail}"),
        }
    }
}

impl std::error::Error for SymbolQueryError {}

/// Shown when the tools exist but no backend was injected (gate off / gate
/// exceeded). Slice B tools return this verbatim so "no symbol tools" is never
/// a silent empty answer.
pub const SYMBOL_TOOLS_ENABLE_HINT: &str =
    "symbol 工具未启用：设置环境变量 QIDI_SYMBOL_TOOLS=1 或 config.toml 的 `[features] symbol_tools = true` 后重启会话（默认关闭——默认态不建图、零进程零内存）。";

/// Tool-facing query surface backed by the code graph.
///
/// Implementations are injected through
/// `cf_tools::registry::types::ToolContext::symbols` (mirroring `lsp`), so the
/// tool layer never depends on `cf-codebase-graph` directly.
///
/// All methods are async for the tool runtime's benefit; the graph-backed
/// implementation answers from in-process channel queries (never a subprocess).
#[async_trait::async_trait]
pub trait SymbolBackend: Send + Sync + fmt::Debug {
    /// Non-blocking readiness probe (`NotStarted` / `Building` / `Ready`).
    fn status(&self) -> SymbolIndexStatus;

    /// Symbol skeleton of a single file — the ~300-token replacement for a
    /// 25K whole-file read.
    async fn outline(&self, file: &str, limit: usize) -> Result<Vec<SymbolDef>, SymbolQueryError>;

    /// Name → definitions (all candidates; duplicates are expected data, not
    /// an error — 558 defs named `new` in this repo).
    async fn find(&self, name: &str, limit: usize) -> Result<Vec<SymbolHit>, SymbolQueryError>;

    /// Name → approximate reference sites (name-based matching; callers must
    /// annotate `[approximate]`).
    async fn references(
        &self,
        name: &str,
        file: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError>;

    /// `impl <Trait> for <Type>` listing.
    async fn implementations(
        &self,
        trait_name: &str,
        limit: usize,
    ) -> Result<Vec<SymbolHit>, SymbolQueryError>;
}
