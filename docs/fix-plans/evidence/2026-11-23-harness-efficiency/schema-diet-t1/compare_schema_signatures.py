#!/usr/bin/env python3
"""Compare Tool schema diet T1 before/after structural signatures.

Usage: python compare_schema_signatures.py BEFORE.json AFTER.json BASELINE.json
The baseline is cf-agent/tests/data/defs_signature.json ("tools" member).
"""
import json
import sys
from pathlib import Path


def sig_node(node):
    out = {}
    if isinstance(node, dict):
        if "type" in node:
            out["type"] = node["type"]
        if "enum" in node:
            out["enum"] = node["enum"]
        if isinstance(node.get("required"), list):
            out["required"] = sorted(node["required"], key=lambda x: str(x))
        if isinstance(node.get("properties"), dict):
            out["properties"] = {
                k: sig_node(node["properties"][k])
                for k in sorted(node["properties"])
            }
        if "items" in node:
            items = node["items"]
            out["items"] = (
                [sig_node(x) for x in items]
                if isinstance(items, list)
                else sig_node(items)
            )
    return out


def signature(path):
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    return {
        x["function"]["name"]: sig_node(x["function"]["parameters"])
        for x in data
    }


def main():
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    before = signature(sys.argv[1])
    after = signature(sys.argv[2])
    baseline = json.loads(Path(sys.argv[3]).read_text(encoding="utf-8"))["tools"]
    result = {
        "before_tools": len(before),
        "after_tools": len(after),
        "baseline_tools": len(baseline),
        "before_equals_after": before == after,
        "after_equals_baseline": after == baseline,
    }
    print(json.dumps(result, indent=2))
    if not (before == after == baseline):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
