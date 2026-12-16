#!/usr/bin/env python3
"""JSON and evidence helpers for run-rust-suite.sh.

This file intentionally uses only the Python standard library.  It parses
Cargo's machine-readable output, validates the scrubbed test environment, and
writes the suite's evidence files; it never invokes Cargo or a test binary.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import os
import re
import stat
import sys
from pathlib import Path
from typing import Any
from urllib.parse import unquote, urlsplit


ALLOWED_ENV = {
    "PATH",
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "SHELL",
    "TERM",
    "USER",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "CARGO_TARGET_DIR",
    "CARGO_PROFILE_DEV_DEBUG",
    "CARGO_TERM_COLOR",
    "NO_COLOR",
    "RG_BIN_PATH",
    "PAGER_BINARY",
    "QIDI_HOME",
    # Required by the runner's default/test-thread controls.  This is the only
    # addition to the documented base allowlist.
    "RUST_TEST_THREADS",
}

REQUIRED_ENV = {
    "PATH",
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "SHELL",
    "TERM",
    "USER",
    "CARGO_TARGET_DIR",
    "CARGO_TERM_COLOR",
    "NO_COLOR",
    "RG_BIN_PATH",
    "PAGER_BINARY",
    "QIDI_HOME",
    "RUST_TEST_THREADS",
}

SMOKE_PACKAGES = {"cf-version", "cf-crash-handler"}
SECRET_NAME_RE = re.compile(
    r"(?:^|_)(?:API_?KEY|KEY|TOKEN|SECRET|PASSWORD|CREDENTIAL)(?:$|_)",
    re.IGNORECASE,
)
TEST_RESULT_RE = re.compile(
    r"test result: (?:ok|FAILED)\. "
    r"(\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out;"
)


def fail(message: str) -> None:
    print(f"suite-json: {message}", file=sys.stderr)
    raise SystemExit(2)


def write_json(path: Path, value: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(
        json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )
    os.replace(temporary, path)


def load_json(path: Path | None) -> Any:
    if path is None or not path.exists():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        fail(f"cannot read JSON {path}: {exc}")


def load_jsonl(path: Path) -> list[dict[str, Any]]:
    if not path.is_file():
        fail(f"Cargo JSON output does not exist: {path}")
    records: list[dict[str, Any]] = []
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError as exc:
        fail(f"cannot read Cargo JSON output {path}: {exc}")
    for line_number, line in enumerate(lines, 1):
        if not line.strip():
            continue
        try:
            value = json.loads(line)
        except json.JSONDecodeError as exc:
            fail(f"invalid Cargo JSON at {path}:{line_number}: {exc}")
        if isinstance(value, dict):
            records.append(value)
    return records


def parse_scalar(value: str) -> Any:
    if value == "true":
        return True
    if value == "false":
        return False
    if value == "null":
        return None
    if re.fullmatch(r"-?\d+", value):
        return int(value)
    return value


def parse_key_values(values: list[str]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for item in values:
        if "=" not in item:
            fail(f"expected key=value, got {item!r}")
        key, value = item.split("=", 1)
        if not key:
            fail(f"empty key in {item!r}")
        if key in result:
            fail(f"duplicate key {key!r}")
        result[key] = parse_scalar(value)
    return result


def package_name(message: dict[str, Any]) -> str:
    """Extract and normalize the package name from a Cargo package ID.

    Cargo emits URL and bare package-ID shapes.  URL forms normally put the
    package name in the final path segment and the version in the fragment.
    Registry URLs may instead put both in the fragment, for example
    ``registry+https://github.com/rust-lang/crates.io-index#serde@1.0.0``.
    Bare forms use either ``@`` or ``#`` before the version.  Only the package
    segment is URL-decoded, and query strings are discarded before validation.
    """
    raw_package_id = message.get("package_id")
    if not isinstance(raw_package_id, str) or not raw_package_id:
        fail(f"unsupported Cargo package_id {raw_package_id!r}: expected a non-empty string")

    package_id = raw_package_id
    expected = (
        "expected path+file://.../<package>#<version>, "
        "registry+https://.../<package>#<version>, "
        "registry+https://...#<package>@<version>, "
        "<package>@<version>, or <package>#<version>"
    )

    try:
        parsed = urlsplit(package_id)
    except ValueError as exc:
        fail(f"unsupported Cargo package_id {package_id!r}: {exc}; {expected}")

    if parsed.scheme in {"path+file", "registry+https"}:
        if parsed.scheme == "path+file":
            valid_prefix = package_id.startswith("path+file://")
        else:
            valid_prefix = package_id.startswith("registry+https://") and bool(parsed.netloc)
        if not valid_prefix:
            fail(f"unsupported Cargo package_id {package_id!r}: malformed URL form; {expected}")
        if not parsed.fragment:
            fail(f"unsupported Cargo package_id {package_id!r}: missing version; {expected}")

        if "@" in parsed.fragment:
            package_segment, version = parsed.fragment.rsplit("@", 1)
            if not version:
                fail(f"unsupported Cargo package_id {package_id!r}: missing version; {expected}")
            package_segment = package_segment.split("?", 1)[0]
        else:
            version = parsed.fragment
            package_segment = parsed.path.rsplit("/", 1)[-1]
        if not version:
            fail(f"unsupported Cargo package_id {package_id!r}: missing version; {expected}")
    elif parsed.scheme or "://" in package_id:
        fail(f"unsupported Cargo package_id {package_id!r}: unsupported URL scheme; {expected}")
    elif "@" in package_id:
        package_segment, version = package_id.rsplit("@", 1)
        if not version:
            fail(f"unsupported Cargo package_id {package_id!r}: missing version; {expected}")
        package_segment = package_segment.split("?", 1)[0]
    elif "#" in package_id:
        package_segment, version = package_id.rsplit("#", 1)
        if not version:
            fail(f"unsupported Cargo package_id {package_id!r}: missing version; {expected}")
        package_segment = package_segment.split("?", 1)[0]
    else:
        fail(f"unsupported Cargo package_id {package_id!r}: missing version; {expected}")

    package = unquote(package_segment)
    if not package or any(character in package for character in "/\\?#@") or any(
        character.isspace() for character in package
    ):
        fail(f"unsupported Cargo package_id {package_id!r}: invalid package segment; {expected}")
    return package


def validate_filters(package: str | None, test: str | None, smoke: bool) -> None:
    """Reject empty filters and ambiguous smoke/filter combinations."""
    if package is not None and package == "":
        fail("--package cannot be empty")
    if test is not None and test == "":
        fail("--test cannot be empty")
    if smoke and (package is not None or test is not None):
        fail("--smoke cannot be combined with --package or --test")


def resolve_path(value: str, repo_root: Path) -> Path:
    path = Path(value)
    if not path.is_absolute():
        path = repo_root / path
    return path.resolve(strict=False)


def cmd_init(args: argparse.Namespace) -> int:
    write_json(Path(args.output), parse_key_values(args.values))
    return 0


def cmd_update(args: argparse.Namespace) -> int:
    path = Path(args.output)
    current = load_json(path)
    if not isinstance(current, dict):
        fail(f"run metadata must be a JSON object: {path}")
    current.update(parse_key_values(args.values))
    write_json(path, current)
    return 0


def cmd_validate_filters(args: argparse.Namespace) -> int:
    validate_filters(args.package, args.test, args.smoke)
    return 0


def cmd_result(args: argparse.Namespace) -> int:
    result = parse_key_values(args.values)
    started = result.get("started_ns")
    finished = result.get("finished_ns")
    if isinstance(started, int) and isinstance(finished, int) and finished >= started:
        result["duration_secs"] = round((finished - started) / 1_000_000_000, 3)
    write_json(Path(args.output), result)
    return 0


def cmd_discover(args: argparse.Namespace) -> int:
    repo_root = Path(args.repo_root).resolve(strict=True)
    rows: list[dict[str, str]] = []
    seen_executables: set[str] = set()
    seen_slugs: set[str] = set()

    for message in load_jsonl(Path(args.cargo_json)):
        if message.get("reason") != "compiler-artifact":
            continue
        profile = message.get("profile") or {}
        if profile.get("test") is not True:
            continue
        executable = message.get("executable")
        if not isinstance(executable, str) or not executable:
            continue
        target = message.get("target") or {}
        kinds = target.get("kind") or []
        if not isinstance(kinds, list) or not kinds:
            continue
        target_name = str(target.get("name", ""))
        if not target_name:
            fail("Cargo test artifact has an empty target name")
        package = package_name(message)

        if args.package and package != args.package:
            continue
        kind_label = "+".join(str(kind) for kind in kinds)
        label = f"{package} --{kind_label} {target_name}"
        if args.test and args.test not in target_name and args.test not in label:
            continue
        if args.smoke and package not in SMOKE_PACKAGES:
            continue

        executable_path = resolve_path(executable, repo_root)
        executable_key = str(executable_path)
        if executable_key in seen_executables:
            continue
        if not executable_path.is_file() or not os.access(executable_path, os.X_OK):
            fail(f"Cargo-reported test executable is missing or not executable: {executable_path}")

        base_slug = re.sub(r"[^A-Za-z0-9._-]+", "-", f"{package}-{kind_label}-{target_name}")
        base_slug = base_slug.strip("-") or "target"
        slug = base_slug
        if slug in seen_slugs:
            digest = hashlib.sha256(executable_key.encode("utf-8")).hexdigest()[:8]
            slug = f"{base_slug}-{digest}"
        counter = 2
        while slug in seen_slugs:
            slug = f"{base_slug}-{counter}"
            counter += 1

        field_values = [slug, package, target_name, kind_label, executable_key, label]
        if any("\t" in value or "\n" in value or "\r" in value for value in field_values):
            fail("Cargo artifact metadata contains a tab or newline")
        rows.append(
            {
                "slug": slug,
                "package": package,
                "target": target_name,
                "kinds": kind_label,
                "executable": executable_key,
                "label": label,
            }
        )
        seen_executables.add(executable_key)
        seen_slugs.add(slug)

    rows.sort(key=lambda row: (row["package"], row["kinds"], row["target"], row["slug"]))
    output = Path(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("w", encoding="utf-8", newline="") as handle:
        writer = csv.writer(handle, delimiter="\t", lineterminator="\n")
        for row in rows:
            writer.writerow(
                [
                    row["slug"],
                    row["package"],
                    row["target"],
                    row["kinds"],
                    row["executable"],
                    row["label"],
                ]
            )
    print(len(rows))
    return 0


def cmd_pager_artifact(args: argparse.Namespace) -> int:
    repo_root = Path(args.repo_root).resolve(strict=True)
    expected = Path(args.expected_path).resolve(strict=False)
    matches: list[tuple[dict[str, Any], Path]] = []
    for message in load_jsonl(Path(args.cargo_json)):
        if message.get("reason") != "compiler-artifact":
            continue
        target = message.get("target") or {}
        if target.get("name") != "qidi" or "bin" not in (target.get("kind") or []):
            continue
        if package_name(message) != "cf-pager-bin":
            continue
        executable = message.get("executable")
        if not isinstance(executable, str) or not executable:
            continue
        matches.append((message, resolve_path(executable, repo_root)))

    if not matches:
        fail("Cargo did not emit a cf-pager-bin qidi binary artifact")
    message, executable = matches[-1]
    if executable != expected:
        fail(f"Cargo built qidi at {executable}, expected {expected}")
    if not executable.is_file() or not os.access(executable, os.X_OK):
        fail(f"Cargo-reported qidi binary is missing or not executable: {executable}")

    target = message.get("target") or {}
    write_json(
        Path(args.output),
        {
            "path": str(executable),
            "package": "cf-pager-bin",
            "target": "qidi",
            "kinds": target.get("kind") or [],
            "fresh": bool(message.get("fresh", False)),
            "features": message.get("features") or [],
        },
    )
    return 0


def cmd_check_env(args: argparse.Namespace) -> int:
    try:
        raw = Path(args.env_file).read_bytes()
    except OSError as exc:
        fail(f"cannot read environment probe {args.env_file}: {exc}")

    names: list[str] = []
    malformed: list[int] = []
    for index, item in enumerate(raw.split(b"\0")):
        if not item:
            continue
        if b"=" not in item:
            # Record only the position.  The malformed bytes may themselves be
            # a secret value, so they must never reach evidence files.
            malformed.append(index)
            continue
        key = item.split(b"=", 1)[0].decode("utf-8", errors="replace")
        names.append(key)

    unique = set(names)
    unexpected = sorted(unique - ALLOWED_ENV)
    missing = sorted(REQUIRED_ENV - unique)
    secret_like = sorted(name for name in unique if SECRET_NAME_RE.search(name))
    duplicates = sorted({name for name in names if names.count(name) > 1})
    ok = not (unexpected or missing or secret_like or duplicates or malformed)
    report = {
        "ok": ok,
        "allowed": sorted(ALLOWED_ENV),
        "variables": sorted(unique),
        "unexpected": unexpected,
        "missing_required": missing,
        "secret_like": secret_like,
        "duplicates": duplicates,
        "malformed": malformed,
        "smoke": bool(args.smoke),
    }
    write_json(Path(args.output), report)
    if not ok:
        if unexpected:
            print(f"suite-json: unexpected environment variables: {', '.join(unexpected)}", file=sys.stderr)
        if missing:
            print(f"suite-json: missing required environment variables: {', '.join(missing)}", file=sys.stderr)
        if secret_like:
            print(f"suite-json: secret-like environment variables survived: {', '.join(secret_like)}", file=sys.stderr)
        if duplicates:
            print(f"suite-json: duplicate environment variables: {', '.join(duplicates)}", file=sys.stderr)
        if malformed:
            print(
                "suite-json: malformed environment entries at indexes: "
                + ", ".join(str(index) for index in malformed),
                file=sys.stderr,
            )
        return 1
    return 0


def stat_fields(value: os.stat_result) -> list[int]:
    return [
        value.st_dev,
        value.st_ino,
        value.st_mode,
        value.st_nlink,
        value.st_uid,
        value.st_gid,
        value.st_size,
        value.st_mtime_ns,
        value.st_ctime_ns,
    ]


def cmd_snapshot(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve(strict=True)
    excludes = [Path(value).resolve(strict=False) for value in args.exclude]

    def is_excluded(path: Path) -> bool:
        return any(path == excluded or excluded in path.parents for excluded in excludes)

    if is_excluded(root):
        fail(f"snapshot root {root} is excluded by the requested exclusions")

    entries: dict[str, list[int]] = {}
    errors: list[str] = []
    stack = [root]
    while stack:
        current = stack.pop()
        relative = "." if current == root else str(current.relative_to(root))
        try:
            current_stat = os.lstat(current)
        except OSError as exc:
            errors.append(f"lstat {current}: {exc}")
            continue
        entries[relative] = stat_fields(current_stat)
        if not stat.S_ISDIR(current_stat.st_mode):
            continue
        try:
            with os.scandir(current) as iterator:
                children = [Path(entry.path) for entry in iterator]
        except OSError as exc:
            errors.append(f"scandir {current}: {exc}")
            continue
        for child in children:
            if is_excluded(child):
                continue
            try:
                child_stat = os.lstat(child)
            except OSError as exc:
                errors.append(f"lstat {child}: {exc}")
                continue
            child_relative = str(child.relative_to(root))
            entries[child_relative] = stat_fields(child_stat)
            if stat.S_ISDIR(child_stat.st_mode):
                stack.append(child)

    report = {
        "ok": not errors,
        "root": str(root),
        "excluded": [str(path) for path in excludes],
        "entry_count": len(entries),
        "entries": entries,
        "errors": errors,
    }
    write_json(Path(args.output), report)
    if errors:
        print(f"suite-json: real-home snapshot incomplete for {root}: {len(errors)} error(s)", file=sys.stderr)
        return 1
    return 0


def cmd_compare(args: argparse.Namespace) -> int:
    before = load_json(Path(args.before))
    after = load_json(Path(args.after))
    if not isinstance(before, dict) or not isinstance(after, dict):
        fail("snapshot files must contain JSON objects")
    if not before.get("ok") or not after.get("ok"):
        fail("cannot compare incomplete real-home snapshots")
    before_root = before.get("root")
    after_root = after.get("root")
    if not isinstance(before_root, str) or not isinstance(after_root, str) or before_root != after_root:
        fail(
            "snapshot root mismatch: "
            f"before={before_root!r}, after={after_root!r}"
        )
    before_entries = before.get("entries") or {}
    after_entries = after.get("entries") or {}
    changes: list[dict[str, Any]] = []
    for relative in sorted(set(before_entries) | set(after_entries)):
        old = before_entries.get(relative)
        new = after_entries.get(relative)
        if old != new:
            changes.append({"path": relative, "before": old, "after": new})
    unchanged = not changes
    report = {
        "ok": unchanged,
        "unchanged": unchanged,
        "roots": [before_root, after_root],
        "before_entry_count": before.get("entry_count", len(before_entries)),
        "after_entry_count": after.get("entry_count", len(after_entries)),
        "change_count": len(changes),
        "changes": changes,
    }
    write_json(Path(args.output), report)
    if unchanged:
        print(f"real-home metadata unchanged: {before.get('root')}")
        return 0
    print(
        f"real-home metadata changed: {before.get('root')} ({len(changes)} change(s))",
        file=sys.stderr,
    )
    return 1


def parse_test_counts(log_path: Path) -> dict[str, int] | None:
    try:
        text = log_path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    matches = list(TEST_RESULT_RE.finditer(text))
    if not matches:
        return None
    totals = {
        "passed": 0,
        "failed": 0,
        "ignored": 0,
        "measured": 0,
        "filtered_out": 0,
    }
    for match in matches:
        totals["passed"] += int(match.group(1))
        totals["failed"] += int(match.group(2))
        totals["ignored"] += int(match.group(3))
        totals["measured"] += int(match.group(4))
        totals["filtered_out"] += int(match.group(5))
    return totals


def cmd_record(args: argparse.Namespace) -> int:
    record = parse_key_values(args.values)
    slug = str(record.get("slug", ""))
    if not re.fullmatch(r"[A-Za-z0-9._-]+", slug):
        fail(f"unsafe target slug {slug!r}")
    started = record.get("started_ns")
    finished = record.get("finished_ns")
    if isinstance(started, int) and isinstance(finished, int) and finished >= started:
        record["duration_secs"] = round((finished - started) / 1_000_000_000, 3)
    else:
        record["duration_secs"] = 0.0
    log_value = record.get("log")
    record["test_counts"] = parse_test_counts(Path(str(log_value))) if log_value else None
    write_json(Path(args.output_dir) / f"{slug}.json", record)
    print(f"{record['duration_secs']:.1f}")
    return 0


def read_tsv_targets(path: Path) -> list[dict[str, str]]:
    targets: list[dict[str, str]] = []
    with path.open("r", encoding="utf-8", newline="") as handle:
        reader = csv.reader(handle, delimiter="\t")
        for row in reader:
            if len(row) != 6:
                fail(f"malformed target row in {path}: {row!r}")
            slug, package, target, kinds, executable, label = row
            targets.append(
                {
                    "slug": slug,
                    "package": package,
                    "target": target,
                    "kinds": kinds,
                    "executable": executable,
                    "label": label,
                    "status": "listed",
                }
            )
    return targets


def cmd_finalize(args: argparse.Namespace) -> int:
    metadata = load_json(Path(args.metadata))
    if not isinstance(metadata, dict):
        fail("run metadata must be a JSON object")
    build = load_json(Path(args.build_result) if args.build_result else None)
    pager = load_json(Path(args.pager_result) if args.pager_result else None)
    infra = load_json(Path(args.infra_result) if args.infra_result else None)

    targets: list[dict[str, Any]] = []
    if args.records_dir and Path(args.records_dir).is_dir():
        for path in sorted(Path(args.records_dir).glob("*.json")):
            value = load_json(path)
            if isinstance(value, dict):
                targets.append(value)
    if not targets and args.targets_tsv and Path(args.targets_tsv).is_file() and args.status == "listed":
        targets = read_tsv_targets(Path(args.targets_tsv))
    targets.sort(key=lambda value: (value.get("index", 0), value.get("slug", "")))

    status_counts = {
        "total": len(targets),
        "passed": 0,
        "failed": 0,
        "timed_out": 0,
        "infra_fail": 0,
        "listed": 0,
    }
    test_totals = {"passed": 0, "failed": 0, "ignored": 0, "measured": 0, "filtered_out": 0}
    for target in targets:
        target_status = str(target.get("status", "unknown"))
        if target_status in status_counts:
            status_counts[target_status] += 1
        counts = target.get("test_counts")
        if isinstance(counts, dict):
            for key in test_totals:
                value = counts.get(key)
                if isinstance(value, int):
                    test_totals[key] += value

    effective_status = args.status
    effective_exit_code = args.exit_code
    if effective_status in {"passed", "listed"} and (
        status_counts["failed"] or status_counts["timed_out"] or status_counts["infra_fail"]
    ):
        effective_status = "failed"
        effective_exit_code = effective_exit_code or 1
    if effective_status == "passed" and test_totals["failed"]:
        effective_status = "failed"
        effective_exit_code = effective_exit_code or 1
    if effective_status in {"build_failed", "infra_failed"}:
        effective_exit_code = 2

    finished_ns = args.finished_ns
    duration_secs = None
    started_ns = metadata.get("started_ns")
    if isinstance(started_ns, int) and finished_ns >= started_ns:
        duration_secs = round((finished_ns - started_ns) / 1_000_000_000, 3)

    environment_reports = []
    for value in args.environment_report or []:
        report = load_json(Path(value))
        if report is not None:
            environment_reports.append(report)

    smoke_reports = []
    for value in args.smoke_report or []:
        report = load_json(Path(value))
        if report is not None:
            smoke_reports.append(report)

    hostile_variables = [
        value for value in str(metadata.get("hostile_variables", "")).split(",") if value
    ]
    summary = {
        "schema_version": 1,
        "status": effective_status,
        "exit_code": effective_exit_code,
        "started_at": metadata.get("started_at"),
        "finished_at": args.finished_at,
        "duration_secs": duration_secs,
        "repository": metadata.get("repo_root"),
        "git": {
            "head": metadata.get("git_head"),
            "short_head": metadata.get("git_short_head"),
            "dirty": bool(metadata.get("git_dirty", False)),
            "allow_dirty": bool(metadata.get("allow_dirty", False)),
        },
        "toolchain": {
            "cargo": metadata.get("cargo_version"),
            "rustc": metadata.get("rustc_version"),
        },
        "configuration": {
            "output_dir": metadata.get("output_dir"),
            "temp_root": metadata.get("temp_root"),
            "target_dir": metadata.get("target_dir"),
            "test_threads": metadata.get("test_threads"),
            "timeout_secs": metadata.get("timeout_secs"),
            "package": metadata.get("package") or None,
            "test_filter": metadata.get("test_filter") or None,
            "discovered_count": metadata.get("discovered_count"),
            "smoke": bool(metadata.get("smoke", False)),
            "list_only": bool(metadata.get("list", False)),
        },
        "environment": {
            "allowlist": sorted(ALLOWED_ENV),
            "reports": environment_reports,
        },
        "smoke": {
            "enabled": bool(metadata.get("smoke", False)),
            "hostile_variables": hostile_variables,
            "real_home_reports": smoke_reports,
        },
        "build": build,
        "pager": pager,
        "infra": infra,
        "totals": {
            "targets": status_counts,
            "tests": test_totals,
        },
        "targets": targets,
    }
    write_json(Path(args.summary), summary)
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    init = subparsers.add_parser("init")
    init.add_argument("output")
    init.add_argument("values", nargs="+")
    init.set_defaults(func=cmd_init)

    update = subparsers.add_parser("update")
    update.add_argument("output")
    update.add_argument("values", nargs="+")
    update.set_defaults(func=cmd_update)

    validate = subparsers.add_parser("validate-filters")
    validate.add_argument("--package")
    validate.add_argument("--test")
    validate.add_argument("--smoke", action="store_true")
    validate.set_defaults(func=cmd_validate_filters)

    result = subparsers.add_parser("result")
    result.add_argument("output")
    result.add_argument("values", nargs="+")
    result.set_defaults(func=cmd_result)

    discover = subparsers.add_parser("discover")
    discover.add_argument("cargo_json")
    discover.add_argument("repo_root")
    discover.add_argument("output")
    discover.add_argument("--package")
    discover.add_argument("--test")
    discover.add_argument("--smoke", action="store_true")
    discover.set_defaults(func=cmd_discover)

    pager = subparsers.add_parser("pager-artifact")
    pager.add_argument("cargo_json")
    pager.add_argument("repo_root")
    pager.add_argument("expected_path")
    pager.add_argument("output")
    pager.set_defaults(func=cmd_pager_artifact)

    check_env = subparsers.add_parser("check-env")
    check_env.add_argument("env_file")
    check_env.add_argument("output")
    check_env.add_argument("--smoke", action="store_true")
    check_env.set_defaults(func=cmd_check_env)

    snapshot = subparsers.add_parser("snapshot")
    snapshot.add_argument("root")
    snapshot.add_argument("output")
    snapshot.add_argument("exclude", nargs="*")
    snapshot.set_defaults(func=cmd_snapshot)

    compare = subparsers.add_parser("compare")
    compare.add_argument("before")
    compare.add_argument("after")
    compare.add_argument("output")
    compare.set_defaults(func=cmd_compare)

    record = subparsers.add_parser("record")
    record.add_argument("output_dir")
    record.add_argument("values", nargs="+")
    record.set_defaults(func=cmd_record)

    finalize = subparsers.add_parser("finalize")
    finalize.add_argument("--summary", required=True)
    finalize.add_argument("--metadata", required=True)
    finalize.add_argument("--records-dir")
    finalize.add_argument("--targets-tsv")
    finalize.add_argument("--build-result")
    finalize.add_argument("--pager-result")
    finalize.add_argument("--infra-result")
    finalize.add_argument("--smoke-report", action="append", default=[])
    finalize.add_argument("--environment-report", action="append", default=[])
    finalize.add_argument("--status", required=True)
    finalize.add_argument("--exit-code", required=True, type=int)
    finalize.add_argument("--finished-at", required=True)
    finalize.add_argument("--finished-ns", required=True, type=int)
    finalize.set_defaults(func=cmd_finalize)

    return parser


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    return int(args.func(args))


if __name__ == "__main__":
    raise SystemExit(main())
