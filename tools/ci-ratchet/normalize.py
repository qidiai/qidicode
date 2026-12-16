#!/usr/bin/env python3
"""Normalize raw fmt / clippy / deny output into stable ratchet fingerprints.

Called by collect.sh; never run directly by check.sh (which has no toolchain
dependency). Each output line is a deterministic, machine-diffable item:

  fmt|<relpath>|<sha256 of +/- delta lines>
  clippy|<lint-or-code>|<relpath>|<message>
  deny|<code>|<crate@version or ->|<detail>

Line numbers and absolute workspace paths are deliberately dropped so that
unrelated edits do not churn the baseline.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import sys


def normalize_path(raw: str, roots: list[str]) -> str:
    p = raw.replace("\\", "/")
    if p.startswith("//?/"):
        p = p[4:]
    for root in roots:
        if not root:
            continue
        r = root.replace("\\", "/").rstrip("/")
        if r and r in p:
            idx = p.find(r)
            p = p[idx + len(r):].lstrip("/")
            break
    if p.startswith("./"):
        p = p[2:]
    return p or "-"


def one_line(text: str) -> str:
    return re.sub(r"\s+", " ", text).strip()


def normalize_fmt(raw_file: str, roots: list[str]) -> int:
    path = ""
    delta_lines: list[str] = []
    header_re = re.compile(r"^Diff in (.*):\d+:$")
    saw_hunk = False

    def emit() -> None:
        nonlocal saw_hunk
        if not path:
            return
        payload = ("\n".join(delta_lines) + "\n").encode("utf-8")
        digest = hashlib.sha256(payload).hexdigest()
        print(f"fmt|{path}|{digest}")
        saw_hunk = True

    with open(raw_file, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.rstrip("\r\n")
            m = header_re.match(line)
            if m:
                emit()
                path = normalize_path(m.group(1), roots)
                delta_lines = []
                continue
            if path and (line.startswith("+") or line.startswith("-")):
                delta_lines.append(line)
    emit()

    if not saw_hunk:
        # A clean tree produces no "Diff in" hunk at all; that is valid.
        return 0
    return 0


def normalize_clippy(raw_file: str, roots: list[str]) -> int:
    saw_event = False
    with open(raw_file, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            if "reason" in obj:
                saw_event = True
            if obj.get("reason") != "compiler-message":
                continue
            msg = obj.get("message") or {}
            level = msg.get("level")
            if level not in ("warning", "error"):
                continue
            code_obj = msg.get("code")
            code = code_obj.get("code") if isinstance(code_obj, dict) else None
            if not code:
                continue
            spans = msg.get("spans") or []
            primary = None
            for span in spans:
                if span.get("is_primary"):
                    primary = span
                    break
            if primary is None and spans:
                primary = spans[0]
            file_name = primary.get("file_name", "-") if isinstance(primary, dict) else "-"
            rel = normalize_path(str(file_name), roots)
            if ".cargo/registry/" in rel or "/registry/src/" in rel:
                continue
            message = one_line(str(msg.get("message") or ""))
            print(f"clippy|{code}|{rel}|{message}")

    if not saw_event:
        print("normalize.py: clippy raw output contained no cargo JSON events", file=sys.stderr)
        return 3
    return 0


def normalize_deny(raw_file: str, roots: list[str]) -> int:
    saw_event = False
    with open(raw_file, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            typ = obj.get("type")
            if typ in ("diagnostic", "summary"):
                saw_event = True
            if typ != "diagnostic":
                continue
            fields = obj.get("fields") or {}
            code = str(fields.get("code") or "")
            graphs = fields.get("graphs") or []
            krate = "-"
            if graphs:
                kobj = (graphs[0] or {}).get("Krate") or {}
                name = kobj.get("name")
                version = kobj.get("version")
                if name:
                    krate = f"{name}@{version}" if version else str(name)

            labels = fields.get("labels") or []

            def first_label_span() -> str:
                if not labels:
                    return ""
                span = labels[0].get("span", "") if isinstance(labels[0], dict) else ""
                return one_line(str(span))

            advisory = fields.get("advisory") or {}
            message = one_line(str(fields.get("message") or ""))
            if isinstance(advisory, dict) and advisory.get("id"):
                detail = str(advisory["id"])
            elif code == "rejected":
                detail = first_label_span() or message
            elif code in ("duplicate", "license-not-encountered"):
                detail = first_label_span() or message
            else:
                detail = message or first_label_span() or "-"

            print(f"deny|{code}|{krate}|{detail}")

    if not saw_event:
        print("normalize.py: deny raw output contained no JSON events", file=sys.stderr)
        return 3
    return 0


def main() -> int:
    if len(sys.argv) < 4:
        print(
            "usage: normalize.py <fmt|clippy|deny> <raw-file> <root> [root-m]",
            file=sys.stderr,
        )
        return 2
    kind = sys.argv[1]
    raw_file = sys.argv[2]
    roots = [a for a in sys.argv[3:] if a]
    if not os.path.isfile(raw_file):
        print(f"normalize.py: raw file not found: {raw_file}", file=sys.stderr)
        return 2
    if kind == "fmt":
        return normalize_fmt(raw_file, roots)
    if kind == "clippy":
        return normalize_clippy(raw_file, roots)
    if kind == "deny":
        return normalize_deny(raw_file, roots)
    print(f"normalize.py: unknown kind {kind}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
