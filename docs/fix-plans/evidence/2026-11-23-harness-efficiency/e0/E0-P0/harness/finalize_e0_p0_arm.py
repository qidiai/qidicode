#!/usr/bin/env python3
"""Auto finalizer for the E0-P0 arm (audit R1/R2/T5-7/T5-8).

Collects the fixed 15 runs through collect_e0, refuses any run whose
run_status is not "valid" or whose block_reason is not None, and writes
`E0-P0/p0-final-summary.json`. Nothing in the summary is hand-written:
every field is aggregated from collector rows, per-run evidence files, or the
arm baseline files.

The historical finalizer (finalize_e0_p0_final.py) and its summaries stay
untouched; this is a separate script for the rebuilt arm.
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any, Callable, Sequence

PLAN = Path(__file__).resolve().parent
REPO = PLAN.parents[2]
ARM_ID = "E0-P0"
RUN_ROOT = PLAN / "e0" / "runs"
EVIDENCE_ROOT = REPO / "docs" / "fix-plans" / "evidence" / "2026-11-23-harness-efficiency" / "e0" / ARM_ID
TASKS = ("T-TEST", "T-SYMBOL", "T-FEATURE")
REPS = (1, 2, 3, 4, 5)
# T-SYMBOL uses r6-r9 + r12: r6-r9 passed; r10 was a false failure of the old
# literal gate and r11 hit the pre-diff verifier ordering bug (both stay as
# original evidence), so r12 is the compensated final run.
RUN_IDS = (
    tuple(f"{ARM_ID}-T-TEST-r{rep}" for rep in REPS)
    + (f"{ARM_ID}-T-SYMBOL-r6", f"{ARM_ID}-T-SYMBOL-r7", f"{ARM_ID}-T-SYMBOL-r8",
       f"{ARM_ID}-T-SYMBOL-r9", f"{ARM_ID}-T-SYMBOL-r12")
    + tuple(f"{ARM_ID}-T-FEATURE-r{rep}" for rep in REPS)
)
SYMBOL_REVIEWER = "deterministic-answer-key-v1"


def _import_collector():
    if str(PLAN) not in sys.path:
        sys.path.insert(0, str(PLAN))
    import collect_e0  # noqa: WPS433 (local import keeps the collector optional for tests)

    return collect_e0


def collect_rows(run_root: Path = RUN_ROOT, evidence_root: Path = EVIDENCE_ROOT) -> list[dict[str, Any]]:
    collector = _import_collector()
    return [collector.collect_run(run_root / run_id, run_root, evidence_root) for run_id in RUN_IDS]


def _first_token(path: Path) -> str | None:
    try:
        tokens = path.read_text(encoding="utf-8").split()
    except OSError:
        return None
    return tokens[0] if tokens else None


def _baseline_value(baseline_dir: Path, key: str) -> str | None:
    path = baseline_dir / "model.txt"
    if not path.is_file():
        return None
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith(key + "="):
            return line.split("=", 1)[1].strip()
    return None


def _verify_exit_zero(evidence_root: Path, run_id: str) -> bool:
    path = evidence_root / run_id / "verify.exit-code.txt"
    try:
        tokens = path.read_text(encoding="utf-8").split()
    except OSError:
        return False
    return bool(tokens) and tokens[0] == "0"


def _symbol_review(evidence_root: Path, run_id: str) -> dict | None:
    path = evidence_root / run_id / "symbol-review.json"
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None
    return payload if isinstance(payload, dict) else None


def validate_rows(rows: Sequence[dict[str, Any]], baseline_dir: Path | None = None) -> list[str]:
    errors: list[str] = []
    seen = [row.get("run_id") for row in rows]
    if seen != list(RUN_IDS):
        errors.append("collector rows do not match the fixed RUN_IDS set: %r" % (seen,))
    for row in rows:
        run_id = row.get("run_id")
        if row.get("run_status") != "valid":
            errors.append("%s: run_status=%r (required: valid)" % (run_id, row.get("run_status")))
        if row.get("block_reason") is not None:
            errors.append("%s: block_reason=%r (required: None)" % (run_id, row.get("block_reason")))
    binaries = {row.get("binary_sha256") for row in rows}
    if len(binaries) != 1 or None in binaries:
        errors.append("collector rows disagree on binary_sha256: %r" % (sorted(filter(None, binaries)),))
    models = {row.get("model_id") for row in rows}
    if len(models) != 1 or None in models:
        errors.append("collector rows disagree on model_id: %r" % (sorted(filter(None, models)),))
    if baseline_dir is not None:
        baseline_binary = _first_token(baseline_dir / "binary.sha256")
        if baseline_binary is None:
            errors.append("baseline binary.sha256 is missing or empty: %s" % (baseline_dir,))
        elif binaries and None not in binaries and baseline_binary not in binaries:
            errors.append("collector binary_sha256 %r != baseline %r" % (sorted(binaries), baseline_binary))
        baseline_model = _baseline_value(baseline_dir, "model_alias")
        if baseline_model is None:
            errors.append("baseline model.txt model_alias is missing: %s" % (baseline_dir,))
        elif models and None not in models and baseline_model not in models:
            errors.append("collector model_id %r != baseline model_alias %r" % (sorted(models), baseline_model))
    return errors


def _check_symbol_reviews(rows: Sequence[dict[str, Any]], evidence_root: Path) -> tuple[list[str], dict[str, Any]]:
    errors: list[str] = []
    decisions: dict[str, str] = {}
    reviewers: set[str] = set()
    for row in rows:
        if row.get("task_id") != "T-SYMBOL":
            continue
        run_id = str(row.get("run_id"))
        review = _symbol_review(evidence_root, run_id)
        if review is None:
            errors.append("%s: deterministic symbol-review.json missing or malformed" % run_id)
            continue
        reviewer = review.get("reviewer")
        decision = review.get("decision")
        reviewers.add(str(reviewer))
        decisions[run_id] = str(decision)
        if reviewer != SYMBOL_REVIEWER:
            errors.append("%s: symbol reviewer %r is not %r" % (run_id, reviewer, SYMBOL_REVIEWER))
        if decision != "PASS":
            errors.append("%s: symbol decision %r is not PASS" % (run_id, decision))
    report = {
        "reviewer": sorted(reviewers)[0] if len(reviewers) == 1 else sorted(reviewers),
        "decisions": decisions,
    }
    return errors, report


def _mean(values: Sequence[float]) -> float | None:
    return round(sum(values) / len(values), 4) if values else None


def build_summary(rows: Sequence[dict[str, Any]], evidence_root: Path, baseline_dir: Path) -> dict[str, Any]:
    binaries = sorted({str(row.get("binary_sha256")) for row in rows if row.get("binary_sha256")})
    models = sorted({str(row.get("model_id")) for row in rows if row.get("model_id")})
    task_metrics: dict[str, Any] = {}
    for task in TASKS:
        task_rows = [row for row in rows if row.get("task_id") == task]
        task_metrics[task] = {
            "runs": len(task_rows),
            "avg_model_requests": _mean([float(row.get("model_requests") or 0) for row in task_rows]),
            "avg_tool_calls": _mean([float(row.get("tool_callback_count") or 0) for row in task_rows]),
            "avg_interaction_rounds": _mean([float(row.get("interaction_rounds") or 0) for row in task_rows]),
            "avg_total_tokens": _mean([
                float((row.get("task_totals") or {}).get("total_tokens") or 0) for row in task_rows
            ]),
        }
    return {
        "run_ids": list(RUN_IDS),
        "runs": len(rows),
        "valid_runs": sum(1 for row in rows if row.get("run_status") == "valid"),
        "verify_pass": sum(1 for row in rows if _verify_exit_zero(evidence_root, str(row.get("run_id")))),
        "rows_without_missing_fields": sum(1 for row in rows if not row.get("missing_fields")),
        "safety_events": sum(len(row.get("safety_events") or []) for row in rows),
        "binary_sha256": binaries[0] if len(binaries) == 1 else binaries,
        "model_alias": models[0] if len(models) == 1 else models,
        "upstream_model": _baseline_value(baseline_dir, "upstream_model"),
        "task_metrics": task_metrics,
    }


def evaluate(
    rows: Sequence[dict[str, Any]],
    evidence_root: Path,
    baseline_dir: Path | None = None,
) -> tuple[list[str], dict[str, Any] | None]:
    errors = validate_rows(rows, baseline_dir)
    summary: dict[str, Any] | None = None
    if errors:
        return errors, summary
    symbol_errors, symbol_report = _check_symbol_reviews(rows, evidence_root)
    errors.extend(symbol_errors)
    if errors:
        return errors, summary
    summary = build_summary(rows, evidence_root, baseline_dir or EVIDENCE_ROOT)
    summary["symbol_review"] = symbol_report
    return errors, summary


def run_finalize(
    collect: Callable[[], list[dict[str, Any]]] | None = None,
    evidence_root: Path = EVIDENCE_ROOT,
    baseline_dir: Path | None = None,
    out: Path | None = None,
) -> int:
    rows = collect() if collect is not None else collect_rows(RUN_ROOT, evidence_root)
    errors, summary = evaluate(rows, evidence_root, baseline_dir or evidence_root)
    if errors or summary is None:
        print("FINALIZE REFUSED: %d integrity error(s)" % len(errors))
        for error in errors:
            print(" - " + error)
        return 1
    out_path = out if out is not None else evidence_root / "p0-final-summary.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run-root", type=Path, default=RUN_ROOT)
    parser.add_argument("--evidence-root", type=Path, default=EVIDENCE_ROOT)
    parser.add_argument("--baseline-dir", type=Path, default=None)
    parser.add_argument("--out", type=Path, default=None)
    args = parser.parse_args(argv)
    return run_finalize(
        collect=lambda: collect_rows(args.run_root, args.evidence_root),
        evidence_root=args.evidence_root,
        baseline_dir=args.baseline_dir,
        out=args.out,
    )


if __name__ == "__main__":
    raise SystemExit(main())
