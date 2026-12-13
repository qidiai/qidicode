//! Kind / container inference from source lines (slice B1).
//!
//! The graph index stores definitions as `(name, range)` only — **no kind
//! metadata** (verified in slice A: `ScopeGraphIndex::get_definitions` yields
//! `(String, Range)`). Rather than fabricate kinds, slice B1 reads the
//! definition's own source line and infers the kind from its leading keyword.
//! That is a real reading of the file, and it is the only source of truth the
//! index can offer today. When the line does not start with a recognisable
//! definition keyword the caller must render `kind=?` — never guess.

use std::collections::HashMap;
use std::path::Path;

use super::SymbolKind;

/// Largest source line we are willing to read into an output row.
const MAX_SIGNATURE_CHARS: usize = 110;

/// Skip files larger than this when annotating rows (defensive: a stale index
/// entry pointing at a generated blob must not balloon memory).
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Strip Rust visibility / modifier prefixes so the definition keyword is
/// first: `pub`, `pub(crate)`, `async`, `unsafe`, `extern`, `default`, and the
/// JS/TS `export` forms.
fn strip_modifiers(mut rest: &str) -> &str {
    loop {
        if let Some(r) = rest.strip_prefix("pub ") {
            rest = r.trim_start();
            continue;
        }
        if rest.starts_with("pub(") {
            if let Some(close) = rest.find(')') {
                rest = rest[close + 1..].trim_start();
                continue;
            }
        }
        let mut stripped = false;
        for modifier in [
            "async ",
            "unsafe ",
            "extern ",
            "default ",
            "export default ",
            "export ",
        ] {
            if let Some(r) = rest.strip_prefix(modifier) {
                rest = r.trim_start();
                stripped = true;
                break;
            }
        }
        if !stripped {
            return rest;
        }
    }
}

/// Does `text` start with `keyword` followed by a word boundary?
fn starts_keyword(text: &str, keyword: &str) -> bool {
    text.strip_prefix(keyword)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with([' ', '<', '{', '(']))
}

/// Infer the definition kind from a definition's source line.
///
/// Covers the 5 indexed languages (rust / go / js / ts / python) at a coarse
/// level; anything unrecognised returns [`SymbolKind::Unknown`].
pub fn derive_kind_from_line(line: &str) -> SymbolKind {
    let text = strip_modifiers(line.trim());

    // `const fn` / `const unsafe fn` are functions; a bare `const`/`static`
    // is a value binding.
    if starts_keyword(text, "const") {
        let after = text["const".len()..].trim_start();
        return if after.starts_with("fn ") || after.starts_with("unsafe ") {
            SymbolKind::Fn
        } else {
            SymbolKind::Const
        };
    }

    if starts_keyword(text, "impl") {
        return SymbolKind::Impl;
    }
    for (keyword, kind) in [
        ("trait", SymbolKind::Trait),
        ("struct", SymbolKind::Struct),
        ("enum", SymbolKind::Enum),
        ("union", SymbolKind::Struct),
        ("mod", SymbolKind::Mod),
        ("fn", SymbolKind::Fn),
        ("static", SymbolKind::Static),
        ("type", SymbolKind::Type),
        ("function", SymbolKind::Fn),
        ("class", SymbolKind::Struct),
        ("interface", SymbolKind::Trait),
        ("func", SymbolKind::Fn),
        ("def", SymbolKind::Fn),
        ("macro_rules!", SymbolKind::Macro),
        ("let", SymbolKind::Const),
        ("var", SymbolKind::Const),
    ] {
        if starts_keyword(text, keyword) {
            return kind;
        }
    }
    SymbolKind::Unknown
}

/// Container label for a definition line that *opens* a nesting block
/// (`impl …`, `trait …`, `mod …`). `None` for leaf definitions.
///
/// A line only opens a block when it ends with more `{` than `}` — `impl Foo {}`
/// and `mod foo;` sit at depth 0 and cannot contain any following definition,
/// so they must never become the container of subsequent top-level items.
pub fn container_label_from_line(line: &str) -> Option<String> {
    let text = line.trim();
    if !opens_container_block(text) || !line_has_unmatched_open_brace(text) {
        return None;
    }
    let label = text.trim_end_matches(['{', ' ', '\t']).trim();
    if label.is_empty() {
        return None;
    }
    let label = if label.chars().count() > 80 {
        format!("{}…", label.chars().take(80).collect::<String>())
    } else {
        label.to_string()
    };
    Some(label)
}

/// Does the line leave at least one brace open at its end?
///
/// `impl Foo {}` and `mod foo;` are complete on their own line: whatever
/// follows them is *not* inside them. Counting raw braces is a heuristic (a
/// brace inside a string literal is miscounted), but it is the same heuristic
/// [`find_container_label`] already uses for its upward scan, and it is exact
/// for the one-line empty-block / declaration forms that caused the mis-parenting.
fn line_has_unmatched_open_brace(line: &str) -> bool {
    let mut depth: i32 = 0;
    for ch in line.chars() {
        match ch {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
    }
    depth > 0
}

/// Does this (trimmed) line open an `impl`/`trait`/`mod` block?
fn opens_container_block(text: &str) -> bool {
    if text.starts_with("//")
        || text.starts_with("/*")
        || text.starts_with('*')
        || text.starts_with('#')
    {
        return false; // comments / attributes never open a container
    }
    let stripped = strip_modifiers(text);
    starts_keyword(stripped, "impl")
        || starts_keyword(stripped, "trait")
        || starts_keyword(stripped, "mod")
}

/// How far above a definition we scan for its enclosing block. Bounds the
/// per-definition upward scan (a 25K-line file with thousands of defs must not
/// become quadratic in practice); beyond the cap the container stays `None`.
const MAX_CONTAINER_SCAN_LINES: usize = 500;

/// Find the label of the block enclosing the definition at `def_line`
/// (1-indexed) by scanning the source upward with brace tracking.
///
/// Why not use the graph: `impl_item` is captured as a **reference**, never a
/// definition (`languages/rust.rs`), so the index cannot tell us the enclosing
/// impl — but the source can. Heuristic by construction (brace counting ignores
/// braces inside strings/comments); when it cannot decide it returns `None` and
/// the caller falls back to the file stem.
pub fn find_container_label(lines: &[&str], def_line: usize) -> Option<String> {
    if def_line == 0 || def_line > lines.len() {
        return None;
    }
    let mut depth: i32 = 0;
    let start = def_line.saturating_sub(2); // 0-indexed line above the def
    let floor = start.saturating_sub(MAX_CONTAINER_SCAN_LINES);
    for line in lines[floor..=start].iter().rev() {
        if depth == 0
            && let Some(label) = container_label_from_line(line)
        {
            return Some(label);
        }
        for ch in line.chars() {
            match ch {
                '{' => depth -= 1,
                '}' => depth += 1,
                _ => {}
            }
        }
        if depth < 0 {
            // Exited the def's own enclosing scope without meeting an
            // impl/trait/mod opener → the definition is top-level.
            return None;
        }
    }
    None
}

/// Trim + truncate a source line for use as a signature column.
pub fn normalize_signature(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() > MAX_SIGNATURE_CHARS {
        format!(
            "{}…",
            trimmed
                .chars()
                .take(MAX_SIGNATURE_CHARS)
                .collect::<String>()
        )
    } else {
        trimmed.to_string()
    }
}

/// Read the requested 1-indexed lines from `path`.
///
/// Returns only the lines that could be read (missing file, oversize file or
/// out-of-range line numbers simply yield no entry — callers degrade to
/// `kind=?`). Bounded work: at most `lines.len()` lines are collected.
pub fn read_lines_at(path: &Path, lines: &[usize]) -> HashMap<usize, String> {
    let mut out = HashMap::new();
    if lines.is_empty() {
        return out;
    }
    let too_big = std::fs::metadata(path)
        .map(|meta| meta.len() > MAX_FILE_BYTES)
        .unwrap_or(true);
    if too_big {
        return out;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return out;
    };
    use std::io::BufRead;
    let wanted: std::collections::HashSet<usize> = lines.iter().copied().collect();
    let max_line = wanted.iter().copied().max().unwrap_or(0);
    for (idx, line) in std::io::BufReader::new(file).lines().enumerate() {
        let line_no = idx + 1;
        if line_no > max_line {
            break;
        }
        if !wanted.contains(&line_no) {
            continue;
        }
        match line {
            Ok(text) => {
                out.insert(line_no, text);
            }
            Err(_) => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_rust_kinds_through_modifiers() {
        assert_eq!(
            derive_kind_from_line("pub struct Alpha;"),
            SymbolKind::Struct
        );
        assert_eq!(
            derive_kind_from_line("    pub(crate) fn beta() {}"),
            SymbolKind::Fn
        );
        assert_eq!(
            derive_kind_from_line("impl<T> Foo for Bar<T> {"),
            SymbolKind::Impl
        );
        assert_eq!(
            derive_kind_from_line("pub trait Tool {}"),
            SymbolKind::Trait
        );
        assert_eq!(derive_kind_from_line("enum E {"), SymbolKind::Enum);
        assert_eq!(derive_kind_from_line("pub mod gate;"), SymbolKind::Mod);
        assert_eq!(
            derive_kind_from_line("const MAX: u32 = 3;"),
            SymbolKind::Const
        );
        assert_eq!(
            derive_kind_from_line("pub const fn new() -> Self {}"),
            SymbolKind::Fn
        );
        assert_eq!(
            derive_kind_from_line("static N: u32 = 0;"),
            SymbolKind::Static
        );
        assert_eq!(derive_kind_from_line("type Alias = u8;"), SymbolKind::Type);
        assert_eq!(
            derive_kind_from_line("macro_rules! foo {"),
            SymbolKind::Macro
        );
    }

    #[test]
    fn infers_other_indexed_languages() {
        assert_eq!(derive_kind_from_line("func Run() error {"), SymbolKind::Fn);
        assert_eq!(derive_kind_from_line("def train(self):"), SymbolKind::Fn);
        assert_eq!(
            derive_kind_from_line("export function make() {}"),
            SymbolKind::Fn
        );
        assert_eq!(
            derive_kind_from_line("export class Client {"),
            SymbolKind::Struct
        );
        assert_eq!(
            derive_kind_from_line("interface Options {"),
            SymbolKind::Trait
        );
        assert_eq!(derive_kind_from_line("const limit = 20"), SymbolKind::Const);
    }

    #[test]
    fn unknown_when_line_is_not_a_definition() {
        assert_eq!(
            derive_kind_from_line("// struct not real"),
            SymbolKind::Unknown
        );
        assert_eq!(derive_kind_from_line("x = 1"), SymbolKind::Unknown);
        assert_eq!(derive_kind_from_line("functionish()"), SymbolKind::Unknown);
        assert_eq!(SymbolKind::Unknown.token(), "?");
    }

    #[test]
    fn container_labels_only_for_blocks() {
        assert_eq!(
            container_label_from_line("impl SymbolBackend for GraphSymbolBackend {").as_deref(),
            Some("impl SymbolBackend for GraphSymbolBackend")
        );
        assert_eq!(container_label_from_line("pub fn beta() {}"), None);
        // Doc comments must never be mistaken for a container opener.
        assert_eq!(container_label_from_line("/// impl Foo for Bar"), None);
        assert_eq!(container_label_from_line("#[derive(Debug)]"), None);
    }

    #[test]
    fn find_container_label_tracks_braces_upward() {
        let src = "\
pub struct Alpha;\n\
impl Trait for Alpha {\n\
    pub fn beta() {}\n\
}\n\
fn top() {}\n";
        let lines: Vec<&str> = src.lines().collect();
        assert_eq!(
            find_container_label(&lines, 3).as_deref(),
            Some("impl Trait for Alpha"),
            "method is attributed to its impl block"
        );
        assert_eq!(
            find_container_label(&lines, 5),
            None,
            "top-level fn after a closed impl must not inherit its container"
        );
        assert_eq!(
            find_container_label(&lines, 1),
            None,
            "line 1 has nothing above"
        );
        assert_eq!(find_container_label(&lines, 99), None, "out of range");
    }

    #[test]
    fn find_container_label_handles_trait_and_mod_blocks() {
        let src = "mod gate {\n    pub fn resolve() {}\n}\npub trait T {\n    fn m();\n}\n";
        let lines: Vec<&str> = src.lines().collect();
        assert_eq!(find_container_label(&lines, 2).as_deref(), Some("mod gate"));
        assert_eq!(
            find_container_label(&lines, 6).as_deref(),
            Some("pub trait T")
        );
    }

    #[test]
    fn one_line_empty_impl_does_not_become_a_container() {
        // Regression: a self-closing `impl Foo {}` sits at depth 0, so the
        // top-level `pub fn top()` below it is NOT its member.
        let src = "\
impl Foo {}\n\
\n\
pub fn top() {}\n";
        let lines: Vec<&str> = src.lines().collect();
        assert_eq!(
            container_label_from_line("impl Foo {}"),
            None,
            "an empty one-line impl cannot open a container"
        );
        assert_eq!(
            find_container_label(&lines, 3),
            None,
            "top-level fn after a one-line empty impl must stay top-level"
        );
    }

    #[test]
    fn mod_declaration_does_not_become_a_container() {
        // `mod foo;` only declares a module; it opens no block.
        let src = "mod foo;\npub fn after_decl() {}\n";
        let lines: Vec<&str> = src.lines().collect();
        assert_eq!(container_label_from_line("mod foo;"), None);
        assert_eq!(container_label_from_line("    pub mod gate;"), None);
        assert_eq!(find_container_label(&lines, 2), None);
    }

    #[test]
    fn multi_line_impl_header_still_opens_a_container() {
        // Guard against over-correcting: a real opener keeps working.
        assert_eq!(
            container_label_from_line("impl<T> Trait for Alpha<T> {").as_deref(),
            Some("impl<T> Trait for Alpha<T>")
        );
        assert_eq!(
            container_label_from_line("pub mod gate {").as_deref(),
            Some("pub mod gate")
        );
    }

    #[test]
    fn read_lines_at_reads_requested_lines_only() {
        let dir = std::env::temp_dir().join(format!("cf-tools-infer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, "one\ntwo\nthree\nfour\n").unwrap();
        let lines = read_lines_at(&path, &[2, 4, 99]);
        assert_eq!(lines.get(&2).map(String::as_str), Some("two"));
        assert_eq!(lines.get(&4).map(String::as_str), Some("four"));
        assert!(!lines.contains_key(&99));
        // Missing file → empty (caller degrades to `kind=?`).
        assert!(read_lines_at(&dir.join("nope.rs"), &[1]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_signature_truncates() {
        let long = "x".repeat(500);
        let sig = normalize_signature(&format!("  {long}  "));
        assert!(sig.chars().count() <= MAX_SIGNATURE_CHARS + 1);
        assert!(sig.ends_with('…'));
    }
}
