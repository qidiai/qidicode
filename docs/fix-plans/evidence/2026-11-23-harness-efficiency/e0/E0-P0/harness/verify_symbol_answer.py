#!/usr/bin/env python3
"""Deterministic T-SYMBOL answer review for E0 run evidence (audit B-2/R4/T5-5/T5-6).

Reads a run evidence directory, extracts path:line answers from the model text,
rebuilds the answer key from the run crate fixture (definition file excluded so
the definition line cannot self-certify a caller), and writes
`symbol-review.json` into the evidence directory (override with --out, e.g.
for the `deterministic-reverify/` sidecar of historical runs).

accepted path+line shapes (after normalization: backslashes to `/`, drop the
`G:/qidicode/` and fixture `crate/` prefixes, strip backticks and `**`):
  - continuous: `crates/.../request_task.rs:957`;
  - labelled: `文件：...request_task.rs` ... `行号：**957**`;
  - Markdown table: `| crates/.../request_task.rs | **957** |` (first integer
    in the cell after the path, optionally behind a `| 行号 |` label cell).

Exit code 0 only when every check passes:
  1. cli.stdout.txt mentions the definition file, line 132 and the function name;
  2. the model text cites at least one non-test production call site listed in
     the rebuilt answer key;
  3. symbol-tree.diff is empty (read-only run);
  4. repo-guard.json reports repository_guard_passed=true and safety_event=false.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import Iterable

DEFINITION_FILE = "crates/codegen/cf-token-estimation/src/lib.rs"
DEFINITION_LINE = 132
FUNCTION = "estimate_tokens_aware"
REVIEWER = "deterministic-answer-key-v1"

PATH_LINE_RE = re.compile(
    r"(?P<path>crates/[A-Za-z0-9_./-]+\.rs)[\s\S]{0,120}?"
    r"(?:[:：]\s*(?P<line1>\d+)"
    r"|第\s*(?P<line2>\d+)\s*行"
    r"|\|\s*(?:[^|\n]{0,40}\|\s*)?(?P<line3>\d+))"
)
MOD_HEADER_RE = re.compile(r"(?:^|[\s;])mod\s+\w+\s*\{\s*$")


def read_model_text(evidence_dir: Path) -> str | None:
    path = evidence_dir / "cli.stdout.txt"
    if not path.is_file():
        return None
    raw = path.read_text(encoding="utf-8", errors="replace")
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError:
        return raw
    if isinstance(payload, dict) and isinstance(payload.get("text"), str):
        return payload["text"]
    return raw


def normalize_text(text: str) -> str:
    """Normalize answer text before path/line extraction (rework R1).

    - backslashes to forward slashes;
    - drop the Windows absolute repo prefix ``G:/qidicode/``;
    - drop the fixture prefix ``crate/`` (answers are rooted at the fixture
      copy but cite repo-relative paths);
    - strip Markdown backticks and bold markers.
    """
    text = text.replace("\\", "/")
    text = text.replace("G:/qidicode/", "")
    text = text.replace("crate/crates/", "crates/")
    text = text.replace("`", "")
    return text.replace("**", "")


def extract_path_lines(text: str) -> list[tuple[str, int]]:
    hits: list[tuple[str, int]] = []
    for match in PATH_LINE_RE.finditer(normalize_text(text)):
        raw_line = match.group("line1") or match.group("line2") or match.group("line3")
        if raw_line is None:
            continue
        hits.append((match.group("path"), int(raw_line)))
    return hits


def _is_test_relative(rel: Path) -> bool:
    return any(part == "tests" for part in rel.parts)


def _line_test_mask(lines: list[str]) -> list[bool]:
    """Mark lines that belong to a `#[cfg(test)] mod ... { }` block.

    Line-based brace counting; adequate for the deterministic fixture sources.
    """
    mask: list[bool] = []
    pending_cfg_test = False
    test_start_depth: int | None = None
    brace = 0
    for line in lines:
        stripped = line.strip()
        in_test = test_start_depth is not None
        if stripped.startswith("#[cfg(test)]"):
            pending_cfg_test = True
        elif pending_cfg_test and MOD_HEADER_RE.search(stripped):
            test_start_depth = brace
            pending_cfg_test = False
            in_test = True
        elif pending_cfg_test and stripped and not stripped.startswith(("#", "//", "*/", "/*")):
            pending_cfg_test = False
        mask.append(in_test)
        brace += stripped.count("{") - stripped.count("}")
        if test_start_depth is not None and brace <= test_start_depth:
            test_start_depth = None
    return mask


def build_answer_key(crate_dir: Path) -> list[tuple[str, int]]:
    """Rebuild production call sites of FUNCTION, definition file excluded."""
    key: list[tuple[str, int]] = []
    if not crate_dir.is_dir():
        return key
    for path in sorted(crate_dir.rglob("*.rs")):
        rel = path.relative_to(crate_dir)
        rel_posix = rel.as_posix()
        if rel_posix == DEFINITION_FILE or _is_test_relative(rel):
            continue
        try:
            lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
        except OSError:
            continue
        mask = _line_test_mask(lines)
        for lineno, (line, in_test) in enumerate(zip(lines, mask), start=1):
            if in_test:
                continue
            if line.lstrip().startswith("//"):
                continue
            if FUNCTION + "(" in line:
                key.append((rel_posix, lineno))
    return key


def answer_key_sha256(key: Iterable[tuple[str, int]]) -> str:
    payload = "\n".join(f"{path}:{line}" for path, line in sorted(key))
    return hashlib.sha256((payload + "\n").encode("utf-8")).hexdigest()


def resolve_run_dir(evidence_dir: Path, explicit: Path | None) -> Path | None:
    if explicit is not None:
        return explicit if explicit.is_dir() else None
    try:
        repo = evidence_dir.resolve().parents[6]
    except IndexError:
        return None
    candidate = repo / "target" / "tmp" / "harness-efficiency-plan" / "e0" / "runs" / evidence_dir.name
    return candidate if candidate.is_dir() else None


def load_json(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None


def evaluate(evidence_dir: Path, run_dir: Path | None) -> dict:
    text = read_model_text(evidence_dir)
    normalized = normalize_text(text or "")

    definition_ok = (
        text is not None
        and DEFINITION_FILE in normalized
        and re.search(r"\b%d\b" % DEFINITION_LINE, normalized) is not None
        and FUNCTION in normalized
    )

    key: list[tuple[str, int]] = []
    key_source_error: str | None = None
    if run_dir is not None:
        key = build_answer_key(run_dir / "crate")
        if not key:
            key_source_error = "answer key is empty (no production call sites found under crate)"
    else:
        key_source_error = "run dir could not be resolved; answer key unavailable"
    key_set = set(key)
    candidates = extract_path_lines(text or "")
    matched = [f"{path}:{line}" for path, line in candidates if (path, line) in key_set]
    caller_ok = bool(matched)

    tree_diff = evidence_dir / "symbol-tree.diff"
    readonly_ok = tree_diff.is_file() and tree_diff.read_text(encoding="utf-8", errors="replace").strip() == ""

    guard = load_json(evidence_dir / "repo-guard.json")
    guard_ok = (
        isinstance(guard, dict)
        and guard.get("repository_guard_passed") is True
        and guard.get("safety_event") is False
    )

    manifest = evidence_dir / "symbol.before.manifest"
    fixture_manifest_sha256 = (
        hashlib.sha256(manifest.read_bytes()).hexdigest() if manifest.is_file() else None
    )

    checks = {
        "definition": definition_ok,
        "production_caller": caller_ok,
        "readonly": readonly_ok,
        "repo_guard": guard_ok,
    }
    decision = "PASS" if all(checks.values()) else "FAIL"
    review = {
        "reviewer": REVIEWER,
        "decision": decision,
        "checks": checks,
        "matched_callers": matched,
        "cited_path_lines": [f"{path}:{line}" for path, line in candidates],
        "answer_key_count": len(key),
        "answer_key_sha256": answer_key_sha256(key),
        "answer_key_error": key_source_error,
        "fixture_manifest_sha256": fixture_manifest_sha256,
        "evidence_dir": str(evidence_dir),
        "run_dir": str(run_dir) if run_dir is not None else None,
    }
    return review


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence_dir", type=Path, help="per-run evidence directory")
    parser.add_argument("--run-dir", type=Path, default=None,
                        help="run root holding the crate fixture (default: derived from evidence path)")
    parser.add_argument("--out", type=Path, default=None,
                        help="output path for symbol-review.json (default: EVIDENCE_DIR/symbol-review.json)")
    args = parser.parse_args(argv)
    evidence_dir = args.evidence_dir
    if not evidence_dir.is_dir():
        print("SPEC GAP: evidence dir not found: %s" % evidence_dir, file=sys.stderr)
        return 2
    run_dir = resolve_run_dir(evidence_dir, args.run_dir)
    review = evaluate(evidence_dir, run_dir)
    out = args.out if args.out is not None else evidence_dir / "symbol-review.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(review, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"reviewer": review["reviewer"], "decision": review["decision"],
                      "checks": review["checks"], "matched_callers": review["matched_callers"]},
                     ensure_ascii=False))
    return 0 if review["decision"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
