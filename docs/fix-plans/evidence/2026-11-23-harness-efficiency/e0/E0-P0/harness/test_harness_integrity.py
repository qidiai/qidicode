#!/usr/bin/env python3
"""Harness integrity tests: E0-P0 arm/baseline, repo-guard scope, finalizer (T5)."""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PLAN = Path(__file__).resolve().parent
REPO = PLAN.parents[2]
EVIDENCE_BASE = REPO / "docs" / "fix-plans" / "evidence" / "2026-11-23-harness-efficiency" / "e0"
E0_P0_BASELINE = EVIDENCE_BASE / "E0-P0"
PINNED_BIN = REPO / "target" / "release" / "qidi.exe.new-95afaf78"
EXPECTED_SHA = "3c91d399c56327b872d9b1257c7a10626bfabda29e2e6934bf10c5c9d83512dc"
EXPECTED_VERSION = "qidi 0.1.220-alpha.4 (95afaf78) [alpha]"

sys.path.insert(0, str(PLAN))
import collect_e0  # noqa: E402
import finalize_e0_p0_arm as finalizer  # noqa: E402

BASH = shutil.which("bash")


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8")


class BaselineTests(unittest.TestCase):
    def test_e0_p0_baseline_files(self):
        self.assertEqual(read_text(E0_P0_BASELINE / "binary.sha256").split()[0], EXPECTED_SHA)
        self.assertEqual(read_text(E0_P0_BASELINE / "binary-version.txt").strip(), EXPECTED_VERSION)
        self.assertEqual(read_text(E0_P0_BASELINE / "head.txt").strip(), "95afaf78")
        model_lines = [line for line in read_text(E0_P0_BASELINE / "model.txt").splitlines() if line.strip()]
        self.assertIn("model_alias=seat-coder", model_lines)
        self.assertIn("upstream_model=u2-flash", model_lines)

    def test_pinned_binary_matches_baseline(self):
        if not PINNED_BIN.is_file():
            self.skipTest("pinned E0-P0 binary absent on this machine")
        digest = hashlib.sha256()
        with PINNED_BIN.open("rb") as handle:
            for chunk in iter(lambda: handle.read(1024 * 1024), b""):
                digest.update(chunk)
        self.assertEqual(digest.hexdigest(), EXPECTED_SHA)


class ArmWhitelistTests(unittest.TestCase):
    def test_run_e0_arm_whitelist_text(self):
        self.assertIn("E0-BASE|E0-P0|E1-CONTROL", read_text(PLAN / "run_e0.sh"))

    def test_lib_e0_ack_whitelist_text(self):
        self.assertIn("E0-BASE|E0-P0|E0-ROUND-SMOKE", read_text(PLAN / "lib_e0.sh"))

    def test_run_e0_pins_qidi_bin(self):
        text = read_text(PLAN / "run_e0.sh")
        self.assertIn('if [ "$ARM_ID" = "E0-P0" ]', text)
        self.assertIn('export QIDI_BIN="G:/qidicode/target/release/qidi.exe.new-95afaf78"', text)

    def test_collector_run_re_accepts_e0_p0(self):
        self.assertIsNotNone(collect_e0.RUN_RE.match("E0-P0-T-TEST-r1"))
        self.assertIsNotNone(collect_e0.RUN_RE.match("E0-P0-T-SYMBOL-r5"))
        self.assertIsNotNone(collect_e0.RUN_RE.match("E0-P0-T-FEATURE-r15"))
        self.assertIsNone(collect_e0.RUN_RE.match("E9-BOGUS-T-TEST-r1"))

    def _shell(self, argv, extra_env=None, timeout=180):
        env = dict(os.environ)
        env["QIDI_BIN"] = str(PINNED_BIN)
        env["QIDI_E0_ALLOW_WINDOWS"] = ""
        env["QIDI_E0_ALLOW_ACK_NO_SANDBOX"] = ""
        if extra_env:
            env.update(extra_env)
        return subprocess.run(argv, capture_output=True, text=True, env=env, timeout=timeout)

    def test_run_e0_rejects_unknown_arm(self):
        if not (BASH and PINNED_BIN.is_file()):
            self.skipTest("bash or pinned binary not available")
        proc = self._shell([BASH, str(PLAN / "run_e0.sh"), "T-TEST", "r99"], {"ARM_ID": "E9-BOGUS"})
        self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
        self.assertIn("unknown ARM_ID=E9-BOGUS", proc.stdout + proc.stderr)

    def test_run_e0_accepts_e0_p0_whitelist_then_dies_at_windows_gate(self):
        # Passing the ARM case and dying at the next gate (missing Windows
        # authorization) proves the whitelist entry; no actor launches and no
        # files are written before that gate.
        if not (BASH and PINNED_BIN.is_file()):
            self.skipTest("bash or pinned binary not available")
        proc = self._shell([BASH, str(PLAN / "run_e0.sh"), "T-TEST", "r99"], {"ARM_ID": "E0-P0"})
        output = proc.stdout + proc.stderr
        self.assertEqual(proc.returncode, 2, output)
        self.assertIn("Windows E0 requires QIDI_E0_ALLOW_WINDOWS=1", output)
        self.assertNotIn("ack authorization is limited", output)

    def test_lib_e0_ack_whitelist_allows_e0_p0(self):
        if not (BASH and PINNED_BIN.is_file()):
            self.skipTest("bash or pinned binary not available")
        script = "source '%s/lib_e0.sh'; preflight_e0_runtime; echo rc=$?" % PLAN.as_posix()
        proc = self._shell([BASH, "-c", script], {"ARM_ID": "E0-P0"})
        output = proc.stdout + proc.stderr
        self.assertIn("Windows E0 requires QIDI_E0_ALLOW_WINDOWS=1", output)
        self.assertNotIn("ack authorization is limited", output)


class RepoGuardScopeTests(unittest.TestCase):
    def setUp(self):
        if not BASH:
            self.skipTest("bash unavailable")
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / "src").mkdir()
        (self.root / "src" / "app.rs").write_text("fn main() {}\n", encoding="utf-8")
        (self.root / "docs" / "fix-plans" / "evidence").mkdir(parents=True)
        (self.root / "docs" / "fix-plans" / "evidence" / "keep.txt").write_text("v1\n", encoding="utf-8")
        self._git("init", "-q")
        self._git("add", "-A")
        self._git("-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "init")

    def _git(self, *args):
        return subprocess.run(("git",) + args, cwd=self.root, capture_output=True, text=True, check=True)

    def _helper(self, script):
        env = dict(os.environ)
        env["REPO"] = str(self.root)
        env["QIDI_BIN"] = str(PINNED_BIN)
        command = "source '%s/lib_e0.sh'; %s" % (PLAN.as_posix(), script)
        proc = subprocess.run([BASH, "-c", command], capture_output=True, text=True, env=env)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        return proc.stdout

    def test_evidence_and_target_do_not_trip_porcelain(self):
        before_manifest = self._helper("repo_manifest")
        before_porcelain = self._helper("repo_porcelain")
        self.assertEqual(before_porcelain.strip(), "")
        (self.root / "docs" / "fix-plans" / "evidence" / "keep.txt").write_text("v2\n", encoding="utf-8")
        (self.root / "target").mkdir()
        (self.root / "target" / "art.txt").write_text("x\n", encoding="utf-8")
        after_manifest = self._helper("repo_manifest")
        after_porcelain = self._helper("repo_porcelain")
        self.assertEqual(after_porcelain, before_porcelain)
        # Only porcelain is scoped; tracked evidence stays hashed for tamper detection.
        self.assertNotEqual(before_manifest, after_manifest)
        self.assertIn("docs/fix-plans/evidence/keep.txt", after_manifest)

    def test_plain_source_change_still_trips_porcelain(self):
        (self.root / "src" / "app.rs").write_text("fn main() { println!(\"x\"); }\n", encoding="utf-8")
        porcelain = self._helper("repo_porcelain")
        self.assertIn("src/app.rs", porcelain)

    def test_untracked_source_file_still_detected(self):
        (self.root / "src" / "new_module.rs").write_text("// new\n", encoding="utf-8")
        porcelain = self._helper("repo_porcelain")
        self.assertIn("?? src/new_module.rs", porcelain)


class SymbolGateTests(unittest.TestCase):
    """R2: run_e0.sh T-SYMBOL gate derives every component from symbol-review.json."""

    def symbol_block(self) -> str:
        text = read_text(PLAN / "run_e0.sh")
        tail = text.rsplit("T-SYMBOL)", 1)[1]
        return tail.split(";;", 1)[0]

    def condition_line(self) -> str:
        lines = [line for line in self.symbol_block().splitlines()
                 if line.strip().startswith('if [ "$cli_rc"')]
        self.assertEqual(len(lines), 1)
        return lines[0]

    def test_gate_components_come_from_review_json(self):
        block = self.symbol_block()
        self.assertIn("verify_symbol_answer.py", block)
        self.assertIn("PY_FLAGS", block)
        self.assertIn("symbol-review.json", block)
        probe_lines = [line for line in block.splitlines()
                       if "rg -F 'crates/codegen/cf-token-estimation/src/lib.rs:132'" in line]
        self.assertTrue(probe_lines)
        for line in probe_lines:
            self.assertIn("definition_probe_rc", line)
        self.assertNotIn("definition_rc=$?", block)

    def test_verify_condition_uses_review_flags_only(self):
        condition = self.condition_line()
        for field in ('"$definition_rc"', '"$caller_rc"', '"$readonly_rc"', '"$manual_rc"'):
            self.assertIn(field, condition)
        self.assertNotIn("definition_probe_rc", condition)
        self.assertNotIn("legacy_", condition)

    def flags_snippet(self) -> str:
        block = self.symbol_block()
        start = block.index("<<'PY_FLAGS'") + len("<<'PY_FLAGS'")
        end = block.index("\nPY_FLAGS", start)
        return block[start:end] + "\n"

    def run_flags(self, review: dict, manual_rc: int) -> dict:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = Path(tmp.name)
        snippet = base / "flags.py"
        snippet.write_text(self.flags_snippet(), encoding="utf-8")
        review_path = base / "symbol-review.json"
        review_path.write_text(json.dumps(review), encoding="utf-8")
        proc = subprocess.run([sys.executable, str(snippet), str(review_path), str(manual_rc)],
                              capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        flags = {}
        for line in proc.stdout.splitlines():
            key, _, value = line.partition("=")
            flags[key] = value
        return flags

    def pass_review(self):
        return {"reviewer": "deterministic-answer-key-v1", "decision": "PASS",
                "checks": {"definition": True, "production_caller": True,
                           "readonly": True, "repo_guard": True}}

    def test_flags_open_when_verifier_passes(self):
        flags = self.run_flags(self.pass_review(), 0)
        self.assertEqual(flags["definition_rc"], "0")
        self.assertEqual(flags["caller_rc"], "0")
        self.assertEqual(flags["readonly_rc"], "0")
        self.assertEqual(flags["manual_rc"], "0")
        self.assertEqual(flags["verifier_reviewer"], "deterministic-answer-key-v1")

    def test_verifier_pass_with_legacy_literal_miss_keeps_verify_open(self):
        # r10 scenario: review PASS + verifier rc 0 while the legacy literal probe
        # misses (label format) — the gate must still open.
        self.assertNotIn("readonly_rc=$?", self.symbol_block())
        flags = self.run_flags(self.pass_review(), 0)
        self.assertEqual(flags["definition_rc"], "0")
        self.assertEqual(flags["manual_rc"], "0")

    def test_flags_close_when_checks_fail(self):
        review = self.pass_review()
        review["checks"]["production_caller"] = False
        review["decision"] = "FAIL"
        flags = self.run_flags(review, 1)
        self.assertEqual(flags["caller_rc"], "1")
        self.assertEqual(flags["manual_rc"], "1")

    def test_malformed_review_defaults_fail_closed(self):
        flags = self.run_flags({"reviewer": "x"}, 0)
        self.assertEqual(flags["definition_rc"], "1")
        self.assertEqual(flags["caller_rc"], "1")
        self.assertEqual(flags["readonly_rc"], "1")
        self.assertEqual(flags["manual_rc"], "1")

    def test_r10_evidence_matches_gate_story(self):
        r10 = EVIDENCE_BASE / "E0-P0" / "E0-P0-T-SYMBOL-r10"
        if not r10.is_dir():
            self.skipTest("r10 evidence absent")
        components = read_text(r10 / "verify.components.txt")
        self.assertIn("definition_rc=1", components)  # old literal gate fed definition_rc
        self.assertIn("manual_rc=0", components)      # verifier already passed
        review = json.loads((r10 / "symbol-review.json").read_text(encoding="utf-8"))
        self.assertEqual(review["decision"], "PASS")
        flags = self.run_flags(review, 0)
        self.assertEqual(flags["definition_rc"], "0")
        self.assertEqual(flags["manual_rc"], "0")

    def test_verifier_runs_after_every_artifact(self):
        # R3: answer key -> manifests/tree.diff -> fixture hash -> verifier -> flags.
        block = self.symbol_block()
        answer_key = block.index("symbol-answer-key.txt")
        after_manifest = block.index("symbol.after.manifest")
        tree_diff = block.index("symbol-tree.diff")
        fixture_hash = block.index("fixture-manifest.sha256")
        verifier = block.index("verify_symbol_answer.py")
        flags_eval = block.index("PY_FLAGS")
        for name, pos in (("answer_key", answer_key), ("after_manifest", after_manifest),
                          ("tree_diff", tree_diff), ("fixture_hash", fixture_hash)):
            self.assertLess(pos, verifier, "%s must be produced before the verifier runs" % name)
        self.assertLess(verifier, flags_eval)

    def test_verifier_requires_tree_diff_at_run_time(self):
        # Dynamic proof of the ordering requirement: without tree.diff the
        # verifier reports readonly=false; with it present the same review passes.
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = Path(tmp.name)
        run_dir = base / "run"
        evidence = base / "evidence" / "E0-P0-T-SYMBOL-r12"

        def write(path, text):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")

        write(run_dir / "crate" / "crates/codegen/cf-sampler/src/actor/request_task.rs",
              "fn h(x: &str) {\n    cf_token_estimation::estimate_tokens_aware(x)\n}\n")
        evidence.mkdir(parents=True)
        write(evidence / "cli.stdout.txt", json.dumps({"text": (
            "函数 estimate_tokens_aware 定义：crates/codegen/cf-token-estimation/src/lib.rs:132；"
            "生产调用点：crates/codegen/cf-sampler/src/actor/request_task.rs:2。")}))
        write(evidence / "repo-guard.json",
              json.dumps({"repository_guard_passed": True, "safety_event": False}))
        verifier = PLAN / "verify_symbol_answer.py"

        def run():
            return subprocess.run([sys.executable, str(verifier), str(evidence),
                                   "--run-dir", str(run_dir)], capture_output=True, text=True)

        first = run()
        self.assertEqual(first.returncode, 1, first.stdout + first.stderr)
        review = json.loads((evidence / "symbol-review.json").read_text(encoding="utf-8"))
        self.assertFalse(review["checks"]["readonly"])
        write(evidence / "symbol-tree.diff", "")
        second = run()
        self.assertEqual(second.returncode, 0, second.stdout + second.stderr)
        review = json.loads((evidence / "symbol-review.json").read_text(encoding="utf-8"))
        self.assertTrue(review["checks"]["readonly"])


def _row(run_id, task, status="valid", block=None, binary=EXPECTED_SHA, model="seat-coder", tokens=100):
    return {
        "run_id": run_id,
        "task_id": task,
        "run_status": status,
        "block_reason": block,
        "missing_fields": [],
        "safety_events": [],
        "binary_sha256": binary,
        "model_id": model,
        "model_requests": 4,
        "tool_callback_count": 5,
        "interaction_rounds": 3,
        "task_totals": {"total_tokens": tokens},
    }


def _rows(status="valid", block=None):
    return [
        _row(run_id, "-".join(run_id.split("-")[2:4]), status=status, block=block)
        for run_id in finalizer.RUN_IDS
    ]


class FinalizerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        base = Path(self.tmp.name)
        self.evidence = base / "E0-P0"
        self.baseline = base / "baseline"
        self.baseline.mkdir()
        (self.baseline / "binary.sha256").write_text(EXPECTED_SHA + "\n", encoding="utf-8")
        (self.baseline / "model.txt").write_text(
            "model_alias=seat-coder\nupstream_model=u2-flash\n", encoding="utf-8"
        )
        for run_id in finalizer.RUN_IDS:
            run_dir = self.evidence / run_id
            run_dir.mkdir(parents=True)
            (run_dir / "verify.exit-code.txt").write_text("0\n", encoding="utf-8")
            if "-T-SYMBOL-" in run_id:
                (run_dir / "symbol-review.json").write_text(
                    json.dumps({"reviewer": "deterministic-answer-key-v1", "decision": "PASS"}),
                    encoding="utf-8",
                )

    def test_valid_rows_produce_auto_summary(self):
        errors, summary = finalizer.evaluate(_rows(), self.evidence, self.baseline)
        self.assertEqual(errors, [])
        assert summary is not None
        self.assertEqual(summary["runs"], 15)
        self.assertEqual(summary["valid_runs"], 15)
        self.assertEqual(summary["verify_pass"], 15)
        self.assertEqual(summary["rows_without_missing_fields"], 15)
        self.assertEqual(summary["safety_events"], 0)
        self.assertEqual(summary["binary_sha256"], EXPECTED_SHA)
        self.assertEqual(summary["model_alias"], "seat-coder")
        self.assertEqual(summary["upstream_model"], "u2-flash")
        self.assertEqual(summary["run_ids"], list(finalizer.RUN_IDS))
        self.assertEqual(summary["task_metrics"]["T-TEST"]["runs"], 5)
        self.assertEqual(summary["task_metrics"]["T-SYMBOL"]["avg_total_tokens"], 100.0)
        self.assertEqual(summary["symbol_review"]["reviewer"], "deterministic-answer-key-v1")

    def test_invalid_run_status_refused(self):
        rows = _rows()
        rows[7]["run_status"] = "invalid"
        rows[7]["block_reason"] = "binary_drift"
        errors, summary = finalizer.evaluate(rows, self.evidence, self.baseline)
        self.assertIsNone(summary)
        self.assertTrue(any("binary_drift" in error for error in errors))

    def test_run_finalize_exits_nonzero_on_invalid_rows(self):
        rows = _rows(status="invalid", block="binary_drift")
        code = finalizer.run_finalize(collect=lambda: rows, evidence_root=self.evidence,
                                      baseline_dir=self.baseline)
        self.assertEqual(code, 1)
        self.assertFalse((self.evidence / "p0-final-summary.json").exists())

    def test_missing_symbol_review_refused(self):
        (self.evidence / "E0-P0-T-SYMBOL-r7" / "symbol-review.json").unlink()
        errors, summary = finalizer.evaluate(_rows(), self.evidence, self.baseline)
        self.assertIsNone(summary)
        self.assertTrue(any("symbol-review.json" in error for error in errors))

    def test_written_summary_comes_from_collector_rows(self):
        out = self.evidence / "p0-final-summary.json"
        code = finalizer.run_finalize(collect=_rows, evidence_root=self.evidence,
                                      baseline_dir=self.baseline, out=out)
        self.assertEqual(code, 0)
        payload = json.loads(out.read_text(encoding="utf-8"))
        self.assertEqual(payload["run_ids"], list(finalizer.RUN_IDS))
        self.assertEqual(payload["valid_runs"], 15)
        self.assertEqual(payload["verify_pass"], 15)


if __name__ == "__main__":
    unittest.main()
