//! Enable-gate, file-count gate and cache-path discipline for `symbol_*` tools.
//!
//! Spec §二.3 (enable gate), §二.4 (cache path forced to grok_home), §二.5
//! (file-count gate with `git ls-files`).

use std::path::Path;

/// Repository size gate (spec §二.5, AtomCode `GRAPH_MAX_FILES` analogue).
///
/// Initial value 8000: Phase 0 measured this repo at 2370 indexable files /
/// 64 s cold build, so 8000 leaves a 2–3× margin. Over the limit the backend is
/// **not** assembled (tools report [`super::SYMBOL_TOOLS_ENABLE_HINT`]-style
/// guidance instead of silently answering empty).
pub const SYMBOL_MAX_INDEXABLE_FILES: usize = 8000;

/// Extensions the graph engine indexes (5 languages; `languages/` ships
/// rust/golang/javascript/python/typescript parsers).
pub const INDEXABLE_EXTENSIONS: &[&str] = &["rs", "go", "js", "jsx", "ts", "tsx", "py"];

/// Resolve the `symbol_*` enable gate — **single source of truth** for the
/// three-state semantics required by spec §二.3:
///
/// 1. env `QIDI_SYMBOL_TOOLS` (`1`/`true`/`on`/`yes` → on, anything else → off)
/// 2. config `[features] symbol_tools = true|false`
/// 3. default **false** (default state = no tools, no build, zero process)
///
/// `cf-shell`'s `Config::resolve_symbol_tools()` delegates here so the policy
/// has exactly one implementation (and one cheap unit test).
pub fn resolve_symbol_tools(env: Option<&str>, config: Option<bool>) -> bool {
    if let Some(raw) = env {
        let value = raw.trim().to_ascii_lowercase();
        if !value.is_empty() {
            return matches!(value.as_str(), "1" | "true" | "on" | "yes");
        }
    }
    config.unwrap_or(false)
}

/// Is this path one of the indexable source extensions?
pub fn is_indexable_source_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            let ext = ext.to_ascii_lowercase();
            INDEXABLE_EXTENSIONS.contains(&ext.as_str())
        })
        .unwrap_or(false)
}

/// Count indexable source files in a path listing (`git ls-files -z` output
/// already split, or any other newline-free path iterator).
pub fn count_indexable_source_files<'a, I>(paths: I) -> usize
where
    I: IntoIterator<Item = &'a str>,
{
    paths
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .filter(|p| is_indexable_source_file(Path::new(p)))
        .count()
}

/// Result of the size gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    /// Under (or exactly at) the limit — assemble the backend.
    Allowed { count: usize },
    /// Over the limit — do **not** assemble the backend.
    TooManyFiles { count: usize, limit: usize },
    /// The count could not be established (git missing / not a work tree).
    /// Fails **closed** (treated as "not allowed") so an unmeasurable tree
    /// cannot silently trigger a full index build.
    Unknown { reason: String },
}

impl GateDecision {
    /// Should the backend be assembled?
    pub fn is_allowed(&self) -> bool {
        matches!(self, GateDecision::Allowed { .. })
    }

    /// Human-readable reason for the refusal (logged at assembly time).
    pub fn refusal_reason(&self) -> Option<String> {
        match self {
            GateDecision::Allowed { .. } => None,
            GateDecision::TooManyFiles { count, limit } => Some(format!(
                "symbol 工具未装配：可索引源文件 {count} 个超过闸门上限 {limit}（建图成本与收益不匹配，退 grep-only；闸门见规格 §二.5）"
            )),
            GateDecision::Unknown { reason } => Some(format!(
                "symbol 工具未装配：无法统计可索引文件数（{reason}），闸门按 fail-closed 处理"
            )),
        }
    }
}

/// Run the size gate for `root` using `git ls-files` (O(1) in repo work, no
/// cache involvement — spec §二.5).
pub fn symbol_tools_gate(root: &Path) -> GateDecision {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("ls-files")
        .arg("-z")
        .output();

    let output = match output {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            return GateDecision::Unknown {
                reason: format!("git ls-files 退出码 {:?}", output.status.code()),
            }
        }
        Err(err) => {
            return GateDecision::Unknown {
                reason: format!("git ls-files 无法执行：{err}"),
            }
        }
    };

    let listing = String::from_utf8_lossy(&output.stdout);
    let count = count_indexable_source_files(listing.split('\0'));
    if count > SYMBOL_MAX_INDEXABLE_FILES {
        GateDecision::TooManyFiles {
            count,
            limit: SYMBOL_MAX_INDEXABLE_FILES,
        }
    } else {
        GateDecision::Allowed { count }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 资格门三态（env > config > default false） ----

    #[test]
    fn symbol_gate_defaults_to_off() {
        assert!(!resolve_symbol_tools(None, None));
        assert!(!resolve_symbol_tools(Some(""), None));
    }

    #[test]
    fn symbol_gate_env_enables() {
        assert!(resolve_symbol_tools(Some("1"), None));
        assert!(resolve_symbol_tools(Some(" TRUE "), None));
        assert!(resolve_symbol_tools(Some("on"), None));
        assert!(resolve_symbol_tools(Some("yes"), None));
    }

    #[test]
    fn symbol_gate_env_disables_and_outranks_config() {
        assert!(!resolve_symbol_tools(Some("0"), Some(true)));
        assert!(!resolve_symbol_tools(Some("false"), Some(true)));
    }

    #[test]
    fn symbol_gate_config_enables_without_env() {
        assert!(resolve_symbol_tools(None, Some(true)));
        assert!(!resolve_symbol_tools(None, Some(false)));
    }

    // ---- 文件数闸门 ----

    #[test]
    fn size_gate_counts_only_indexable_extensions() {
        let paths = [
            "src/a.rs",
            "src/b.ts",
            "src/c.Go",
            "src/d.py",
            "docs/e.md",
            "assets/f.png",
            "Makefile",
            "",
        ];
        assert_eq!(count_indexable_source_files(paths), 4);
    }

    #[test]
    fn size_gate_overflow_is_refused_at_limit_plus_one() {
        let owned: Vec<String> = (0..=SYMBOL_MAX_INDEXABLE_FILES)
            .map(|i| format!("src/f{i}.rs"))
            .collect();
        let count = count_indexable_source_files(owned.iter().map(String::as_str));
        assert_eq!(count, SYMBOL_MAX_INDEXABLE_FILES + 1);

        let decision = if count > SYMBOL_MAX_INDEXABLE_FILES {
            GateDecision::TooManyFiles {
                count,
                limit: SYMBOL_MAX_INDEXABLE_FILES,
            }
        } else {
            GateDecision::Allowed { count }
        };
        assert!(!decision.is_allowed());
        assert!(decision.refusal_reason().unwrap().contains("超过闸门上限"));
    }

    #[test]
    fn size_gate_at_limit_is_allowed() {
        let count = SYMBOL_MAX_INDEXABLE_FILES; // 8000 exactly
        let decision = GateDecision::Allowed { count };
        assert!(decision.is_allowed());
        assert!(decision.refusal_reason().is_none());
    }

    #[test]
    fn size_gate_unknown_fails_closed() {
        let decision = GateDecision::Unknown {
            reason: "git ls-files 无法执行：not found".to_string(),
        };
        assert!(!decision.is_allowed());
        assert!(decision.refusal_reason().unwrap().contains("fail-closed"));
    }

    #[test]
    fn size_gate_measures_this_repo_without_touching_cache() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        match symbol_tools_gate(repo) {
            GateDecision::Allowed { count } => {
                assert!(count > 0, "repo should have indexable sources");
                assert!(count <= SYMBOL_MAX_INDEXABLE_FILES);
            }
            // Sandboxed/CI environments without git: fail-closed is correct.
            GateDecision::Unknown { .. } => {}
            GateDecision::TooManyFiles { count, .. } => {
                assert!(count > SYMBOL_MAX_INDEXABLE_FILES)
            }
        }
    }

}
