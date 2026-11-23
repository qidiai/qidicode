//! Wire types for the `symbol_outline` / `symbol_find` tools (slice B1).

/// Arguments for `symbol_outline` (spec §三.1).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SymbolOutlineInput {
    /// Workspace-relative path of the file to outline (e.g.
    /// `crates/codegen/cf-tools/src/lib.rs`). Absolute paths that live inside
    /// the workspace are accepted too.
    #[schemars(description = "Workspace-relative path to the file to outline (e.g. `crates/codegen/cf-tools/src/lib.rs`).")]
    pub file: String,
    /// Maximum number of symbol rows to return. Default 200; values above the
    /// 1000 ceiling are clamped (with a note in the output).
    #[schemars(description = "Max symbol rows (default 200, clamped to 1000).")]
    #[serde(default = "default_outline_limit")]
    pub limit: usize,
}

/// Arguments for `symbol_find` (spec §三.2).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SymbolFindInput {
    /// Symbol name to look up (exact name as stored in the graph, e.g.
    /// `LspManager` or `new`).
    #[schemars(description = "Exact symbol name to look up (e.g. `LspManager`, `new`).")]
    pub name: String,
    /// Optional kind filter. Unknown values are a hard error (never clamped).
    /// The kind is inferred from each definition's source line — definitions
    /// whose kind cannot be inferred are excluded when this filter is set.
    #[schemars(
        description = "Optional kind filter: fn/struct/enum/trait/impl/mod/const (hard error on other values)."
    )]
    #[serde(default)]
    pub kind: Option<super::SymbolKindFilter>,
    /// Maximum number of candidate rows to return. Default 20; values above
    /// the 100 ceiling are clamped (with a note in the output).
    #[schemars(description = "Max candidate rows (default 20, clamped to 100).")]
    #[serde(default = "default_find_limit")]
    pub limit: usize,
}

/// Arguments for `symbol_references` (spec §三.3 — approximate, must be tagged).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SymbolReferencesInput {
    /// Symbol name whose reference (call) sites to list.
    #[schemars(description = "Symbol name to find reference/call sites for (e.g. `load_servers`).")]
    pub name: String,
    /// Optional workspace-relative file to narrow results to references that
    /// live inside that file only.
    #[schemars(description = "Optional workspace-relative file to narrow results to references inside it.")]
    #[serde(default)]
    pub file: Option<String>,
    /// Maximum number of reference rows. Default 50; values above the 200
    /// ceiling are clamped (with a note in the output).
    #[schemars(description = "Max reference rows (default 50, clamped to 200).")]
    #[serde(default = "default_references_limit")]
    pub limit: usize,
}

/// Arguments for `symbol_implementations` (spec §三.4 — who implements a trait).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SymbolImplementationsInput {
    /// Trait name to list `impl <Trait> for <Type>` sites for. The wire name is
    /// `trait` (a Rust keyword, so the struct field is spelled `trait_name`).
    #[schemars(description = "Trait name to list implementations for (e.g. `LspBackend`).")]
    #[serde(rename = "trait")]
    pub trait_name: String,
    /// Maximum number of impl rows. Default 50; values above the 200 ceiling
    /// are clamped (with a note in the output).
    #[schemars(description = "Max impl rows (default 50, clamped to 200).")]
    #[serde(default = "default_implementations_limit")]
    pub limit: usize,
}

pub fn default_references_limit() -> usize {
    50
}

pub fn default_implementations_limit() -> usize {
    50
}

pub fn default_outline_limit() -> usize {
    200
}

pub fn default_find_limit() -> usize {
    20
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::implementations::symbols::SymbolKindFilter;

    #[test]
    fn outline_limit_defaults_to_200() {
        let input: SymbolOutlineInput =
            serde_json::from_str(r#"{"file": "src/lib.rs"}"#).unwrap();
        assert_eq!(input.file, "src/lib.rs");
        assert_eq!(input.limit, 200);
    }

    #[test]
    fn find_limit_defaults_to_20_and_kind_is_optional() {
        let input: SymbolFindInput = serde_json::from_str(r#"{"name": "new"}"#).unwrap();
        assert_eq!(input.name, "new");
        assert_eq!(input.limit, 20);
        assert!(input.kind.is_none());
    }

    #[test]
    fn find_kind_accepts_the_spec_enum() {
        for (raw, expected) in [
            ("fn", SymbolKindFilter::Fn),
            ("struct", SymbolKindFilter::Struct),
            ("enum", SymbolKindFilter::Enum),
            ("trait", SymbolKindFilter::Trait),
            ("impl", SymbolKindFilter::Impl),
            ("mod", SymbolKindFilter::Mod),
            ("const", SymbolKindFilter::Const),
        ] {
            let json = format!(r#"{{"name": "x", "kind": "{raw}"}}"#);
            let input: SymbolFindInput = serde_json::from_str(&json).unwrap();
            assert_eq!(input.kind, Some(expected));
        }
    }

    #[test]
    fn find_kind_rejects_unknown_values_as_a_hard_error() {
        // Semantic parameter: NO clamping, NO silent ignore (spec §三.2).
        let err = serde_json::from_str::<SymbolFindInput>(r#"{"name": "x", "kind": "method"}"#)
            .unwrap_err();
        assert!(
            err.to_string().contains("method"),
            "error must name the offending value: {err}"
        );
    }

    #[test]
    fn find_limit_above_ceiling_is_visible_to_the_tool_for_clamping() {
        let input: SymbolFindInput =
            serde_json::from_str(r#"{"name": "x", "limit": 5000}"#).unwrap();
        assert_eq!(input.limit, 5000, "tool layer clamps and notes, not serde");
    }
}
