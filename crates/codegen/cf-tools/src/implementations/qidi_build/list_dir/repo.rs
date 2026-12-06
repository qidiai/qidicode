//! Repo-map view for `list_dir`.
//!
//! `build_repo_map` is a pure, best-effort structural summary of a repository
//! tree. It never reads file bodies and never calls an LLM or LSP. It only
//! inspects directory entries / file names to produce a compact textual map
//! bounded by [`REPO_MAX_CHARS`], [`REPO_MAX_DEPTH`] and [`REPO_MAX_DIRS`].
//!
//! Design notes required by the slice spec:
//! - Hidden entries are skipped by default (via `ignore`'s standard filters).
//! - `.gitignore` handling is best-effort: the `ignore` crate is consulted, but
//!   any failure is swallowed — this function never panics on unreadable trees.
//! - Entry files (README*/AGENTS.md/Cargo.toml/package.json/pyproject.toml/
//!   go.mod/Makefile) present at the root are listed explicitly.
//! - Each top-level directory is summarized with a recursive file count, its
//!   top-3 extensions, and a `source`/`test`/`docs` marker. Source directories
//!   are expanded one additional level.
//! - Truncation/omission is always reported with explicit counts.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Hard upper bound on the returned string length (before final notes).
const REPO_MAX_CHARS: usize = 6_000;
/// Maximum directory depth walked (root = depth 0, top-level dirs = depth 1).
const REPO_MAX_DEPTH: usize = 4;
/// Maximum number of directory summary lines emitted.
const REPO_MAX_DIRS: usize = 400;

/// Directories treated as source roots (always expanded one level).
const SOURCE_DIR_NAMES: &[&str] = &[
    "src", "lib", "app", "source", "pkg", "internal", "cmd", "crates", "packages",
];
/// Directories treated as test roots.
const TEST_DIR_NAMES: &[&str] = &["test", "tests", "spec", "specs", "__tests__"];
/// Directories treated as docs roots.
const DOCS_DIR_NAMES: &[&str] = &["doc", "docs", "documentation"];
/// Root-level entry files worth calling out explicitly.
const ENTRY_FILE_NAMES: &[&str] = &[
    "AGENTS.md",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "Makefile",
];

#[derive(Default)]
struct Node {
    /// Files directly in this directory.
    files: usize,
    /// Extension histogram for files directly in this directory.
    by_ext: HashMap<String, usize>,
    /// Count of direct files whose extension is code.
    code: usize,
    /// Immediate child directories.
    children: BTreeMap<String, Node>,
}

fn ext_of(name: &str) -> String {
    Path::new(name).extension().map_or_else(
        || "no-ext".to_string(),
        |s| s.to_string_lossy().to_ascii_lowercase(),
    )
}

fn is_code_ext(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "py"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "go"
            | "java"
            | "c"
            | "cc"
            | "cpp"
            | "h"
            | "hpp"
            | "rb"
            | "kt"
            | "swift"
            | "cs"
            | "php"
            | "scala"
            | "m"
            | "lua"
    )
}

fn insert_file(node: &mut Node, dirs: &[&str], fname: &str) {
    if let Some((first, rest)) = dirs.split_first() {
        let child = node.children.entry((*first).to_string()).or_default();
        insert_file(child, rest, fname);
    } else {
        node.files += 1;
        let ext = ext_of(fname);
        *node.by_ext.entry(ext.clone()).or_default() += 1;
        if is_code_ext(&ext) {
            node.code += 1;
        }
    }
}

/// Recursive totals (files, extension histogram, code-file count) for a subtree.
fn totals(node: &Node) -> (usize, HashMap<String, usize>, usize) {
    let mut files = node.files;
    let mut by_ext = node.by_ext.clone();
    let mut code = node.code;
    for child in node.children.values() {
        let (f, e, c) = totals(child);
        files += f;
        code += c;
        for (k, v) in e {
            *by_ext.entry(k).or_default() += v;
        }
    }
    (files, by_ext, code)
}

/// Render `N files: top3 *.ext` (without brackets). Empty when no files.
fn ext_summary(by_ext: &HashMap<String, usize>) -> String {
    if by_ext.is_empty() {
        return String::new();
    }
    let total: usize = by_ext.values().sum();
    let mut items: Vec<(&String, &usize)> = by_ext.iter().collect();
    items.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let mut parts: Vec<String> = Vec::new();
    let mut shown: usize = 0;
    for (ext, count) in items.iter().take(3) {
        shown += **count;
        if ext.as_str() == "no-ext" {
            parts.push(format!("{} *no-ext", count));
        } else {
            parts.push(format!("{} *.{}", count, ext));
        }
    }
    let ellipsis = if shown < total { ", ..." } else { "" };
    format!("{} files: {}{}", total, parts.join(", "), ellipsis)
}

fn dir_marker(name: &str) -> Option<&'static str> {
    let l = name.to_ascii_lowercase();
    if TEST_DIR_NAMES.contains(&l.as_str()) {
        Some("[test]")
    } else if DOCS_DIR_NAMES.contains(&l.as_str()) {
        Some("[docs]")
    } else if SOURCE_DIR_NAMES.contains(&l.as_str()) {
        Some("[source]")
    } else {
        None
    }
}

fn is_source_dir(name: &str, code: usize, files: usize) -> bool {
    let l = name.to_ascii_lowercase();
    if TEST_DIR_NAMES.contains(&l.as_str()) || DOCS_DIR_NAMES.contains(&l.as_str()) {
        return false;
    }
    SOURCE_DIR_NAMES.contains(&l.as_str()) || (files > 0 && code * 2 >= files)
}

fn is_entry_file(name: &str) -> bool {
    if name.to_ascii_uppercase().starts_with("README") {
        return true;
    }
    ENTRY_FILE_NAMES.contains(&name)
}

fn detect_entry_files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else {
        return found;
    };
    for entry in rd.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if is_entry_file(&name) {
            found.push(name);
        }
    }
    found.sort();
    found
}

struct BudgetWriter {
    out: String,
    budget: usize,
    truncated: bool,
}

impl BudgetWriter {
    fn new(budget: usize) -> Self {
        Self {
            out: String::new(),
            budget,
            truncated: false,
        }
    }

    /// Append one line. Returns false and flags truncation when the budget
    /// would be exceeded (the line is dropped).
    fn push(&mut self, line: &str) -> bool {
        if self.out.len() + line.len() + 1 > self.budget {
            self.truncated = true;
            return false;
        }
        self.out.push_str(line);
        self.out.push('\n');
        true
    }
}

/// Build a bounded textual repository map rooted at `root`.
///
/// Pure w.r.t. external services: reads directory entries and file names only;
/// never reads file bodies, never calls an LLM/LSP, and never panics on
/// unreadable paths (a missing/inaccessible root yields a minimal map).
pub fn build_repo_map(root: &Path) -> String {
    let mut root_node = Node::default();

    // Best-effort walk: `ignore` handles hidden-skip + .gitignore; any per-entry
    // error is skipped (no panic).
    let walker = ignore::WalkBuilder::new(root)
        .standard_filters(true)
        .max_depth(Some(REPO_MAX_DEPTH))
        .build();
    for entry in walker {
        let Ok(entry) = entry else {
            continue;
        };
        let Some(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let comps: Vec<String> = rel
            .iter()
            .map(|c| c.to_string_lossy().into_owned())
            .collect();
        if comps.is_empty() {
            continue;
        }
        let fname = comps.last().unwrap().as_str();
        let dirs: Vec<&str> = comps[..comps.len() - 1]
            .iter()
            .map(String::as_str)
            .collect();
        insert_file(&mut root_node, &dirs, fname);
    }

    let mut w = BudgetWriter::new(REPO_MAX_CHARS);
    w.push("Repo map (depth<=4, dirs<=400, chars<=6000)");

    let entries = detect_entry_files(root);
    if entries.is_empty() {
        w.push("Entry files: (none detected)");
    } else {
        w.push(&format!("Entry files: {}", entries.join(", ")));
    }

    if root_node.files > 0 {
        w.push(&format!("Root files: [{}]", ext_summary(&root_node.by_ext)));
    }

    let top_names: Vec<String> = root_node.children.keys().cloned().collect();
    let mut rendered_dirs: usize = 0;
    let mut dirs_omitted: usize = 0;
    // Files inside top-level directories whose summary line was actually
    // rendered (a rendered summary accounts for its whole subtree).
    let mut covered_files: usize = 0;
    let mut stop = false;

    for (i, name) in top_names.iter().enumerate() {
        if stop || rendered_dirs >= REPO_MAX_DIRS {
            dirs_omitted += top_names.len() - i;
            break;
        }
        let child = &root_node.children[name];
        let (files, by_ext, code) = totals(child);
        let is_src = is_source_dir(name, code, files);
        let tag = match dir_marker(name) {
            Some(m) => Some(m.to_string()),
            None if is_src => Some("[source]".to_string()),
            None => None,
        };
        let summary = {
            let s = ext_summary(&by_ext);
            if s.is_empty() { "empty".to_string() } else { s }
        };
        let mut line = format!("{}/ [{}]", name, summary);
        if let Some(tag) = &tag {
            line.push(' ');
            line.push_str(tag);
        }
        if !w.push(&line) {
            dirs_omitted += top_names.len() - i;
            break;
        }
        rendered_dirs += 1;
        covered_files += files;

        if is_src {
            for (sub, subnode) in &child.children {
                if rendered_dirs >= REPO_MAX_DIRS {
                    break;
                }
                let (sfiles, sby, _sc) = totals(subnode);
                let ssum = {
                    let s = ext_summary(&sby);
                    if s.is_empty() { "empty".to_string() } else { s }
                };
                let sline = format!("  {}/ [{}]  ({} files)", sub, ssum, sfiles);
                if !w.push(&sline) {
                    stop = true;
                    break;
                }
                rendered_dirs += 1;
            }
        }
    }

    if dirs_omitted > 0 {
        w.out.push_str(&format!(
            "\n... ({} more directories omitted)\n",
            dirs_omitted
        ));
    }
    if w.truncated {
        w.out
            .push_str("\n... (truncated: 6000 char budget exceeded)\n");
    }

    // Explicit omission accounting: total files under the walked tree minus the
    // files covered by rendered directory summaries minus root-level files
    // (which are reported separately above). Always emitted, including `=0`.
    let total_files: usize = totals(&root_node).0;
    let omitted_files = total_files
        .saturating_sub(covered_files)
        .saturating_sub(root_node.files);
    w.out
        .push_str(&format!("\nomitted_files={}\n", omitted_files));

    w.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use tempfile::TempDir;

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    #[test]
    fn repo_map_lists_entry_files_and_dir_summary() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write(root, "Cargo.toml", "[package]\n");
        write(root, "README.md", "# hi\n");
        write(root, "src/main.rs", "fn main() {}\n");
        write(root, "src/lib.rs", "pub fn f() {}\n");
        write(root, "src/util/mod.rs", "pub fn u() {}\n");
        write(root, "tests/it.rs", "#[test]\nfn t() {}\n");
        write(root, "docs/guide.md", "# guide\n");

        let map = build_repo_map(root);

        // Entry files present at the root are listed.
        assert!(
            map.contains("Cargo.toml"),
            "entry Cargo.toml missing:\n{map}"
        );
        assert!(map.contains("README.md"), "entry README.md missing:\n{map}");
        // Top-level dir summaries with ext breakdown + markers.
        assert!(map.contains("src/"), "src/ summary missing:\n{map}");
        assert!(map.contains("*.rs"), "src ext breakdown missing:\n{map}");
        assert!(map.contains("[source]"), "source marker missing:\n{map}");
        assert!(map.contains("tests/"), "tests/ summary missing:\n{map}");
        assert!(map.contains("[test]"), "test marker missing:\n{map}");
        assert!(map.contains("docs/"), "docs/ summary missing:\n{map}");
        assert!(map.contains("[docs]"), "docs marker missing:\n{map}");
        // Source dir expanded one more level.
        assert!(map.contains("util/"), "src should expand to util/:\n{map}");
    }

    #[test]
    fn repo_map_truncates_with_notice() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        for i in 0..500 {
            write(root, &format!("dir_{:03}/f.rs", i), "x\n");
        }

        let map = build_repo_map(root);

        assert!(
            map.len() <= REPO_MAX_CHARS + 200,
            "map must stay bounded (len={}):\n",
            map.len()
        );
        assert!(
            map.contains("truncated") || map.contains("omitted"),
            "truncation/omission must be reported:\n{map}"
        );
        // The tail of the directory list must be dropped, not fully rendered.
        assert!(
            !map.contains("dir_499"),
            "late directory should be omitted when budget is hit:\n{map}"
        );
    }

    #[test]
    fn repo_map_skips_hidden() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write(root, ".hidden/secret.rs", "x\n");
        write(root, ".secret.txt", "x\n");
        write(root, "visible.rs", "x\n");
        write(root, "src/main.rs", "x\n");

        let map = build_repo_map(root);

        assert!(
            !map.contains(".hidden"),
            "hidden dir must be skipped:\n{map}"
        );
        assert!(
            !map.contains(".secret"),
            "hidden file must be skipped:\n{map}"
        );
        assert!(
            map.contains("Root files:") && map.contains("*.rs"),
            "no root ext summary:\n{map}"
        );
        assert!(map.contains("src/"), "visible dir missing:\n{map}");
    }

    #[test]
    fn repo_map_works_without_git() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        // No .git anywhere: build_repo_map must still work (best-effort gitignore).
        write(root, "main.rs", "fn main() {}\n");
        write(root, "lib/a.rs", "pub fn a() {}\n");

        let map = build_repo_map(root);

        assert!(map.starts_with("Repo map"), "header missing:\n{map}");
        assert!(map.contains("lib/"), "lib dir missing without git:\n{map}");
        assert!(
            map.contains("main.rs") || map.contains("*.rs"),
            "files missing:\n{map}"
        );
    }

    /// Extract the `omitted_files=N` footer value.
    fn omitted_files_of(map: &str) -> usize {
        let line = map
            .lines()
            .find(|l| l.starts_with("omitted_files="))
            .unwrap_or_else(|| panic!("omitted_files footer missing:\n{map}"));
        line["omitted_files=".len()..]
            .trim()
            .parse()
            .unwrap_or_else(|e| panic!("bad omitted_files value in {line:?}: {e}"))
    }

    #[test]
    fn omitted_files_is_zero_when_everything_rendered() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write(root, "Cargo.toml", "[package]\n");
        write(root, "README.md", "# hi\n");
        write(root, "src/main.rs", "fn main() {}\n");
        write(root, "src/lib.rs", "pub fn f() {}\n");
        write(root, "docs/guide.md", "# guide\n");

        let map = build_repo_map(root);

        // Entry files and the directory summary are both rendered.
        assert!(map.contains("Entry files: Cargo.toml, README.md"), "{map}");
        assert!(map.contains("src/"), "{map}");
        assert!(map.contains("docs/"), "{map}");
        // Footer is always present, even when nothing is omitted.
        assert!(map.contains("omitted_files="), "footer missing:\n{map}");
        assert_eq!(omitted_files_of(&map), 0, "nothing omitted:\n{map}");
    }

    #[test]
    fn omitted_files_counts_files_of_dropped_directories() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        // Far more dirs than the char budget can hold, one file each.
        for i in 0..500 {
            write(root, &format!("dir_{:03}/f.rs", i), "x\n");
        }

        let map = build_repo_map(root);

        // Truncation happened, so a non-zero number of files went unreported.
        let omitted = omitted_files_of(&map);
        assert!(omitted > 0, "dropped dirs must be counted:\n{map}");
        assert!(
            omitted < 500,
            "rendered dirs must not be counted as omitted (got {omitted})"
        );
        // Sanity: rendered + omitted accounts for every walked file.
        let rendered = map.lines().filter(|l| l.starts_with("dir_")).count();
        assert_eq!(rendered + omitted, 500, "accounting must balance:\n{map}");
    }

    #[test]
    fn omitted_files_ignores_hidden_entries() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write(root, ".hidden/secret.rs", "x\n");
        write(root, ".hidden/deep/other.rs", "x\n");
        write(root, "visible/a.rs", "x\n");

        let map = build_repo_map(root);

        assert!(!map.contains(".hidden"), "hidden must be skipped:\n{map}");
        // Hidden files are not part of the walked tree, so they are neither
        // rendered nor counted as omitted.
        assert_eq!(omitted_files_of(&map), 0, "hidden not omitted:\n{map}");
        assert!(map.contains("visible/"), "{map}");
    }

    #[test]
    fn omitted_files_reported_without_git() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        // No .git: gitignore handling must degrade silently, footer still emitted.
        write(root, "main.rs", "fn main() {}\n");
        write(root, "lib/a.rs", "pub fn a() {}\n");

        let map = build_repo_map(root);

        assert!(map.starts_with("Repo map"), "header missing:\n{map}");
        assert!(map.contains("lib/"), "lib dir missing without git:\n{map}");
        assert!(map.contains("omitted_files="), "footer missing:\n{map}");
        assert_eq!(omitted_files_of(&map), 0, "nothing omitted:\n{map}");
    }
}
