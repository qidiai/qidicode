#!/usr/bin/env python3
import hashlib
import json
import tempfile
import unittest
from pathlib import Path

import collect_e0
from test_collect_e0 import build_trace, detail_event, fallback_event, metrics_event


DEFAULT_RUN_ENV = """permission_mode=bypassPermissions
capability_mode=all
capability_mode_source=declared_top_level_e0_actor
fallback_instrumentation=complete-v1
compaction_instrumentation=complete-v1
sandbox_profile=workspace
ack_no_sandbox_used=true
sandbox_enforced=false
filesystem_isolation=false
ack_authorization=QIDI_E0_ALLOW_WINDOWS=1;QIDI_E0_ALLOW_ACK_NO_SANDBOX=1
ack_rc=0
"""


def tool_call_record(tool_call_id, name):
    return {
        "params": {
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": tool_call_id,
                "title": name,
                "_meta": {"x.ai/tool": {"name": name}},
            }
        }
    }


def tool_receipt_record(tool_call_id, raw_output=None, content=None, status="completed"):
    update = {
        "sessionUpdate": "tool_call_update",
        "toolCallId": tool_call_id,
        "status": status,
    }
    if raw_output is not None:
        update["rawOutput"] = raw_output
    if content is not None:
        update["content"] = content
    return {"params": {"update": update}}


class HarnessDeclarationTests(unittest.TestCase):
    def test_run_e0_declares_top_level_capability_mode(self):
        script_path = Path(collect_e0.__file__).with_name("run_e0.sh")
        script = script_path.read_text(encoding="utf-8")
        self.assertIn("printf 'capability_mode=all\\n'", script)
        self.assertIn(
            "printf 'capability_mode_source=declared_top_level_e0_actor\\n'",
            script,
        )
        self.assertIn(
            "printf 'fallback_instrumentation=complete-v1\\n'",
            script,
        )
        self.assertIn(
            "printf 'compaction_instrumentation=complete-v1\\n'",
            script,
        )


class CollectRunFixtureTests(unittest.TestCase):
    def make_tree(
        self,
        task_id="T-SYMBOL",
        run_env=DEFAULT_RUN_ENV,
        legacy=False,
        summary_extra=None,
        manifest_content=b"fixture manifest\n",
    ):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        run_root = root / "runs"
        evidence_root = root / "evidence"
        run_id = f"E0-BASE-{task_id}-r1"
        run_dir = run_root / run_id
        evidence_dir = evidence_root / run_id
        session_dir = run_dir / "qidi-home" / "sessions" / "workspace" / "session"
        session_dir.mkdir(parents=True)
        evidence_dir.mkdir(parents=True)

        (session_dir / "updates.jsonl").write_text("", encoding="utf-8")
        (session_dir / "events.jsonl").write_text("", encoding="utf-8")
        summary = {
            "current_model_id": "model-1",
            "agent_name": "qidi-build-plan",
            "sandbox_profile": "workspace",
        }
        summary.update(summary_extra or {})
        (session_dir / "summary.json").write_text(
            json.dumps(summary), encoding="utf-8"
        )
        (evidence_dir / "model-agent.json").write_text(
            json.dumps(
                {
                    "summary_path": str(session_dir / "summary.json"),
                    "current_model_id": "model-1",
                    "agent_name": "qidi-build-plan",
                }
            ),
            encoding="utf-8",
        )

        log_dir = run_dir / "qidi-home" / "logs"
        log_dir.mkdir()
        (log_dir / "unified.jsonl").write_text(
            json.dumps(detail_event("r1", sequence=1, round_id="round:r1")) + "\n"
            + json.dumps(metrics_event("r1", 1, sequence=101)) + "\n",
            encoding="utf-8",
        )

        (evidence_root / "head.txt").write_text("abc123\n", encoding="utf-8")
        (evidence_dir / "binary.sha256").write_text(
            "a" * 64 + "  qidi.exe\n", encoding="utf-8"
        )
        (evidence_dir / "binary-version.txt").write_text(
            "test-version\n", encoding="utf-8"
        )
        (evidence_dir / "cli-wall-clock.txt").write_text(
            "2026-01-01T00:00:00Z\n2026-01-01T00:00:01Z\n",
            encoding="utf-8",
        )
        (evidence_dir / "verify-end-utc.txt").write_text(
            "2026-01-01T00:00:01Z\n", encoding="utf-8"
        )
        (evidence_dir / "wall.seconds.txt").write_text("1\n", encoding="utf-8")
        (evidence_dir / "cli.exit-code.txt").write_text("0\n", encoding="utf-8")
        (evidence_dir / "verify.exit-code.txt").write_text("0\n", encoding="utf-8")
        (evidence_dir / "evidence.sha256").write_text("", encoding="utf-8")
        (run_dir / "task-cwd.txt").write_text(
            str(run_dir / "crate") + "\n", encoding="utf-8"
        )

        if legacy:
            (evidence_root / "env-fixed.txt").write_text(
                "permission_mode=bypassPermissions; sandbox_profile=workspace\n",
                encoding="utf-8",
            )
        else:
            (evidence_dir / "run-env.txt").write_text(run_env, encoding="utf-8")
            (evidence_dir / "ack-check.json").write_text(
                json.dumps({"ack_gate_passed": True}), encoding="utf-8"
            )
            (evidence_dir / "repo-guard.json").write_text(
                json.dumps({"repository_guard_passed": True}), encoding="utf-8"
            )
            (evidence_dir / "run-validity.txt").write_text(
                "valid\n", encoding="utf-8"
            )
            (evidence_dir / "cli-command.txt").write_text(
                "qidi -p test\n", encoding="utf-8"
            )

        if task_id == "T-SYMBOL":
            manifest_path = evidence_dir / "symbol.before.manifest"
        else:
            fixture_name = (
                "test-fix.manifest.sha256"
                if task_id == "T-TEST"
                else "feature.manifest.sha256"
            )
            manifest_path = run_root.parent / "pristine" / fixture_name
            manifest_path.parent.mkdir(parents=True, exist_ok=True)
        manifest_path.write_bytes(manifest_content)
        return {
            "root": root,
            "run_root": run_root,
            "evidence_root": evidence_root,
            "run_dir": run_dir,
            "evidence_dir": evidence_dir,
            "manifest_path": manifest_path,
            "manifest_content": manifest_content,
        }

    def collect(self, tree):
        return collect_e0.collect_run(
            tree["run_dir"], tree["run_root"], tree["evidence_root"]
        )

    def test_capability_mode_all_is_declared_not_runtime_enforced(self):
        row = self.collect(self.make_tree())
        self.assertEqual(row["capability_mode"], "all")
        self.assertNotIn("capability_mode", row["missing_fields"])
        provenance = row["provenance"]["capability_mode"]
        self.assertEqual(provenance["source"], "declared")
        self.assertEqual(
            provenance["declared_source"], "declared_top_level_e0_actor"
        )
        self.assertIn("not runtime sandbox enforcement", provenance["reason"])

    def test_capability_mode_accepts_the_closed_vocabulary(self):
        for mode in ("read-only", "read-write", "execute", "all"):
            with self.subTest(mode=mode):
                run_env = DEFAULT_RUN_ENV.replace("capability_mode=all", f"capability_mode={mode}")
                row = self.collect(self.make_tree(run_env=run_env))
                self.assertEqual(row["capability_mode"], mode)
                self.assertNotIn("capability_mode", row["missing_fields"])
                self.assertEqual(
                    row["provenance"]["capability_mode"]["source"], "declared"
                )

    def test_invalid_capability_mode_fails_closed(self):
        run_env = DEFAULT_RUN_ENV.replace("capability_mode=all", "capability_mode=admin")
        row = self.collect(self.make_tree(run_env=run_env))
        self.assertIsNone(row["capability_mode"])
        self.assertIn("capability_mode", row["missing_fields"])

    def test_missing_capability_mode_is_not_inferred_from_summary(self):
        run_env = DEFAULT_RUN_ENV.replace("capability_mode=all\n", "").replace(
            "capability_mode_source=declared_top_level_e0_actor\n", ""
        )
        row = self.collect(
            self.make_tree(run_env=run_env, summary_extra={"capability_mode": "all"})
        )
        self.assertIsNone(row["capability_mode"])
        self.assertIn("capability_mode", row["missing_fields"])

    def test_capability_mode_requires_declared_source(self):
        run_env = DEFAULT_RUN_ENV.replace(
            "capability_mode_source=declared_top_level_e0_actor",
            "capability_mode_source=runtime",
        )
        row = self.collect(self.make_tree(run_env=run_env))
        self.assertIsNone(row["capability_mode"])
        self.assertIn("capability_mode", row["missing_fields"])

    def test_legacy_summary_capability_mode_is_not_inferred(self):
        row = self.collect(
            self.make_tree(legacy=True, summary_extra={"capability_mode": "all"})
        )
        self.assertEqual(row["environment_source"], "legacy_arm_env_fixed")
        self.assertIsNone(row["capability_mode"])
        self.assertIn("capability_mode", row["missing_fields"])

    def test_legacy_run_does_not_relabel_fallback_null_as_zero(self):
        row = self.collect(self.make_tree(legacy=True))
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIsNone(row[field])
            self.assertIn(field, row["missing_fields"])

    def test_new_run_without_instrumentation_gate_stays_null(self):
        run_env = DEFAULT_RUN_ENV.replace("fallback_instrumentation=complete-v1\n", "")
        row = self.collect(self.make_tree(run_env=run_env))
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIsNone(row[field])
            self.assertIn(field, row["missing_fields"])

    def test_new_run_compaction_gate_produces_observed_zero(self):
        row = self.collect(self.make_tree())
        self.assertEqual(row["compaction_request_count"], 0)
        self.assertEqual(row["compaction_tokens_estimated"], 0)
        self.assertEqual(row["compaction_parent_missing_count"], 0)
        self.assertEqual(row["compaction_failure_count"], 0)
        self.assertIs(row["legacy_compaction_shape"], False)
        self.assertEqual(row["compaction_usage_source"], "none")
        self.assertEqual(row["compaction_round_accounting"], "observed")
        self.assertEqual(row["task_totals_with_compaction"]["total_tokens"], 13)
        self.assertEqual(
            row["provenance"]["task_totals_with_compaction"][0]["compaction_event_ids"],
            [],
        )
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
        ):
            self.assertNotIn(field, row["missing_fields"])

    def test_new_run_without_compaction_gate_stays_null(self):
        run_env = DEFAULT_RUN_ENV.replace("compaction_instrumentation=complete-v1\n", "")
        row = self.collect(self.make_tree(run_env=run_env))
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
        ):
            self.assertIsNone(row[field])
            self.assertIn(field, row["missing_fields"])

    def test_legacy_run_compaction_gate_absence_stays_null(self):
        row = self.collect(self.make_tree(legacy=True))
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
        ):
            self.assertIsNone(row[field])
            self.assertIn(field, row["missing_fields"])

    def test_symbol_manifest_inside_evidence_root_is_hashed(self):
        tree = self.make_tree(manifest_content=b"symbol fixture\n")
        row = self.collect(tree)
        self.assertEqual(
            row["fixture_manifest_sha256"],
            hashlib.sha256(tree["manifest_content"]).hexdigest(),
        )
        self.assertEqual(
            row["provenance"]["fixture_manifest_sha256"]["within_root"],
            "evidence_root",
        )

    def test_symbol_manifest_outside_evidence_root_is_rejected(self):
        tree = self.make_tree()
        outside = tree["evidence_root"] / "outside.manifest"
        outside.write_bytes(b"outside\n")
        self.assertFalse(collect_e0.is_within(outside, tree["evidence_dir"]))
        tree["manifest_path"].unlink()
        try:
            tree["manifest_path"].symlink_to(outside)
        except OSError as exc:
            self.skipTest(f"symlink creation unavailable: {exc}")
        row = self.collect(tree)
        self.assertIsNone(row["fixture_manifest_sha256"])
        self.assertIn("fixture_manifest_sha256", row["missing_fields"])

    def test_run_tree_manifest_keeps_e0_root_gate(self):
        tree = self.make_tree(task_id="T-FEATURE")
        row = self.collect(tree)
        self.assertEqual(
            row["fixture_manifest_sha256"],
            hashlib.sha256(tree["manifest_content"]).hexdigest(),
        )
        self.assertEqual(
            row["provenance"]["fixture_manifest_sha256"]["within_root"],
            "e0_root",
        )


class FallbackCompletenessTests(unittest.TestCase):
    def extract(self, events):
        return build_trace(self, events)

    def test_valid_sampler_without_fallback_is_observed_zero(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, round_id="round:r1"),
        ])
        self.assertEqual(trace["fallback_count"], 0)
        self.assertEqual(trace["rework_count"], 0)
        self.assertEqual(trace["fallback_kinds"], {})
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertNotIn(field, missing)
            self.assertEqual(
                provenance[field]["reason"],
                "sampler detail observed; both recovery paths instrumented",
            )
            self.assertEqual(provenance[field]["line"], 1)
            self.assertEqual(provenance[field]["event_id"], "req:r1:sampler:1")
            self.assertEqual(provenance[field]["request_id"], "r1")
            self.assertEqual(
                provenance[field]["fallback_instrumentation"], "complete-v1"
            )

    def test_valid_sampler_with_corrupt_jsonl_does_not_become_zero(self):
        trace, missing, _, _ = build_trace(
            self,
            [detail_event("r1", sequence=1, round_id="round:r1")],
            unified_suffix="{not-json\n",
        )
        self.assertIsNone(trace["fallback_count"])
        self.assertIsNone(trace["rework_count"])
        self.assertIsNone(trace["fallback_kinds"])
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIn(field, missing)

    def test_valid_fallback_with_corrupt_jsonl_fails_closed(self):
        trace, missing, _, _ = build_trace(
            self,
            [
                detail_event("r1", sequence=1, round_id="round:r1"),
                fallback_event("r1", sequence=2),
            ],
            unified_suffix="{not-json\n",
        )
        self.assertIsNone(trace["fallback_count"])
        self.assertIsNone(trace["rework_count"])
        self.assertIsNone(trace["fallback_kinds"])
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIn(field, missing)

    def test_missing_instrumentation_gate_does_not_become_zero(self):
        trace, missing, _, _ = build_trace(
            self,
            [detail_event("r1", sequence=1, round_id="round:r1")],
            fallback_instrumentation=None,
        )
        self.assertIsNone(trace["fallback_count"])
        self.assertIsNone(trace["rework_count"])
        self.assertIsNone(trace["fallback_kinds"])
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIn(field, missing)

    def test_invalid_sampler_does_not_become_zero(self):
        invalid = detail_event("r1", sequence=1, round_id="round:r1")
        invalid["ctx"]["outcome"] = "bogus"
        trace, missing, _, _ = self.extract([invalid])
        self.assertIsNone(trace["fallback_count"])
        self.assertIsNone(trace["rework_count"])
        self.assertIsNone(trace["fallback_kinds"])
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIn(field, missing)

    def test_invalid_fallback_does_not_become_zero(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, round_id="round:r1"),
            fallback_event("r1", sequence=2, reason_code="auth_401"),
        ])
        self.assertIsNone(trace["fallback_count"])
        self.assertIsNone(trace["rework_count"])
        self.assertIsNone(trace["fallback_kinds"])
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIn(field, missing)


class TerminalTruncationTests(unittest.TestCase):
    def extract(self, records, corrupt_suffix=""):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        evidence_dir = root / "evidence"
        evidence_dir.mkdir()
        session_dir = root / "session"
        session_dir.mkdir()
        (session_dir / "updates.jsonl").write_text(
            "".join(json.dumps(record) + "\n" for record in records) + corrupt_suffix,
            encoding="utf-8",
        )
        (session_dir / "events.jsonl").write_text("", encoding="utf-8")
        missing, reasons, provenance = [], {}, {}
        trace = collect_e0.extract_trace(
            session_dir, evidence_dir, missing, reasons, provenance, root
        )
        return trace, missing, provenance

    def terminal_records(self, raw_output=None, content=None):
        return [
            tool_call_record("call-1", "run_terminal_command"),
            tool_receipt_record("call-1", raw_output=raw_output, content=content),
        ]

    def test_structured_flag_takes_precedence_over_text_marker(self):
        trace, missing, provenance = self.extract(
            self.terminal_records(
                raw_output={
                    "truncated": False,
                    "output_for_prompt": "head... (output truncated) ...tail",
                }
            )
        )
        self.assertEqual(trace["terminal_receipts"], 1)
        self.assertEqual(trace["terminal_truncated_receipts"], 0)
        self.assertNotIn("terminal_truncated_receipts", missing)
        self.assertEqual(
            provenance["terminal_truncated_receipts"][0]["source"],
            "raw_output_flag",
        )

    def test_structured_true_is_counted(self):
        trace, missing, provenance = self.extract(
            self.terminal_records(raw_output={"truncated": True})
        )
        self.assertEqual(trace["terminal_truncated_receipts"], 1)
        self.assertNotIn("terminal_truncated_receipts", missing)
        self.assertEqual(
            provenance["terminal_truncated_receipts"][0]["source"],
            "raw_output_flag",
        )

    def test_non_boolean_flag_does_not_override_text_marker(self):
        trace, missing, provenance = self.extract(
            self.terminal_records(
                raw_output={
                    "truncated": "false",
                    "output_for_prompt": "head... (output truncated) ...tail",
                }
            )
        )
        self.assertEqual(trace["terminal_truncated_receipts"], 1)
        self.assertNotIn("terminal_truncated_receipts", missing)
        self.assertEqual(
            provenance["terminal_truncated_receipts"][0]["source"],
            "output_marker",
        )

    def test_output_marker_is_a_text_fallback(self):
        trace, missing, provenance = self.extract(
            self.terminal_records(
                raw_output={"output_for_prompt": "head... (output truncated) ...tail"}
            )
        )
        self.assertEqual(trace["terminal_truncated_receipts"], 1)
        self.assertNotIn("terminal_truncated_receipts", missing)
        self.assertEqual(
            provenance["terminal_truncated_receipts"][0]["source"],
            "output_marker",
        )

    def test_line_count_marker_is_a_text_fallback(self):
        trace, missing, provenance = self.extract(
            self.terminal_records(
                raw_output={"output_for_prompt": "head\n... (truncated)"}
            )
        )
        self.assertEqual(trace["terminal_truncated_receipts"], 1)
        self.assertNotIn("terminal_truncated_receipts", missing)
        self.assertEqual(
            provenance["terminal_truncated_receipts"][0]["source"],
            "line_count_marker",
        )

    def test_rendered_content_marker_is_supported(self):
        trace, missing, provenance = self.extract(
            self.terminal_records(
                content=[
                    {
                        "type": "content",
                        "content": {
                            "type": "text",
                            "text": "head\n... (truncated)",
                        },
                    }
                ]
            )
        )
        self.assertEqual(trace["terminal_truncated_receipts"], 1)
        self.assertNotIn("terminal_truncated_receipts", missing)
        self.assertEqual(
            provenance["terminal_truncated_receipts"][0]["source"],
            "line_count_marker",
        )

    def test_unknown_receipt_fails_closed(self):
        trace, missing, provenance = self.extract(
            self.terminal_records(raw_output={"output_for_prompt": "complete"})
        )
        self.assertEqual(trace["terminal_receipts"], 1)
        self.assertIsNone(trace["terminal_truncated_receipts"])
        self.assertIn("terminal_truncated_receipts", missing)
        self.assertIsNone(provenance["terminal_truncated_receipts"][0]["source"])

    def test_one_unknown_receipt_invalidates_aggregate_and_keeps_per_receipt_provenance(self):
        records = [
            tool_call_record("call-1", "run_terminal_command"),
            tool_receipt_record("call-1", raw_output={"truncated": True}),
            tool_call_record("call-2", "run_terminal_command"),
            tool_receipt_record("call-2", raw_output={"output_for_prompt": "complete"}),
        ]
        trace, missing, provenance = self.extract(records)
        self.assertEqual(trace["terminal_receipts"], 2)
        self.assertIsNone(trace["terminal_truncated_receipts"])
        self.assertIn("terminal_truncated_receipts", missing)
        self.assertEqual(
            [item["tool_call_id"] for item in provenance["terminal_truncated_receipts"]],
            ["call-1", "call-2"],
        )
        self.assertEqual(
            [item["source"] for item in provenance["terminal_truncated_receipts"]],
            ["raw_output_flag", None],
        )

    def test_corrupt_updates_only_fails_closed(self):
        trace, missing, _ = self.extract([], corrupt_suffix="{not-json\n")
        self.assertIsNone(trace["terminal_receipts"])
        self.assertIsNone(trace["terminal_truncated_receipts"])
        self.assertIn("terminal_receipts", missing)
        self.assertIn("terminal_truncated_receipts", missing)

    def test_valid_receipt_with_corrupt_line_is_not_partially_counted(self):
        trace, missing, _ = self.extract(
            self.terminal_records(raw_output={"truncated": True}),
            corrupt_suffix="{not-json\n",
        )
        self.assertIsNone(trace["terminal_receipts"])
        self.assertIsNone(trace["terminal_truncated_receipts"])
        self.assertIn("terminal_receipts", missing)
        self.assertIn("terminal_truncated_receipts", missing)

    def test_zero_terminal_receipts_is_observed_zero(self):
        trace, missing, _ = self.extract([
            tool_call_record("call-1", "read_file"),
            tool_receipt_record("call-1", raw_output={"truncated": True}),
        ])
        self.assertEqual(trace["terminal_receipts"], 0)
        self.assertEqual(trace["terminal_truncated_receipts"], 0)
        self.assertNotIn("terminal_truncated_receipts", missing)


if __name__ == "__main__":
    unittest.main()
