#!/usr/bin/env python3
"""Unit tests for the Rust suite runner's JSON helpers."""

from __future__ import annotations

import argparse
import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

import suite_json


class PackageNameTests(unittest.TestCase):
    def test_supported_package_id_formats(self) -> None:
        cases = {
            "path+file:///work/cf-version#0.2.0-dev": "cf-version",
            "registry+https://github.com/rust-lang/crates.io-index/serde#1.0.0": "serde",
            "registry+https://github.com/rust-lang/crates.io-index#serde@1.0.0": "serde",
            "serde@1.0.0": "serde",
            "serde#1.0.0": "serde",
        }
        for package_id, expected in cases.items():
            with self.subTest(package_id=package_id):
                self.assertEqual(package_name(package_id), expected)

    def test_url_forms_strip_query_and_decode_package_segment(self) -> None:
        cases = {
            "path+file:///work/cf%2Dversion?mode=test#0.2.0-dev": "cf-version",
            "registry+https://example.invalid/index/serde%5Fjson?download=1#1.0.0": "serde_json",
        }
        for package_id, expected in cases.items():
            with self.subTest(package_id=package_id):
                self.assertEqual(package_name(package_id), expected)

    def test_bare_forms_strip_query_and_decode_package_segment(self) -> None:
        cases = {
            "serde%2Djson?feature=derive@1.0.0": "serde-json",
            "serde%2Djson?feature=derive#1.0.0": "serde-json",
        }
        for package_id, expected in cases.items():
            with self.subTest(package_id=package_id):
                self.assertEqual(package_name(package_id), expected)

    def test_unsupported_package_ids_fail_clearly(self) -> None:
        cases = (
            "",
            "serde",
            "path+file:///work/cf-version",
            "registry+https://example.invalid/index/serde",
            "git+https://example.invalid/repo#revision",
            "#1.0.0",
            "serde@",
            "serde#",
            "path+file:///work/#1.0.0",
            "registry+https:///serde#1.0.0",
            "path+file:///work/cf%2Fversion#1.0.0",
        )
        for package_id in cases:
            with self.subTest(package_id=package_id):
                stderr = io.StringIO()
                with redirect_stderr(stderr), self.assertRaises(SystemExit) as raised:
                    package_name(package_id)
                self.assertEqual(raised.exception.code, 2)
                self.assertIn("unsupported Cargo package_id", stderr.getvalue())
                self.assertIn(repr(package_id), stderr.getvalue())

    def test_missing_package_id_fails_clearly(self) -> None:
        for message in ({}, {"package_id": None}, {"package_id": 123}):
            with self.subTest(message=message):
                stderr = io.StringIO()
                with redirect_stderr(stderr), self.assertRaises(SystemExit) as raised:
                    suite_json.package_name(message)
                self.assertEqual(raised.exception.code, 2)
                self.assertIn("unsupported Cargo package_id", stderr.getvalue())


class FilterValidationTests(unittest.TestCase):
    def test_empty_filters_are_rejected(self) -> None:
        cases = (
            ("", None, "--package cannot be empty"),
            (None, "", "--test cannot be empty"),
        )
        for package, test, message in cases:
            with self.subTest(package=package, test=test):
                stderr = io.StringIO()
                with redirect_stderr(stderr), self.assertRaises(SystemExit) as raised:
                    suite_json.validate_filters(package, test, False)
                self.assertEqual(raised.exception.code, 2)
                self.assertIn(message, stderr.getvalue())

    def test_smoke_rejects_either_filter(self) -> None:
        for package, test in (("serde", None), (None, "leader")):
            with self.subTest(package=package, test=test):
                stderr = io.StringIO()
                with redirect_stderr(stderr), self.assertRaises(SystemExit) as raised:
                    suite_json.validate_filters(package, test, True)
                self.assertEqual(raised.exception.code, 2)
                self.assertIn("--smoke cannot be combined", stderr.getvalue())

    def test_valid_filter_combinations_pass(self) -> None:
        suite_json.validate_filters(None, None, False)
        suite_json.validate_filters("serde", "leader", False)
        suite_json.validate_filters(None, None, True)


class CompareTests(unittest.TestCase):
    def write_snapshot(
        self,
        path: Path,
        root: str,
        entries: dict[str, list[int]],
    ) -> None:
        path.write_text(
            json.dumps(
                {
                    "ok": True,
                    "root": root,
                    "entry_count": len(entries),
                    "entries": entries,
                    "errors": [],
                }
            ),
            encoding="utf-8",
        )

    def compare(
        self,
        before: Path,
        after: Path,
        output: Path,
    ) -> int:
        args = argparse.Namespace(
            before=str(before),
            after=str(after),
            output=str(output),
        )
        with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            return suite_json.cmd_compare(args)

    def test_mismatched_roots_are_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            before = root / "before.json"
            after = root / "after.json"
            output = root / "compare.json"
            self.write_snapshot(before, "/tmp/home-a", {".": [1]})
            self.write_snapshot(after, "/tmp/home-b", {".": [1]})
            stderr = io.StringIO()
            args = argparse.Namespace(
                before=str(before),
                after=str(after),
                output=str(output),
            )
            with redirect_stderr(stderr), self.assertRaises(SystemExit) as raised:
                suite_json.cmd_compare(args)
            self.assertEqual(raised.exception.code, 2)
            self.assertIn("snapshot root mismatch", stderr.getvalue())
            self.assertFalse(output.exists())

    def test_unchanged_snapshot_sets_ok_true(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            before = root / "before.json"
            after = root / "after.json"
            output = root / "compare.json"
            self.write_snapshot(before, "/tmp/home", {".": [1], "file": [2]})
            self.write_snapshot(after, "/tmp/home", {".": [1], "file": [2]})
            self.assertEqual(self.compare(before, after, output), 0)
            report = json.loads(output.read_text(encoding="utf-8"))
            self.assertTrue(report["ok"])
            self.assertTrue(report["unchanged"])

    def test_changed_snapshot_sets_ok_false(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            before = root / "before.json"
            after = root / "after.json"
            output = root / "compare.json"
            self.write_snapshot(before, "/tmp/home", {".": [1], "file": [2]})
            self.write_snapshot(after, "/tmp/home", {".": [1], "file": [3]})
            self.assertEqual(self.compare(before, after, output), 1)
            report = json.loads(output.read_text(encoding="utf-8"))
            self.assertFalse(report["ok"])
            self.assertFalse(report["unchanged"])
            self.assertEqual(report["change_count"], 1)


class TestCountTests(unittest.TestCase):
    def test_all_libtest_result_lines_are_summed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            log = Path(temporary) / "tests.log"
            log.write_text(
                "test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 3 filtered out;\n"
                "test result: FAILED. 1 passed; 2 failed; 4 ignored; 5 measured; 6 filtered out;\n",
                encoding="utf-8",
            )
            self.assertEqual(
                suite_json.parse_test_counts(log),
                {
                    "passed": 3,
                    "failed": 2,
                    "ignored": 5,
                    "measured": 5,
                    "filtered_out": 9,
                },
            )


class SummaryAggregationTests(unittest.TestCase):
    def test_finalize_sums_targets_and_records_git_state(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            records = root / "records"
            records.mkdir()
            metadata = root / "metadata.json"
            metadata.write_text(
                json.dumps(
                    {
                        "started_ns": 0,
                        "started_at": "2026-01-01T00:00:00Z",
                        "repo_root": "/repo",
                        "git_head": "a" * 40,
                        "git_short_head": "aaaaaaa",
                        "git_dirty": True,
                        "allow_dirty": True,
                    }
                ),
                encoding="utf-8",
            )
            target_records = (
                {
                    "index": 1,
                    "slug": "first",
                    "status": "passed",
                    "test_counts": {
                        "passed": 2,
                        "failed": 0,
                        "ignored": 1,
                        "measured": 0,
                        "filtered_out": 3,
                    },
                },
                {
                    "index": 2,
                    "slug": "second",
                    "status": "failed",
                    "test_counts": {
                        "passed": 1,
                        "failed": 1,
                        "ignored": 4,
                        "measured": 5,
                        "filtered_out": 6,
                    },
                },
            )
            for target in target_records:
                (records / f"{target['slug']}.json").write_text(
                    json.dumps(target),
                    encoding="utf-8",
                )

            summary = root / "summary.json"
            args = argparse.Namespace(
                summary=str(summary),
                metadata=str(metadata),
                records_dir=str(records),
                targets_tsv=None,
                build_result=None,
                pager_result=None,
                infra_result=None,
                smoke_report=[],
                environment_report=[],
                status="passed",
                exit_code=0,
                finished_at="2026-01-01T00:00:01Z",
                finished_ns=1_000_000_000,
            )
            self.assertEqual(suite_json.cmd_finalize(args), 0)
            report = json.loads(summary.read_text(encoding="utf-8"))
            self.assertEqual(report["status"], "failed")
            self.assertEqual(report["exit_code"], 1)
            self.assertEqual(report["totals"]["targets"]["passed"], 1)
            self.assertEqual(report["totals"]["targets"]["failed"], 1)
            self.assertEqual(
                report["totals"]["tests"],
                {
                    "passed": 3,
                    "failed": 1,
                    "ignored": 5,
                    "measured": 5,
                    "filtered_out": 9,
                },
            )
            self.assertEqual(report["git"]["head"], "a" * 40)
            self.assertTrue(report["git"]["dirty"])
            self.assertTrue(report["git"]["allow_dirty"])


class EnvironmentRedactionTests(unittest.TestCase):
    def test_reports_never_include_environment_values_or_malformed_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            env_file = root / "env.raw"
            report_file = root / "env.json"
            raw = b"".join(
                f"{name}=value-for-{name}\0".encode("utf-8")
                for name in sorted(suite_json.REQUIRED_ENV)
            )
            raw += b"CODELY_PROXY_API_KEY=super-secret-value\0MALFORMED_SECRET_VALUE\0"
            env_file.write_bytes(raw)
            args = argparse.Namespace(
                env_file=str(env_file),
                output=str(report_file),
                smoke=True,
            )
            with redirect_stderr(io.StringIO()):
                self.assertEqual(suite_json.cmd_check_env(args), 1)
            serialized = report_file.read_text(encoding="utf-8")
            self.assertNotIn("super-secret-value", serialized)
            self.assertNotIn("MALFORMED_SECRET_VALUE", serialized)
            self.assertNotIn("value-for-", serialized)
            self.assertIn("CODELY_PROXY_API_KEY", serialized)


def package_name(package_id: str) -> str:
    return suite_json.package_name({"package_id": package_id})


if __name__ == "__main__":
    unittest.main()
