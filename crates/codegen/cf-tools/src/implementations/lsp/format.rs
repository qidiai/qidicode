//! Formatting helpers for LSP results.

use async_lsp::lsp_types::{self, Location, SymbolInformation, Url};

use super::CallDirection;

pub fn markup_string_to_text(ms: lsp_types::MarkedString) -> String {
    match ms {
        lsp_types::MarkedString::String(s) => s,
        lsp_types::MarkedString::LanguageString(ls) => {
            format!("```{}\n{}\n```", ls.language, ls.value)
        }
    }
}

pub fn flatten_document_symbols(
    symbols: &[lsp_types::DocumentSymbol],
    uri: &Url,
    out: &mut Vec<SymbolInformation>,
) {
    for sym in symbols {
        #[allow(deprecated)] // container_name is deprecated but still the LSP way
        out.push(SymbolInformation {
            name: sym.name.clone(),
            kind: sym.kind,
            tags: sym.tags.clone(),
            deprecated: sym.deprecated,
            location: Location {
                uri: uri.clone(),
                range: sym.range,
            },
            container_name: None,
        });
        if let Some(ref children) = sym.children {
            flatten_document_symbols(children, uri, out);
        }
    }
}

pub fn format_locations_labeled(label: &str, locations: &[Location]) -> String {
    if locations.is_empty() {
        return "No results found.".to_string();
    }
    let paths: Vec<_> = locations
        .iter()
        .map(|loc| {
            let path = loc.uri.path();
            let line = loc.range.start.line + 1;
            let col = loc.range.start.character + 1;
            format!("  {path}:{line}:{col}")
        })
        .collect();
    format!(
        "{label} ({} location{}):\n{}",
        paths.len(),
        if paths.len() == 1 { "" } else { "s" },
        paths.join("\n")
    )
}

/// Maximum number of workspace symbols rendered into one tool result.
///
/// `workspaceSymbol` answers a fuzzy query with everything it can match; an
/// unbounded list dumps thousands of lines into the context window. Document
/// symbols are not capped — one file's symbol list is bounded by definition.
pub const WORKSPACE_SYMBOL_LIMIT: usize = 100;

pub fn format_symbols(symbols: &[SymbolInformation]) -> String {
    if symbols.is_empty() {
        return "No symbols found.".to_string();
    }
    symbols
        .iter()
        .map(|sym| {
            let path = sym.location.uri.path();
            let line = sym.location.range.start.line + 1;
            format!("{:?} {} ({}:{})", sym.kind, sym.name, path, line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Like [`format_symbols`], but renders at most `limit` symbols and appends a
/// hint telling the model how many results were dropped.
pub fn format_symbols_capped(symbols: &[SymbolInformation], limit: usize) -> String {
    if symbols.is_empty() {
        return "No symbols found.".to_string();
    }
    let shown = &symbols[..symbols.len().min(limit)];
    let mut out = format_symbols(shown);
    if symbols.len() > limit {
        out.push_str(&format!(
            "\n… and {} more results (refine your query)",
            symbols.len() - limit
        ));
    }
    out
}

// ── prepareRename ───────────────────────────────────────────────────────

/// Renders the 4 possible `textDocument/prepareRename` answers.
///
/// `None` means "this position is not renameable" — the LSP spec answers
/// `null` for that, which must stay visible instead of collapsing into an
/// empty string.
pub fn format_prepare_rename(
    path: &str,
    response: Option<&lsp_types::PrepareRenameResponse>,
) -> String {
    let Some(response) = response else {
        return format!(
            "该符号不可重命名：服务器在 {path} 处返回 null（位置不是标识符，或服务器不支持 prepareRename）。"
        );
    };
    match response {
        lsp_types::PrepareRenameResponse::Range(range) => {
            format!("可重命名：范围 {}", range_span(path, range))
        }
        lsp_types::PrepareRenameResponse::RangeWithPlaceholder { range, placeholder } => format!(
            "可重命名：范围 {}，默认新名占位符 `{placeholder}`",
            range_span(path, range)
        ),
        lsp_types::PrepareRenameResponse::DefaultBehavior { default_behavior } => format!(
            "可重命名：服务器返回默认行为（按语言语法选取标识符），defaultBehavior={default_behavior}。"
        ),
    }
}

/// `path:line:col-line:col` (1-based), as used by every formatter here.
fn range_span(path: &str, range: &lsp_types::Range) -> String {
    format!(
        "{path}:{}:{}-{}:{}",
        range.start.line + 1,
        range.start.character + 1,
        range.end.line + 1,
        range.end.character + 1
    )
}

// ── callHierarchy ───────────────────────────────────────────────────────

/// Hard bounds for call-hierarchy traversal.
///
/// A call graph is cyclic and unbounded: recursion, mutual recursion and
/// hubs (loggers, allocators) explode without caps. Depth keeps the tree
/// readable, the node cap keeps the tool result inside one context window,
/// and the request cap bounds wall-clock time (one LSP round-trip per node).
pub const CALL_HIERARCHY_MAX_DEPTH: usize = 3;
pub const CALL_HIERARCHY_MAX_NODES: usize = 200;
pub const CALL_HIERARCHY_MAX_REQUESTS: usize = 50;

/// One resolved call-hierarchy node plus its (already deduplicated) children.
#[derive(Debug, Clone)]
pub struct CallTreeNode {
    pub item: lsp_types::CallHierarchyItem,
    /// Ranges *inside the parent* where the call happens (`fromRanges`).
    pub call_sites: Vec<lsp_types::Range>,
    pub children: Vec<CallTreeNode>,
}

fn item_location(item: &lsp_types::CallHierarchyItem) -> String {
    let path = super::uri_to_display_path(item.uri.as_str());
    format!(
        "{path}:{}:{}",
        item.selection_range.start.line + 1,
        item.selection_range.start.character + 1
    )
}

/// Renders the call tree rooted at `root`.
///
/// The direction is printed in the header so a reader never has to guess
/// whether the listed symbols call the root or are called by it.
pub fn format_call_hierarchy(
    direction: CallDirection,
    root: &lsp_types::CallHierarchyItem,
    children: &[CallTreeNode],
    truncated: bool,
) -> String {
    let dir = direction.label();
    let mut out = format!(
        "Call hierarchy ({dir}) — root: `{}` ({:?}) at {}",
        root.name,
        root.kind,
        item_location(root)
    );
    if children.is_empty() {
        out.push_str(&format!(
            "\n没有找到 {dir} 调用：`{}` at {} 没有可解析的 {dir} 调用。",
            root.name,
            item_location(root)
        ));
        return out;
    }
    let mut lines = Vec::new();
    render_call_nodes(children, root, 1, &mut lines);
    out.push('\n');
    out.push_str(&lines.join("\n"));
    if truncated {
        out.push_str(&format!(
            "\n… 结果已截断（上限：深度 {CALL_HIERARCHY_MAX_DEPTH} 层 / {CALL_HIERARCHY_MAX_NODES} 个节点 / {CALL_HIERARCHY_MAX_REQUESTS} 次请求）：更深的调用未展开，用更精确的位置或单个函数重新查询。"
        ));
    }
    out
}

/// "No call-hierarchy root here" — the position is not a callable symbol.
pub fn format_call_hierarchy_no_root(direction: CallDirection, location: &str) -> String {
    let dir = direction.label();
    format!(
        "没有找到 {dir} 调用：{location} 处没有 call hierarchy 根节点（该位置可能不是可调用符号，或服务器不支持 callHierarchy）。"
    )
}

fn render_call_nodes(
    nodes: &[CallTreeNode],
    parent: &lsp_types::CallHierarchyItem,
    depth: usize,
    out: &mut Vec<String>,
) {
    let indent = "  ".repeat(depth);
    let parent_path = super::uri_to_display_path(parent.uri.as_str());
    for node in nodes {
        out.push(format!(
            "{indent}{} ({:?}) at {}",
            node.item.name,
            node.item.kind,
            item_location(&node.item)
        ));
        for range in &node.call_sites {
            out.push(format!(
                "{indent}  call site: {}",
                range_span(&parent_path, range)
            ));
        }
        render_call_nodes(&node.children, &node.item, depth + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use async_lsp::lsp_types::{
        CallHierarchyItem, Position, PrepareRenameResponse, Range, SymbolKind, Url,
    };

    use super::*;

    fn range(sl: u32, sc: u32, el: u32, ec: u32) -> Range {
        Range {
            start: Position {
                line: sl,
                character: sc,
            },
            end: Position {
                line: el,
                character: ec,
            },
        }
    }

    fn item(name: &str, line: u32) -> CallHierarchyItem {
        CallHierarchyItem {
            name: name.to_string(),
            kind: SymbolKind::FUNCTION,
            tags: None,
            detail: None,
            uri: Url::parse("file:///w/app.py").unwrap(),
            range: range(line, 0, line + 2, 0),
            selection_range: range(line, 4, line, 10),
            data: None,
        }
    }

    // ── prepareRename: all four protocol answers ──

    #[test]
    fn prepare_rename_range() {
        let out = format_prepare_rename(
            "/w/app.py",
            Some(&PrepareRenameResponse::Range(range(1, 2, 1, 9))),
        );
        assert!(out.contains("可重命名"), "{out}");
        assert!(out.contains("/w/app.py:2:3-2:10"), "{out}");
    }

    #[test]
    fn prepare_rename_range_with_placeholder() {
        let out = format_prepare_rename(
            "/w/app.py",
            Some(&PrepareRenameResponse::RangeWithPlaceholder {
                range: range(3, 4, 3, 11),
                placeholder: "balance".into(),
            }),
        );
        assert!(out.contains("可重命名"), "{out}");
        assert!(out.contains("/w/app.py:4:5-4:12"), "{out}");
        assert!(out.contains("`balance`"), "{out}");
    }

    #[test]
    fn prepare_rename_default_behavior() {
        let out = format_prepare_rename(
            "/w/app.py",
            Some(&PrepareRenameResponse::DefaultBehavior {
                default_behavior: true,
            }),
        );
        assert!(out.contains("可重命名"), "{out}");
        assert!(out.contains("默认行为"), "{out}");
        assert!(out.contains("defaultBehavior=true"), "{out}");
    }

    #[test]
    fn prepare_rename_none_is_not_renameable() {
        let out = format_prepare_rename("/w/app.py", None);
        assert!(out.contains("不可重命名"), "{out}");
        assert!(out.contains("/w/app.py"), "{out}");
    }

    // ── callHierarchy ──

    #[test]
    fn call_hierarchy_formats_direction_root_indent_and_call_sites() {
        let root = item("balance", 10);
        let child = CallTreeNode {
            item: item("deposit", 20),
            call_sites: vec![range(21, 4, 21, 11)],
            children: vec![CallTreeNode {
                item: item("handler", 30),
                call_sites: vec![range(31, 8, 31, 15), range(33, 8, 33, 15)],
                children: vec![],
            }],
        };
        let out = format_call_hierarchy(CallDirection::Incoming, &root, &[child], false);
        let lines: Vec<&str> = out.lines().collect();

        assert!(lines[0].contains("Call hierarchy (incoming)"), "{out}");
        assert!(lines[0].contains("`balance` (Function)"), "{out}");
        assert!(lines[1].starts_with("  deposit (Function)"), "{out}");
        assert!(
            lines[2].starts_with("    call site: ") && lines[2].contains(":22:5"),
            "{out}"
        );
        assert!(lines[3].starts_with("    handler (Function)"), "{out}");
        assert!(lines[4].starts_with("      call site: "), "{out}");
        assert!(lines[5].starts_with("      call site: "), "{out}");
        assert!(!out.contains("截断"), "{out}");
    }

    #[test]
    fn call_hierarchy_outgoing_uses_its_own_label() {
        let root = item("main", 1);
        let child = CallTreeNode {
            item: item("helper", 5),
            call_sites: vec![range(2, 2, 2, 8)],
            children: vec![],
        };
        let out = format_call_hierarchy(CallDirection::Outgoing, &root, &[child], false);
        assert!(out.contains("Call hierarchy (outgoing)"), "{out}");
        assert!(out.contains("helper (Function)"), "{out}");
    }

    #[test]
    fn call_hierarchy_empty_result_is_explicit() {
        let root = item("orphan", 7);
        for (direction, phrase) in [
            (CallDirection::Incoming, "没有找到 incoming 调用"),
            (CallDirection::Outgoing, "没有找到 outgoing 调用"),
        ] {
            let out = format_call_hierarchy(direction, &root, &[], false);
            assert!(out.contains(phrase), "{out}");
            assert!(out.contains("`orphan`"), "{out}");
        }
    }

    #[test]
    fn call_hierarchy_truncation_is_announced() {
        let root = item("hub", 0);
        let child = CallTreeNode {
            item: item("callee", 4),
            call_sites: vec![range(1, 0, 1, 5)],
            children: vec![],
        };
        let out = format_call_hierarchy(CallDirection::Outgoing, &root, &[child], true);
        assert!(out.contains("结果已截断"), "{out}");
        assert!(out.contains(&CALL_HIERARCHY_MAX_DEPTH.to_string()), "{out}");
    }

    #[test]
    fn call_hierarchy_no_root_is_explicit() {
        let out = format_call_hierarchy_no_root(CallDirection::Incoming, "/w/app.py:3:1");
        assert!(out.contains("没有找到 incoming 调用"), "{out}");
        assert!(out.contains("/w/app.py:3:1"), "{out}");
    }
}
