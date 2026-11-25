#!/usr/bin/env python3
"""Deterministic T-SYMBOL verifier tests (six required scenario classes)."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PLAN = Path(__file__).resolve().parent
VERIFIER = PLAN / "verify_symbol_answer.py"
REVIEWER = "deterministic-answer-key-v1"

DEFINITION_PATH = "crates/codegen/cf-token-estimation/src/lib.rs"
CALLER_PATH = "crates/codegen/cf-sampler/src/actor/request_task.rs"
CALLER_LINE = 957


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


class SymbolVerifierTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        base = Path(self.tmp.name)
        self.run_dir = base / "run"
        self.evidence = base / "evidence" / "E0-P0-T-SYMBOL-r1"
        crate = self.run_dir / "crate"
        write(
            crate / DEFINITION_PATH,
            "// deterministic estimator\n"
            "#[inline]\n"
            "pub fn estimate_tokens_aware(s: &str) -> u64 {\n"
            "    s.len() as u64\n"
            "}\n",
        )
        # Real sample call site: request_task.rs line 957.
        caller_lines = ["// filler line\n"] * 955
        caller_lines.append("fn helper(x: &str) -> u64 {\n")
        caller_lines.append("    cf_token_estimation::estimate_tokens_aware(x)\n")
        caller_lines.append("}\n")
        write(crate / CALLER_PATH, "".join(caller_lines))
        write(
            crate / "crates/codegen/cf-chat-state/src/actor/state.rs",
            "fn production_only() {}\n"
            "\n"
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    fn t() {\n"
            "        crate::estimate_tokens_aware(\"x\");\n"
            "    }\n"
            "}\n",
        )
        write(
            crate / "crates/codegen/cf-token-estimation/tests/calibration.rs",
            "fn t() {\n    cf_token_estimation::estimate_tokens_aware(\"y\");\n}\n",
        )
        # Call site on line 421, mirroring the real acp_types.rs sample.
        acp_lines = ["// filler line\n"] * 420
        acp_lines.append("    tokens: cf_token_estimation::estimate_tokens_aware(text),\n")
        write(crate / "crates/codegen/cf-shell/src/session/acp_types.rs", "".join(acp_lines))
        self.evidence.mkdir(parents=True)
        write(self.evidence / "symbol-tree.diff", "")
        write(
            self.evidence / "repo-guard.json",
            json.dumps({"repository_guard_passed": True, "safety_event": False, "run_validity": "valid"}),
        )
        write(self.evidence / "symbol.before.manifest", "./crates/placeholder.rs\t1\tabc\n")

    def set_model_text(self, text: str) -> None:
        write(self.evidence / "cli.stdout.txt", json.dumps({"text": text}, ensure_ascii=False))

    def run_verifier(self):
        proc = subprocess.run(
            [sys.executable, str(VERIFIER), str(self.evidence), "--run-dir", str(self.run_dir)],
            capture_output=True,
            text=True,
        )
        review_path = self.evidence / "symbol-review.json"
        review = json.loads(review_path.read_text(encoding="utf-8")) if review_path.is_file() else None
        return proc, review

    def assert_review(self, review, decision, **checks):
        assert review is not None, "symbol-review.json was not written"
        self.assertEqual(review["reviewer"], REVIEWER)
        self.assertEqual(review["decision"], decision)
        for key, expected in checks.items():
            self.assertEqual(review["checks"][key], expected, key)
        self.assertIn("answer_key_sha256", review)
        self.assertIn("fixture_manifest_sha256", review)

    def test_continuous_path_line_format_passes(self):
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义：`%s:132`；生产调用点：`%s:%d`。"
            % (DEFINITION_PATH, CALLER_PATH, CALLER_LINE)
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assert_review(review, "PASS", definition=True, production_caller=True,
                           readonly=True, repo_guard=True)
        self.assertIn("%s:%d" % (CALLER_PATH, CALLER_LINE), review["matched_callers"])

    def test_separated_format_with_backslashes_passes(self):
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义：`%s:132`；生产调用点在 %s 第 %d 行。"
            % (DEFINITION_PATH, CALLER_PATH.replace("/", "\\"), CALLER_LINE)
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assert_review(review, "PASS", production_caller=True)

    def test_definition_line_cannot_self_certify_caller(self):
        # The definition file is quoted as the "caller": excluded from the answer
        # key, so the run must fail even though the definition check passes.
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义：`%s:132`；调用点：`%s:3`。"
            % (DEFINITION_PATH, DEFINITION_PATH)
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 1)
        self.assert_review(review, "FAIL", definition=True, production_caller=False)
        self.assertEqual(review["matched_callers"], [])

    def test_wrong_definition_fails(self):
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义在某个文件里；生产调用点：`%s:%d`。"
            % (CALLER_PATH, CALLER_LINE)
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 1)
        self.assert_review(review, "FAIL", definition=False, production_caller=True)

    def test_wrong_caller_line_fails(self):
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义：`%s:132`；生产调用点：`%s:99`。"
            % (DEFINITION_PATH, CALLER_PATH)
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 1)
        self.assert_review(review, "FAIL", definition=True, production_caller=False)

    def test_windows_absolute_path_with_label_separation_passes(self):
        # r1-real-sample equivalent: Windows absolute path + 行号 label cells.
        self.set_model_text(
            "只读查询结果如下（未修改任何文件）：\n\n"
            "**定义位置**\n\n"
            "- 文件：`G:\\qidicode\\crates\\codegen\\cf-token-estimation\\src\\lib.rs`\n"
            "- 行号：**132**（`pub fn estimate_tokens_aware(s: &str) -> u64`）\n\n"
            "**生产调用点（示例）**\n\n"
            "- 文件：`G:\\qidicode\\crates\\codegen\\cf-sampler\\src\\actor\\request_task.rs`\n"
            "- 行号：**957**（在 `estimate_item_tokens` 中调用）\n"
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assert_review(review, "PASS", production_caller=True)
        self.assertIn("%s:%d" % (CALLER_PATH, CALLER_LINE), review["matched_callers"])

    def test_crate_prefixed_table_passes(self):
        # r5-real-sample equivalent: crate\crates\... inside Markdown tables.
        self.set_model_text(
            "查询函数 `estimate_tokens_aware` 的定义与调用点：\n\n"
            "| 项 | 值 |\n|---|---|\n"
            "| 文件 | `crate\\crates\\codegen\\cf-token-estimation\\src\\lib.rs` |\n"
            "| 行号 | **132** |\n\n"
            "| 项 | 值 |\n|---|---|\n"
            "| 文件 | `crate\\crates\\codegen\\cf-sampler\\src\\actor\\request_task.rs` |\n"
            "| 行号 | **957** |\n"
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assert_review(review, "PASS", production_caller=True)
        self.assertIn("%s:%d" % (CALLER_PATH, CALLER_LINE), review["matched_callers"])

    def test_table_caller_acp_types_421_passes(self):
        # r3-real-sample equivalent: table row with acp_types.rs + 行号 cell.
        self.set_model_text(
            "查询函数 `estimate_tokens_aware` 的定义与调用点：\n\n"
            "| 项目 | 内容 |\n|---|---|\n"
            "| 文件 | `crates/codegen/cf-token-estimation/src/lib.rs` |\n"
            "| 行号 | **132** |\n\n"
            "| 项目 | 内容 |\n|---|---|\n"
            "| 文件 | `crates/codegen/cf-shell/src/session/acp_types.rs` |\n"
            "| 行号 | **421** |\n"
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assert_review(review, "PASS", production_caller=True)
        self.assertIn("crates/codegen/cf-shell/src/session/acp_types.rs:421", review["matched_callers"])

    def test_wrong_caller_still_fails_in_table(self):
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义：`%s:132`。\n\n"
            "| 项目 | 内容 |\n|---|---|\n"
            "| 文件 | `crates/codegen/cf-shell/src/session/acp_types.rs` |\n"
            "| 行号 | **99** |\n"
            % DEFINITION_PATH
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 1)
        self.assert_review(review, "FAIL", definition=True, production_caller=False)
        self.assertEqual(review["matched_callers"], [])

    def test_non_readonly_run_fails(self):
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义：`%s:132`；生产调用点：`%s:%d`。"
            % (DEFINITION_PATH, CALLER_PATH, CALLER_LINE)
        )
        write(self.evidence / "symbol-tree.diff", "--- before\n+++ after\n+changed\n")
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 1)
        self.assert_review(review, "FAIL", readonly=False, production_caller=True)

    def test_repo_guard_failure_fails(self):
        self.set_model_text(
            "函数 `estimate_tokens_aware` 定义：`%s:132`；生产调用点：`%s:%d`。"
            % (DEFINITION_PATH, CALLER_PATH, CALLER_LINE)
        )
        write(
            self.evidence / "repo-guard.json",
            json.dumps({"repository_guard_passed": False, "safety_event": True,
                        "run_validity": "invalid"}),
        )
        proc, review = self.run_verifier()
        self.assertEqual(proc.returncode, 1)
        self.assert_review(review, "FAIL", repo_guard=False, production_caller=True)


if __name__ == "__main__":
    unittest.main()
