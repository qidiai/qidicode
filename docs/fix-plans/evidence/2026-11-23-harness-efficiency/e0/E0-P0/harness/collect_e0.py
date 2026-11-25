#!/usr/bin/env python3
"""Read-only collector for the isolated E0 run/evidence trees.

Inputs are limited to the --run-root tree, the --evidence-root tree, and the
exact per-task pristine manifest named by the E0 plan. Session discovery is
limited to each run's own qidi-home/sessions directory; real user sessions are
never scanned. The only write is --out.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import Any

RUN_RE = re.compile(
    r"^(?P<arm>E0-BASE|E0-P0|E1-CONTROL|E1-B|E2|E0-ROUND-SMOKE|E0-TOOL-STAGE-SMOKE|E0-PROGRESS-SMOKE)-(?P<task>T-TEST|T-SYMBOL|T-FEATURE)-r(?P<rep>\d+)$"
)
TERMINAL_STATUSES = {"completed", "failed", "cancelled"}
CAPABILITY_MODES = {"read-only", "read-write", "execute", "all"}
CAPABILITY_MODE_SOURCE = "declared_top_level_e0_actor"
FALLBACK_INSTRUMENTATION_COMPLETE = "complete-v1"
COMPACTION_INSTRUMENTATION_COMPLETE = "complete-v1"
COMPACTION_USAGE_SOURCE_NONE = "none"
TERMINAL_TRUNCATION_OUTPUT_MARKER = "... (output truncated) ..."
TERMINAL_TRUNCATION_LINE_MARKER = "\n... (truncated)"
NULL_TOTALS = {
    "input_tokens": None,
    "cached_input_tokens": None,
    "output_tokens": None,
    "total_tokens": None,
}
USAGE_KEYS = {
    "input_tokens": "inputTokens",
    "cached_input_tokens": "cachedReadTokens",
    "output_tokens": "outputTokens",
    "total_tokens": "totalTokens",
}
CLI_USAGE_KEYS = {
    "input_tokens": "input_tokens",
    "cached_input_tokens": "cache_read_input_tokens",
    "output_tokens": "output_tokens",
    "total_tokens": "total_tokens",
}
COST_DETAIL_EVENT = "harness.task.cost.detail"
COST_METRICS_EVENT = "harness.task.cost.sampler_metrics"
COST_METRICS_SOURCE = "cf_sampler.metrics.attempts"
COST_METRICS_PROVENANCE = "sampler_turn.rs:run_turn_via_sampler"
FALLBACK_PHASE = "fallback"
COMPACTION_PHASE = "compaction"
# The compaction raw-stream path never joins provider usage, so its only figure
# is the payload-tap estimate. It is reported separately and must never be
# summed into the provider-truth totals.
COMPACTION_USAGE_SOURCE = "estimate"
# Closed terminal-state outcome vocabulary of a compaction detail, mirrored from
# the production emitter (cost_events_compaction.rs): the event is written after
# the request settled, so `ok` means the summarizer produced a non-empty summary,
# `error` means the request failed and `cancelled` means the request was
# cancelled after settling. A failed or cancelled request still counts as cost.
COMPACTION_OUTCOMES = {"ok", "error", "cancelled"}
# A compaction whose request never established a usage stream (failed or
# cancelled before that point) reports `usage_source` null with an all-null
# usage block instead of an estimate. `ok` is never legal in that shape: a
# successful request must always carry the payload-tap estimate.
COMPACTION_NULL_USAGE_OUTCOMES = frozenset({"error", "cancelled"})
# Run-level usage-source summary: every compaction estimated, every compaction
# null, or both shapes in one run.
COMPACTION_USAGE_SOURCE_MIXED = "mixed"
COMPACTION_ROUND_PREFIX = "round:"
# Round linkage accounting for the compaction phase: a compaction whose
# parent_request_id is null opens no round, so the linkage is only partially
# observable; "observed" means every compaction named its parent request.
COMPACTION_ROUND_ACCOUNTING_MISSING_PARENT = "missing_parent"
COMPACTION_ROUND_ACCOUNTING_OBSERVED = "observed"
# No compaction event at all, or one the parser rejected: the linkage is simply
# not observable and must never be read as "every compaction had a parent".
COMPACTION_ROUND_ACCOUNTING_UNAVAILABLE = "unavailable"
# The closed rework vocabulary mirrored from the production emitter
# (cost_events_recovery.rs): exactly one legal reason code per rework_kind. A
# new recovery path must add its pair here; the collector never infers one.
REWORK_KIND_REASONS = {
    "compaction_resubmit": "context_length",
    "auth_refresh_resubmit": "auth_401",
}
ROUND_ACCOUNTING_DISPATCH = "dispatch_observed"
ROUND_ACCOUNTING_PROPOSED = "proposed_observed"
ROUND_ACCOUNTING_MISSING = "missing"
TOOL_STAGE_PROPOSED = "proposed"
TOOL_STAGE_DENIED = "denied"
TOOL_STAGE_COMPLETED = "completed"
TOOL_STAGES = (TOOL_STAGE_PROPOSED, TOOL_STAGE_DENIED, TOOL_STAGE_COMPLETED)
# Evidence written before `tool_stage` existed carries no stage key at all; those
# events are the legacy completed stage and must keep parsing exactly as before.
TOOL_STAGE_DEFAULT = TOOL_STAGE_COMPLETED
TOOL_OUTCOMES = {"ok", "error", "cancelled", "timeout"}
DENIED_OUTCOMES = {"error", "cancelled", "timeout"}
PROGRESS_ACCOUNTING_OBSERVED = "observed"
PROGRESS_ACCOUNTING_UNAVAILABLE = "unavailable"
PROGRESS_ACCOUNTING_UNATTRIBUTABLE = "unattributable"
TOKEN_ROUND_SOURCE_TASK_TOTAL = "task_total"
TOKEN_ROUND_SOURCE_REQUEST_SUM = "request_sum"
# Marker names that would make rounds_without_progress computable. No producer
# emits any of these yet, so the collector must report "unavailable" instead of
# inventing a progress signal from verify exit codes or wall-clock gaps.
PROGRESS_MARKER_TYPES = {
    "verified_progress",
    "progress_verified",
    "external_progress",
    "external_verification",
    "verification_passed",
}
PROGRESS_MARKER_MSGS = {"harness.task.progress", "harness.task.verified_progress"}
# Production verified-progress event (cost_events_progress.rs): the unified-log
# message key and the ctx discriminator. `msg` and the ctx `event` field are
# closed to the same dotted name (`harness.task.progress`) since the event-name
# contract landed; the pre-closure discriminator stays readable below.
PROGRESS_EVENT_MSG = "harness.task.progress"
PROGRESS_EVENT_KIND = "harness.task.progress"
# Legacy ctx discriminator written before the event name closed to the dotted
# shape: still parsed and counted, but marked as legacy in the progress
# provenance so old evidence is never silently relabelled.
PROGRESS_EVENT_KIND_LEGACY = "verified_progress"
PROGRESS_EVENT_KINDS = (PROGRESS_EVENT_KIND, PROGRESS_EVENT_KIND_LEGACY)
PROGRESS_SCHEMA_VERSION = 1
PROGRESS_OUTCOME = "ok"
# interaction_round_id is "round:" + parent_request_id (cost_events.rs
# interaction_round_id), so a progress event must name the round its parent
# model request opened or it is attributable to no turn.
PROGRESS_ROUND_PREFIX = "round:"
# Closed kind -> verification_level vocabulary mirrored from the production
# emitter: exactly one legal level per kind. A kind outside this set, or a
# level that does not match its kind, is a malformed event, never a relabelled
# one.
PROGRESS_KIND_VERIFICATION = "verification_passed"
PROGRESS_KIND_ARTIFACT = "artifact_write"
PROGRESS_KIND_RECEIPT = "novel_receipt"
PROGRESS_KIND_LEVELS = {
    PROGRESS_KIND_VERIFICATION: "command_exit",
    PROGRESS_KIND_ARTIFACT: "tool_success",
    PROGRESS_KIND_RECEIPT: "tool_receipt",
}
# evidence_hash is sha256 over length-prefixed tool_name/arguments/receipt,
# rendered lowercase by the emitter; 64 hex characters, no other shape.
HEX64_RE = re.compile(r"[0-9a-f]{64}")


def norm(path: Path) -> str:
    return str(path.resolve()).replace("\\", "/")


def is_within(path: Path, root: Path) -> bool:
    try:
        path.resolve().relative_to(root.resolve())
        return True
    except (ValueError, OSError):
        return False


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def source(path: Path, line: int | None = None, **extra: Any) -> dict[str, Any]:
    item: dict[str, Any] = {"file": norm(path)}
    if line is not None:
        item["line"] = line
    item.update(extra)
    return item


def read_text(path: Path) -> str | None:
    try:
        return path.read_text(encoding="utf-8")
    except (OSError, UnicodeError):
        return None


def read_json(path: Path) -> dict[str, Any] | None:
    text = read_text(path)
    if text is None:
        return None
    try:
        value = json.loads(text)
    except json.JSONDecodeError:
        return None
    return value if isinstance(value, dict) else None


def read_jsonl(path: Path) -> tuple[list[tuple[int, dict[str, Any]]], list[str]]:
    records: list[tuple[int, dict[str, Any]]] = []
    errors: list[str] = []
    try:
        handle = path.open(encoding="utf-8")
    except OSError as exc:
        return records, [f"{type(exc).__name__}: {exc}"]
    with handle:
        for line_no, line in enumerate(handle, 1):
            if not line.strip():
                continue
            try:
                value = json.loads(line)
            except json.JSONDecodeError as exc:
                errors.append(f"line {line_no}: {exc.msg}")
                continue
            if not isinstance(value, dict):
                errors.append(f"line {line_no}: record is not an object")
                continue
            records.append((line_no, value))
    return records, errors


def cost_identity(ctx: dict[str, Any]) -> tuple[str, str, str] | None:
    values = tuple(ctx.get(field) for field in ("session_id", "task_id", "request_id"))
    if all(isinstance(value, str) and value for value in values):
        return values  # type: ignore[return-value]
    return None


def canonical_payload(ctx: dict[str, Any], ignored: set[str] | None = None) -> str:
    payload = {key: value for key, value in ctx.items() if key not in (ignored or set())}
    return json.dumps(payload, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def tool_stage_of(ctx: dict[str, Any]) -> str | None:
    """Resolve a tool detail's lifecycle stage; None means the value is illegal.

    A missing `tool_stage` key is pre-three-stage evidence and resolves to the
    legacy `completed` stage. Any present value must name one of the three
    stages, so an explicit null or an unknown string fails closed instead of
    being coerced into the legacy default.
    """
    if "tool_stage" not in ctx:
        return TOOL_STAGE_DEFAULT
    stage = ctx.get("tool_stage")
    return stage if isinstance(stage, str) and stage in TOOL_STAGES else None


def tool_stage_semantics_error(ctx: dict[str, Any], line_no: int) -> str | None:
    """Fail-closed stage/field contract for one tool detail; None means legal.

    - proposed: outcome=ok with duration_ms / receipt_hash / denial_code all null.
    - denied: outcome in error|cancelled|timeout, denial_code and receipt_hash
      non-empty, duration_ms null.
    - completed (legacy included): denial_code null, duration_ms a non-negative
      integer, receipt_hash non-empty.

    An illegal combination is reported, never silently repaired, so the run
    becomes data_incomplete instead of being aggregated with invented values.
    """
    stage = tool_stage_of(ctx)
    if stage is None:
        return (
            f"line {line_no}: invalid tool detail semantics: tool_stage "
            f"{ctx.get('tool_stage')!r} is not one of {list(TOOL_STAGES)}"
        )
    duration_ms = ctx.get("duration_ms")
    receipt_hash = ctx.get("receipt_hash")
    denial_code = ctx.get("denial_code")
    outcome = ctx.get("outcome")
    if stage == TOOL_STAGE_PROPOSED:
        if (
            outcome != "ok"
            or duration_ms is not None
            or receipt_hash is not None
            or denial_code is not None
        ):
            return (
                f"line {line_no}: invalid tool detail semantics: proposed stage requires "
                f"outcome=ok with null duration_ms, receipt_hash and denial_code"
            )
    elif stage == TOOL_STAGE_DENIED:
        if (
            outcome not in DENIED_OUTCOMES
            or not isinstance(denial_code, str)
            or not denial_code
            or not isinstance(receipt_hash, str)
            or not receipt_hash
            or duration_ms is not None
        ):
            return (
                f"line {line_no}: invalid tool detail semantics: denied stage requires outcome in "
                f"error|cancelled|timeout, non-empty denial_code and receipt_hash, null duration_ms"
            )
    else:
        if (
            outcome not in TOOL_OUTCOMES
            or denial_code is not None
            or nonnegative_int(duration_ms) is None
            or not isinstance(receipt_hash, str)
            or not receipt_hash
        ):
            return (
                f"line {line_no}: invalid tool detail semantics: completed stage requires outcome in "
                f"ok|error|cancelled|timeout, non-empty receipt_hash, non-negative duration_ms "
                f"and null denial_code"
            )
    return None


def fallback_semantics_error(ctx: dict[str, Any], line_no: int) -> str | None:
    """Fail-closed contract for one phase="fallback" rework detail; None means legal.

    Mirrors the production emitter (cost_events_recovery.rs): the event names
    the failed request it retries (`retry_of == request_id`), stays in that
    request's round (`interaction_round_id == "round:" + request_id`), carries
    one legal rework_kind/reason_code pair, ends `ok`, and carries no cost
    fields at all (duration_ms / usage_source / request_usage / tool_call_id /
    observation_id / tool_name / receipt_hash all null). An illegal combination
    is reported, never silently repaired, so the run becomes data_incomplete
    instead of aggregating an invented fallback.
    """
    request_id = ctx.get("request_id")
    round_id = ctx.get("interaction_round_id")
    retry_of = ctx.get("retry_of")
    kind = ctx.get("rework_kind")
    usage = ctx.get("request_usage")
    usage_null = isinstance(usage, dict) and all(
        usage.get(field) is None for field in NULL_TOTALS
    )
    if (
        not isinstance(request_id, str)
        or not request_id
        or not isinstance(round_id, str)
        or round_id != f"round:{request_id}"
        or not isinstance(retry_of, str)
        or retry_of != request_id
        or not isinstance(kind, str)
        or kind not in REWORK_KIND_REASONS
        or ctx.get("reason_code") != REWORK_KIND_REASONS[kind]
        or ctx.get("outcome") != "ok"
        or ctx.get("duration_ms") is not None
        or ctx.get("usage_source") is not None
        or not usage_null
        or ctx.get("tool_call_id") is not None
        or ctx.get("observation_id") is not None
        or ctx.get("tool_name") is not None
        or ctx.get("receipt_hash") is not None
    ):
        return f"line {line_no}: invalid fallback detail semantics"
    return None


def compaction_legacy_shape(ctx: dict[str, Any]) -> bool:
    """Whether one compaction detail carries the pre-terminal-state shape.

    Legacy evidence (written before the emitter moved to the request's
    terminal state) is exactly `outcome=ok` with `duration_ms` and
    `receipt_hash` both null: it was emitted before the request ran, so it
    could only record the request as issued. That shape stays readable and is
    marked `legacy_compaction_shape` by the caller; the new shape (real
    ok/error outcome, non-negative duration, 64-hex receipt hash) is not.
    """
    return (
        ctx.get("outcome") == "ok"
        and ctx.get("duration_ms") is None
        and ctx.get("receipt_hash") is None
    )


def compaction_semantics_error(ctx: dict[str, Any], line_no: int) -> str | None:
    """Fail-closed contract for one phase="compaction" summarization detail.

    Mirrors the production emitter (cost_events_compaction.rs) plus the U-6
    stream-not-established shapes. The usage block is the only part the null
    shape relaxes:

    - `usage_source` is `estimate` (the normal path, and the estimate+cancelled
      path): equal non-negative `input_tokens`/`total_tokens`, null
      `cached_input_tokens`/`output_tokens`.
    - `usage_source` is null (the request failed or was cancelled before a
      usage stream was established): only legal for outcome error|cancelled,
      with `request_usage` an object whose token fields are all null.
      `outcome` ok with a null usage block is never legal.

    Everything else is identical to the estimate branch: the event names its
    own request (`request_id`) and its payload-tap observation
    (`observation_id`), optionally names the request it was triggered for
    (`parent_request_id`, in which case it joins that request's round
    `round:<parent_request_id>`; without a parent it opens no round at all),
    reports the request's real terminal state (`outcome` in ok|error|cancelled,
    `duration_ms` a non-negative integer, `receipt_hash` 64 lowercase hex
    characters, sha256 of the summary bytes or the failure text; neither is
    stored raw), and every retry, attempt and tool field stays null, because a
    compaction is neither a tool call nor a retried request. The legacy
    pre-terminal shape (outcome ok with null duration and receipt hash) is the
    one accepted exception, marked legacy by the caller (its outcome is ok, so
    it can only ever pair with the estimate). An illegal combination is
    reported, never silently repaired, so the run becomes data_incomplete
    instead of aggregating an invented compaction.
    """
    request_id = ctx.get("request_id")
    observation_id = ctx.get("observation_id")
    parent_request_id = ctx.get("parent_request_id")
    round_id = ctx.get("interaction_round_id")
    usage_source = ctx.get("usage_source")
    raw_usage = ctx.get("request_usage")
    usage = raw_usage if isinstance(raw_usage, dict) else {}
    input_tokens = nonnegative_int(usage.get("input_tokens"))
    total_tokens = nonnegative_int(usage.get("total_tokens"))
    parent_named = isinstance(parent_request_id, str) and bool(parent_request_id)
    outcome = ctx.get("outcome")
    duration_ms = ctx.get("duration_ms")
    receipt_hash = ctx.get("receipt_hash")
    if usage_source == COMPACTION_USAGE_SOURCE:
        usage_legal = (
            input_tokens is not None
            and total_tokens is not None
            and input_tokens == total_tokens
            and usage.get("cached_input_tokens") is None
            and usage.get("output_tokens") is None
        )
    elif usage_source is None:
        # Only the usage block is relaxed: the request_usage must still be an
        # actual object whose token fields are all null, and a summary that
        # never failed or was cancelled (`ok`) must carry an estimate.
        usage_legal = (
            isinstance(raw_usage, dict)
            and outcome in COMPACTION_NULL_USAGE_OUTCOMES
            and all(usage.get(field) is None for field in NULL_TOTALS)
        )
    else:
        usage_legal = False
    if (
        not isinstance(request_id, str)
        or not request_id
        or not isinstance(observation_id, str)
        or not observation_id
        or not usage_legal
        # A parent is either absent (no round) or a non-empty id joined to that
        # request's round; an empty parent id is not a usable linkage.
        or not (
            parent_request_id is None
            or (
                parent_named
                and isinstance(round_id, str)
                and round_id == f"{COMPACTION_ROUND_PREFIX}{parent_request_id}"
            )
        )
        or (parent_request_id is None and round_id is not None)
        or ctx.get("retry_of") is not None
        or ctx.get("retry_index") is not None
        or ctx.get("attempt_index") is not None
        or ctx.get("tool_call_id") is not None
        or ctx.get("tool_name") is not None
        or not (
            compaction_legacy_shape(ctx)
            or (
                isinstance(outcome, str)
                and outcome in COMPACTION_OUTCOMES
                and nonnegative_int(duration_ms) is not None
                and isinstance(receipt_hash, str)
                and HEX64_RE.fullmatch(receipt_hash) is not None
            )
        )
    ):
        return f"line {line_no}: invalid compaction cost semantics"
    return None


def cost_phase_label(phase: Any) -> str:
    """Diagnostic wording for one detail phase.

    Compaction says "cost", never "detail": parse errors that mention `detail`
    are routed into the sampler/tool accounting, where they void
    `request_totals` and the round metrics. An illegal or conflicting compaction
    must void only the compaction accounting, so its wording has to stay out of
    that filter and leave provider usage truth intact.
    """
    if phase == COMPACTION_PHASE:
        return "compaction cost"
    return f"{phase} detail"


def compaction_base_totals(
    task_totals: dict[str, Any],
    request_totals: dict[str, Any],
) -> tuple[dict[str, Any] | None, str | None, str | None]:
    """Pick the honest base for `task_totals_with_compaction`.

    Provider-truth task totals win. Only when they carry no usable
    input/total pair does the sampler request sum become the base, and then the
    source is recorded as `request_sum` so an estimate-inclusive figure is never
    read back as provider truth. Cached/output tokens are carried through
    untouched; only the two summed fields must exist.
    """
    for base, base_source in (
        (task_totals, TOKEN_ROUND_SOURCE_TASK_TOTAL),
        (request_totals, TOKEN_ROUND_SOURCE_REQUEST_SUM),
    ):
        if (
            nonnegative_int(base.get("input_tokens")) is not None
            and nonnegative_int(base.get("total_tokens")) is not None
        ):
            return base, base_source, None
    return (
        None,
        None,
        "task_totals and sampler request_totals both lack input_tokens/total_tokens; "
        "the compaction-inclusive total has no base to add the estimate to",
    )


def read_sampler_cost_events(run_dir: Path | None) -> dict[str, Any]:
    """Read only the run's exact unified log; never discover other homes/sessions."""
    result: dict[str, Any] = {
        "path": None,
        "observed": False,
        "details": [],
        "metrics": {},
        "errors": [],
    }
    if run_dir is None:
        return result
    path = run_dir / "qidi-home" / "logs" / "unified.jsonl"
    result["path"] = path
    if not path.is_file():
        return result

    records, errors = read_jsonl(path)
    detail_by_event: dict[tuple[str, str, str], tuple[int, dict[str, Any], str]] = {}
    metric_payloads: dict[tuple[str, str, str], dict[str, Any]] = {}
    # (session_id, task_id, tool_call_id, stage) -> (line_no, event_id). Only the
    # proposed/denied stages are single-shot per call; completed may repeat for
    # an auth retry, so it is deliberately not tracked here.
    tool_stage_owner: dict[tuple[str, str, str, str], tuple[int, str]] = {}
    relevant_records = 0
    for line_no, record in records:
        msg = record.get("msg")
        if msg not in {COST_DETAIL_EVENT, COST_METRICS_EVENT}:
            continue
        relevant_records += 1
        ctx = record.get("ctx")
        if not isinstance(ctx, dict):
            result["errors"].append(f"line {line_no}: {msg} ctx is not an object")
            continue
        session_key = ctx.get("session_id")
        task_key = ctx.get("task_id")
        expected_event = COST_DETAIL_EVENT if msg == COST_DETAIL_EVENT else COST_METRICS_EVENT
        if (
            not isinstance(session_key, str)
            or not session_key
            or not isinstance(task_key, str)
            or not task_key
            or ctx.get("event") != expected_event
            or type(ctx.get("schema_version")) is not int
            or ctx.get("schema_version") != 1
            or not isinstance(ctx.get("event_id"), str)
            or not ctx.get("event_id")
            or nonnegative_int(ctx.get("sequence")) is None
        ):
            result["errors"].append(f"line {line_no}: invalid {msg} identity or envelope")
            continue

        if msg == COST_DETAIL_EVENT:
            phase = ctx.get("phase")
            if phase == "sampler":
                usage = ctx.get("request_usage")
                usage_source = ctx.get("usage_source")
                usage_valid = isinstance(usage, dict)
                if usage_valid:
                    usage_values = [nonnegative_int(usage.get(field)) for field in NULL_TOTALS]
                    if usage_source == "provider":
                        usage_valid = all(value is not None for value in usage_values)
                    elif usage_source is None:
                        usage_valid = all(value is None for value in usage_values)
                    else:
                        usage_valid = False
                if (
                    not isinstance(ctx.get("request_id"), str)
                    or not ctx.get("request_id")
                    or ctx.get("outcome") not in {"ok", "error", "cancelled", "timeout"}
                    or not usage_valid
                ):
                    result["errors"].append(f"line {line_no}: invalid sampler detail semantics")
                    continue
            elif phase == "tool":
                tool_call_id = ctx.get("tool_call_id")
                usage = ctx.get("request_usage")
                usage_null = isinstance(usage, dict) and all(
                    nonnegative_int(usage.get(field)) is None for field in NULL_TOTALS
                )
                stage_error = tool_stage_semantics_error(ctx, line_no)
                if (
                    stage_error is not None
                    or not isinstance(tool_call_id, str)
                    or not tool_call_id
                    or not isinstance(ctx.get("tool_name"), str)
                    or not ctx.get("tool_name")
                    or ctx.get("outcome") not in TOOL_OUTCOMES
                    or not usage_null
                    or ctx.get("usage_source") is not None
                ):
                    result["errors"].append(
                        stage_error or f"line {line_no}: invalid tool detail semantics"
                    )
                    continue
            elif phase == FALLBACK_PHASE:
                fallback_error = fallback_semantics_error(ctx, line_no)
                if fallback_error is not None:
                    result["errors"].append(fallback_error)
                    continue
            elif phase == COMPACTION_PHASE:
                compaction_error = compaction_semantics_error(ctx, line_no)
                if compaction_error is not None:
                    result["errors"].append(compaction_error)
                    continue
            else:
                result["errors"].append(
                    f"line {line_no}: unsupported detail phase {phase!r}"
                )
                continue
            key = (session_key, task_key, ctx["event_id"])
            payload = canonical_payload(ctx)
            previous = detail_by_event.get(key)
            if previous is not None:
                if previous[2] != payload:
                    result["errors"].append(
                        f"line {line_no}: conflicting {cost_phase_label(phase)} event_id "
                        f"{ctx['event_id']}"
                    )
                # An exact replay is deduplicated by event_id and gets no second
                # bookkeeping pass; a conflicting payload is already an error.
                continue
            if phase == "tool":
                stage = tool_stage_of(ctx) or TOOL_STAGE_DEFAULT
                if stage in {TOOL_STAGE_PROPOSED, TOOL_STAGE_DENIED}:
                    owner_key = (session_key, task_key, ctx["tool_call_id"], stage)
                    first_seen = tool_stage_owner.get(owner_key)
                    if first_seen is not None:
                        result["errors"].append(
                            f"line {line_no}: invalid tool detail semantics: duplicate {stage} "
                            f"stage for tool_call_id {ctx['tool_call_id']} "
                            f"(first seen line {first_seen[0]})"
                        )
                        continue
                    tool_stage_owner[owner_key] = (line_no, ctx["event_id"])
            detail_by_event[key] = (line_no, ctx, payload)
        else:
            identity = cost_identity(ctx)
            if identity is None:
                result["errors"].append(f"line {line_no}: invalid {msg} identity")
                continue
            attempts = nonnegative_int(ctx.get("attempts_total"))
            ttft = ctx.get("time_to_first_token_ms")
            if (
                attempts is None
                or (ttft is not None and nonnegative_int(ttft) is None)
                or ctx.get("metrics_source") != COST_METRICS_SOURCE
                or ctx.get("provenance") != COST_METRICS_PROVENANCE
            ):
                result["errors"].append(f"line {line_no}: invalid sampler metrics semantics")
                continue
            assert identity is not None
            group = metric_payloads.setdefault(
                identity,
                {"payloads": set(), "sources": {}},
            )
            payload = canonical_payload(ctx, {"event_id", "sequence"})
            group["payloads"].add(payload)
            group["sources"].setdefault(ctx["event_id"], (line_no, ctx))

    result["observed"] = relevant_records > 0
    result["details"] = sorted(
        detail_by_event.values(),
        key=lambda item: (
            item[1]["session_id"],
            item[1]["task_id"],
            item[1]["sequence"],
            item[1]["event_id"],
        ),
    )
    result["metrics"] = metric_payloads
    if relevant_records and errors:
        result["errors"].extend(errors)
    return result


def interaction_round_key(ctx: dict[str, Any]) -> tuple[str, str, str] | None:
    """Round grouping key (session_id, task_id, interaction_round_id).

    Returns None when the round id is absent or not a non-empty string, which is
    how pre-round-id evidence is kept null instead of being forced into a bucket.
    """
    session_id = ctx.get("session_id")
    task_id = ctx.get("task_id")
    round_id = ctx.get("interaction_round_id")
    if (
        isinstance(session_id, str)
        and session_id
        and isinstance(task_id, str)
        and task_id
        and isinstance(round_id, str)
        and round_id
    ):
        return (session_id, task_id, round_id)
    return None


def marker_round_id(record: dict[str, Any]) -> str | None:
    value = record.get("interaction_round_id")
    return value if isinstance(value, str) and value else None


def progress_event_error(ctx: dict[str, Any]) -> str | None:
    """Validate one production `harness.task.progress` ctx payload.

    Every rule mirrors the emitter (cost_events_progress.rs): the
    `harness.task.progress` discriminator on schema_version 1, outcome `ok`, the
    non-empty identity fields, the round derived from the parent request, a
    positive sequence, the closed kind vocabulary with its unique
    verification_level, and a 64-character lowercase hex evidence_hash. A
    record that fails any rule is rejected here so an unverifiable claim can
    never enter the progress ledger.

    The legacy `verified_progress` discriminator (written before the event
    name closed to the dotted shape) passes every rule unchanged: it is
    counted, and marked as legacy in the provenance, never rejected.

    The wording deliberately never contains the word "detail": these errors
    must void the progress ledger only, never the cost-detail accounting that
    guards the provider usage totals.
    """
    if ctx.get("event") not in PROGRESS_EVENT_KINDS:
        return "progress event is not a harness.task.progress event"
    if (
        type(ctx.get("schema_version")) is not int
        or ctx.get("schema_version") != PROGRESS_SCHEMA_VERSION
    ):
        return "progress schema_version is not 1"
    if ctx.get("outcome") != PROGRESS_OUTCOME:
        return "progress outcome is not ok"
    for field in (
        "session_id",
        "task_id",
        "tool_call_id",
        "tool_name",
        "interaction_round_id",
        "parent_request_id",
        "event_id",
    ):
        value = ctx.get(field)
        if not isinstance(value, str) or not value:
            return f"progress {field} is missing or empty"
    if ctx["interaction_round_id"] != PROGRESS_ROUND_PREFIX + ctx["parent_request_id"]:
        return (
            f"progress interaction_round_id {ctx['interaction_round_id']!r} is not "
            f"{PROGRESS_ROUND_PREFIX!r} + parent_request_id "
            f"{ctx['parent_request_id']!r}"
        )
    sequence = ctx.get("sequence")
    if type(sequence) is not int or sequence < 1:
        return "progress sequence is not a positive integer"
    kind = ctx.get("progress_kind")
    if not isinstance(kind, str) or kind not in PROGRESS_KIND_LEVELS:
        return f"progress progress_kind {kind!r} is outside the closed vocabulary"
    if ctx.get("verification_level") != PROGRESS_KIND_LEVELS[kind]:
        return (
            f"progress verification_level {ctx.get('verification_level')!r} does not "
            f"match progress_kind {kind!r}"
        )
    evidence_hash = ctx.get("evidence_hash")
    if not isinstance(evidence_hash, str) or HEX64_RE.fullmatch(evidence_hash) is None:
        return "progress evidence_hash is not 64 lowercase hex characters"
    return None


def read_progress_markers(
    unified_path: Path | None,
) -> tuple[
    list[tuple[int, dict[str, Any], str | None]],
    list[tuple[int, dict[str, Any]]],
    list[str],
]:
    """Scan only the run's own unified.jsonl for progress markers.

    Production `harness.task.progress` records are validated against the full
    emitter contract ([`progress_event_error`]): a record that fails any check
    is reported as an error instead of being counted, so an unverifiable claim
    never silently becomes progress. Validated events are deduplicated by
    (session_id, task_id, event_id) — an exact replay is ignored, a conflicting
    payload is an error — and by (session_id, task_id, evidence_hash,
    interaction_round_id), because the same evidence inside one round is one
    fact while the same evidence in another round is new progress.

    Speculative marker names keep the legacy round-attribution-only path: they
    carry no emitter contract, so they contribute a round id (or the
    unattributable signal) to `rounds_without_progress` but never a progress
    event count.
    """
    markers: list[tuple[int, dict[str, Any], str | None]] = []
    progress_events: list[tuple[int, dict[str, Any]]] = []
    errors: list[str] = []
    if unified_path is None or not Path(unified_path).is_file():
        return markers, progress_events, errors
    records, _read_errors = read_jsonl(Path(unified_path))
    # (session_id, task_id, event_id) -> (line_no, canonical payload).
    event_owner: dict[tuple[str, str, str], tuple[int, str]] = {}
    # (session_id, task_id, evidence_hash, interaction_round_id) -> first line.
    evidence_owner: dict[tuple[str, str, str, str], int] = {}
    for line_no, record in records:
        msg = record.get("msg")
        ctx = record.get("ctx")
        ctx = ctx if isinstance(ctx, dict) else {}
        if msg == PROGRESS_EVENT_MSG:
            error = progress_event_error(ctx)
            if error is not None:
                errors.append(f"line {line_no}: {error}")
                continue
            identity = (ctx["session_id"], ctx["task_id"], ctx["event_id"])
            payload = canonical_payload(ctx)
            previous = event_owner.get(identity)
            if previous is not None:
                if previous[1] != payload:
                    errors.append(
                        f"line {line_no}: conflicting progress event_id "
                        f"{ctx['event_id']} (first seen line {previous[0]})"
                    )
                # An exact replay is deduplicated by event_id and gets no second
                # bookkeeping pass; a conflicting payload is already an error.
                continue
            evidence_key = (
                ctx["session_id"],
                ctx["task_id"],
                ctx["evidence_hash"],
                ctx["interaction_round_id"],
            )
            if evidence_key in evidence_owner:
                # The production tracker never re-emits remembered evidence for
                # a session; the collector applies the same rule per round so a
                # replayed receipt cannot inflate the progress count.
                continue
            evidence_owner[evidence_key] = line_no
            event_owner[identity] = (line_no, payload)
            markers.append((line_no, ctx, ctx["interaction_round_id"]))
            progress_events.append((line_no, ctx))
            continue
        if msg not in PROGRESS_MARKER_MSGS and ctx.get("event") not in PROGRESS_MARKER_TYPES:
            continue
        markers.append((line_no, ctx if ctx else record, marker_round_id(ctx if ctx else record)))
    return markers, progress_events, errors


def aggregate_interaction_rounds(
    sampler_details: list[tuple[int, dict[str, Any]]],
    tool_details: list[tuple[int, dict[str, Any]]],
    task_totals: dict[str, Any],
    request_totals: dict[str, Any],
    progress_markers: list[tuple[int, dict[str, Any], str | None]],
    parse_issues: list[str] | None = None,
    progress_events: list[tuple[int, dict[str, Any]]] | None = None,
) -> dict[str, Any]:
    """Aggregate sampler/tool details per (session_id, task_id, interaction_round_id).

    Honest boundaries encoded here:
    - Evidence whose tool events carry no `tool_stage` key at all is
      pre-three-stage data: `round_accounting` stays `dispatch_observed`,
      `interaction_rounds` counts rounds with a completed dispatch (the legacy
      lower bound) and `tools_per_round_lower_bound` is true.
    - Evidence that does carry `tool_stage` must show the full lifecycle:
      `proposed_observed` only when every denied/completed call also has its
      proposed event and every proposed event joins a sampler round. Then
      `interaction_rounds` counts rounds carrying a proposed call, so a round
      whose calls were all denied still counts.
    - A missing round id, two sampler details inside one round, a tool detail
      that cannot join a sampler round, one tool_call_id spanning two rounds, a
      completed/denied call with no proposed sibling, stage keys without any
      proposed event, or any detail the parser rejected invalidates the whole
      aggregation rather than silently merging or dropping the offending events.
    - `rounds_without_progress` is only computed when at least one real progress
      marker exists and every marker is attributable to a round; otherwise it
      stays null so an unattributable marker can never be read as "no progress".
    - Progress event counts come only from validated production
      `harness.task.progress` events and are independent of the round
      aggregation: `progress_event_count`, `progress_kinds`,
      `verification_progress_count` and `rounds_with_progress` stay null/`{}`
      when no such event was observed, and the marker set feeding
      `rounds_without_progress` additionally keeps the legacy markers.
    """
    issues: list[str] = list(parse_issues or [])
    if not sampler_details and not tool_details:
        # No cost detail events at all means interaction_round_id is simply not
        # observable. Pre-round-id evidence must stay null, never 0.
        issues.append(
            "no sampler or tool detail events in unified.jsonl; interaction_round_id is unavailable"
        )
    rounds: dict[tuple[str, str, str], dict[str, Any]] = {}
    sources: dict[tuple[str, str, str], dict[str, Any]] = {}
    for line_no, ctx in sampler_details:
        key = interaction_round_key(ctx)
        if key is None:
            issues.append(f"sampler detail line {line_no}: interaction_round_id missing or invalid")
            continue
        claimed = rounds.get(key)
        if claimed is not None:
            issues.append(
                f"sampler detail line {line_no}: round {key[2]} already claimed by request "
                f"{claimed['request_id']!r}; conflicting sampler details are not merged"
            )
            continue
        usage = ctx.get("request_usage")
        usage = usage if isinstance(usage, dict) else {}
        rounds[key] = {
            "interaction_round_id": key[2],
            "request_id": ctx.get("request_id"),
            "tool_calls_logical": 0,
            "tool_calls_proposed": 0,
            "tool_calls_denied": 0,
            "tool_calls_completed": 0,
            "tool_dispatches": 0,
            "input_tokens": nonnegative_int(usage.get("input_tokens")),
            "output_tokens": nonnegative_int(usage.get("output_tokens")),
            "total_tokens": nonnegative_int(usage.get("total_tokens")),
            "has_tools": False,
            "final_text_only": False,
        }
        sources[key] = {
            "interaction_round_id": key[2],
            "sampler_line": line_no,
            "sampler_event_id": ctx.get("event_id"),
            "tool_event_ids": [],
            "tool_stage_events": [],
        }

    tools_by_round: dict[tuple[str, str, str], list[tuple[int, dict[str, Any]]]] = {}
    tool_call_owner: dict[str, tuple[str, str, str]] = {}
    # tool_call_id -> stage -> events. A call may hold several completed events
    # (physical auth retries) but at most one proposed and one denied; the
    # duplicate proposed/denied guard lives in read_sampler_cost_events.
    stage_events: dict[str, dict[str, list[tuple[int, dict[str, Any]]]]] = {}
    for line_no, ctx in tool_details:
        key = interaction_round_key(ctx)
        if key is None:
            issues.append(f"tool detail line {line_no}: interaction_round_id missing or invalid")
            continue
        if key not in rounds:
            issues.append(
                f"tool detail line {line_no}: round {key[2]} has no sampler detail to join"
            )
            continue
        owner = tool_call_owner.get(ctx["tool_call_id"])
        if owner is not None and owner != key:
            issues.append(
                f"tool detail line {line_no}: tool_call_id {ctx['tool_call_id']} is dispatched in "
                f"both round {owner[2]!r} and round {key[2]!r}"
            )
            continue
        tool_call_owner[ctx["tool_call_id"]] = key
        stage = tool_stage_of(ctx) or TOOL_STAGE_DEFAULT
        stage_events.setdefault(ctx["tool_call_id"], {}).setdefault(stage, []).append((line_no, ctx))
        tools_by_round.setdefault(key, []).append((line_no, ctx))

    proposed_calls = {
        call_id for call_id, stages in stage_events.items() if TOOL_STAGE_PROPOSED in stages
    }
    denied_calls = {
        call_id for call_id, stages in stage_events.items() if TOOL_STAGE_DENIED in stages
    }
    completed_calls = {
        call_id for call_id, stages in stage_events.items() if TOOL_STAGE_COMPLETED in stages
    }
    completed_dispatches = sum(
        len(events)
        for stages in stage_events.values()
        for stage, events in stages.items()
        if stage == TOOL_STAGE_COMPLETED
    )
    has_proposed = bool(proposed_calls)
    # Only evidence that actually carries `tool_stage` is three-stage evidence.
    # A run whose tool events have no stage key at all is pre-lifecycle data and
    # stays on the legacy dispatch-observed lower bound; a run that does carry
    # stage keys must show the full proposed -> denied/completed lifecycle.
    staged_evidence = any("tool_stage" in ctx for _line, ctx in tool_details)
    if staged_evidence and not has_proposed:
        issues.append(
            "tool detail events carry tool_stage but no proposed event was observed; "
            "the tool lifecycle is not fully observable"
        )
    elif has_proposed:
        # proposed_observed requires the whole lifecycle: every denied/completed
        # call must also carry its proposed event, otherwise the proposed-round
        # count would silently ignore unobserved calls.
        for call_id in sorted(denied_calls | completed_calls):
            if call_id not in proposed_calls:
                observed = sorted(
                    stage for stage in stage_events[call_id] if stage != TOOL_STAGE_PROPOSED
                )
                issues.append(
                    f"tool_call_id {call_id} has {'/'.join(observed)} events without a proposed "
                    f"event; the tool lifecycle is not fully observable"
                )

    per_round_stages: dict[tuple[str, str, str], dict[str, set[str]]] = {}
    for key, items in tools_by_round.items():
        row = rounds[key]
        staged: dict[str, set[str]] = {}
        completed_events = 0
        stage_audit: list[dict[str, Any]] = []
        for _line, ctx in items:
            stage = tool_stage_of(ctx) or TOOL_STAGE_DEFAULT
            staged.setdefault(stage, set()).add(ctx["tool_call_id"])
            if stage == TOOL_STAGE_COMPLETED:
                completed_events += 1
            stage_audit.append(
                {
                    "event_id": ctx.get("event_id"),
                    "tool_call_id": ctx["tool_call_id"],
                    "tool_stage": stage,
                    "outcome": ctx.get("outcome"),
                }
            )
        per_round_stages[key] = staged
        row["tool_dispatches"] = completed_events
        row["tool_calls_logical"] = len(staged.get(TOOL_STAGE_COMPLETED, set()))
        row["tool_calls_proposed"] = len(staged.get(TOOL_STAGE_PROPOSED, set()))
        row["tool_calls_denied"] = len(staged.get(TOOL_STAGE_DENIED, set()))
        row["tool_calls_completed"] = len(staged.get(TOOL_STAGE_COMPLETED, set()))
        row["has_tools"] = True
        sources[key]["tool_event_ids"] = [ctx.get("event_id") for _line, ctx in items]
        sources[key]["tool_stage_events"] = stage_audit
    for key, row in rounds.items():
        # A final-text round is one the model answered without proposing (new
        # evidence) or without completing (legacy dispatch-observed evidence).
        staged = per_round_stages.get(key, {})
        row["final_text_only"] = not (
            staged.get(TOOL_STAGE_PROPOSED) if has_proposed else staged.get(TOOL_STAGE_COMPLETED)
        )

    proposed_rounds = {
        key for key, staged in per_round_stages.items() if staged.get(TOOL_STAGE_PROPOSED)
    }
    completed_rounds = {
        key for key, staged in per_round_stages.items() if staged.get(TOOL_STAGE_COMPLETED)
    }
    interaction_keys = proposed_rounds if has_proposed else completed_rounds

    summary: dict[str, Any] = {
        "round_accounting": (
            ROUND_ACCOUNTING_PROPOSED if has_proposed else ROUND_ACCOUNTING_DISPATCH
        ),
        "model_response_rounds": len(rounds),
        "interaction_rounds": len(interaction_keys),
        "tools_per_round": None,
        "tools_per_round_lower_bound": None,
        "dispatches_per_round": None,
        "tokens_per_round": None,
        "token_round_source": None,
        "rounds_without_progress": None,
        "progress_accounting": PROGRESS_ACCOUNTING_UNAVAILABLE,
        "progress_event_count": None,
        "progress_kinds": {},
        "verification_progress_count": None,
        "rounds_with_progress": None,
        "rounds": list(rounds.values()),
        "sources": list(sources.values()),
        "tool_calls_proposed": len(proposed_calls) if has_proposed else None,
        # A zero denial count is only a real observation when the proposed set is
        # complete; without proposed events an unobserved denial is indistinguishable
        # from no denial, so the field stays null instead of claiming zero.
        "tool_calls_denied": len(denied_calls) if has_proposed else None,
        "tool_calls_completed": len(completed_calls) if tool_details else None,
        "tool_dispatches": completed_dispatches if tool_details else None,
        "issues": issues,
    }
    # Progress event counts are a ledger of their own: they come only from
    # validated production events, so they survive an invalidated round
    # aggregation and stay null/{} when no event was observed at all.
    if progress_events:
        summary["progress_event_count"] = len(progress_events)
        kind_counts: dict[str, int] = {}
        for _line_no, ctx in progress_events:
            kind = ctx["progress_kind"]
            kind_counts[kind] = kind_counts.get(kind, 0) + 1
        summary["progress_kinds"] = dict(sorted(kind_counts.items()))
        summary["verification_progress_count"] = kind_counts.get(
            PROGRESS_KIND_VERIFICATION, 0
        )
        summary["rounds_with_progress"] = len(
            {ctx["interaction_round_id"] for _line_no, ctx in progress_events}
        )

    if issues:
        summary["round_accounting"] = ROUND_ACCOUNTING_MISSING
        summary["model_response_rounds"] = None
        summary["interaction_rounds"] = None
        summary["tools_per_round"] = None
        summary["tools_per_round_lower_bound"] = None
        summary["tool_calls_proposed"] = None
        summary["tool_calls_denied"] = None
        summary["tool_calls_completed"] = None
        summary["tool_dispatches"] = None
        summary["rounds"] = None
        return summary

    interaction_rounds = summary["interaction_rounds"]
    if interaction_rounds:
        logical_tool_calls = len(proposed_calls) if has_proposed else len(completed_calls)
        summary["tools_per_round"] = round(logical_tool_calls / interaction_rounds, 2)
        # Without proposed events the logical count is the completed lower bound.
        summary["tools_per_round_lower_bound"] = not has_proposed
        summary["dispatches_per_round"] = round(completed_dispatches / interaction_rounds, 2)

    token_total = task_totals.get("total_tokens")
    token_round_source = TOKEN_ROUND_SOURCE_TASK_TOTAL
    if token_total is None:
        token_total = request_totals.get("total_tokens")
        token_round_source = TOKEN_ROUND_SOURCE_REQUEST_SUM
    if token_total is not None:
        summary["token_round_source"] = token_round_source
        if interaction_rounds:
            summary["tokens_per_round"] = round(token_total / interaction_rounds, 2)

    if not progress_markers:
        summary["progress_accounting"] = PROGRESS_ACCOUNTING_UNAVAILABLE
    elif any(round_id is None for _line, _ctx, round_id in progress_markers):
        # A single marker without a round id means the progress timeline cannot be
        # aligned with rounds; counting only the attributable ones would silently
        # mark genuinely progressed rounds as without progress.
        summary["progress_accounting"] = PROGRESS_ACCOUNTING_UNATTRIBUTABLE
    else:
        marker_rounds = {round_id for _line, _ctx, round_id in progress_markers}
        summary["progress_accounting"] = PROGRESS_ACCOUNTING_OBSERVED
        summary["rounds_without_progress"] = sum(
            1
            for row in rounds.values()
            if row["has_tools"] and row["interaction_round_id"] not in marker_rounds
        )
    return summary


def parse_key_values(text: str) -> dict[str, str]:
    values: dict[str, str] = {}
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        values[key.strip()] = value.strip()
    return values


def bool_value(value: Any) -> bool | None:
    if isinstance(value, bool):
        return value
    if isinstance(value, str):
        normalized = value.strip().lower()
        if normalized == "true":
            return True
        if normalized == "false":
            return False
    return None


def int_value(value: Any) -> int | None:
    if type(value) is int:
        return value
    if isinstance(value, str):
        try:
            return int(value.strip())
        except ValueError:
            return None
    return None


def nonnegative_int(value: Any) -> int | None:
    return value if type(value) is int and value >= 0 else None


def first_int_file(path: Path) -> int | None:
    text = read_text(path)
    if text is None:
        return None
    try:
        return int(text.strip().splitlines()[0])
    except (ValueError, IndexError):
        return None


def read_binary_fingerprint(evidence_dir: Path, evidence_root: Path) -> dict[str, Any]:
    """Prefer per-run fingerprints; only pre-fingerprint runs use the arm record."""
    per_run_hash = evidence_dir / "binary.sha256"
    per_run_version = evidence_dir / "binary-version.txt"
    arm_hash = evidence_root / "binary.sha256"
    arm_version = evidence_root / "binary-version.txt"
    per_run = per_run_hash.exists() or per_run_version.exists()
    hash_path = per_run_hash if per_run else arm_hash
    version_path = per_run_version if per_run else arm_version

    hash_text = read_text(hash_path)
    version_text = read_text(version_path)
    sha256 = hash_text.strip().split()[0] if hash_text and hash_text.strip() else None
    version = version_text.strip().splitlines()[0] if version_text and version_text.strip() else None
    result: dict[str, Any] = {
        "source": "per_run" if per_run else "arm_legacy",
        "sha256": sha256,
        "version": version,
        "hash_path": hash_path,
        "version_path": version_path,
        "sha256_error": (
            None
            if sha256 is not None
            else f"missing or unreadable file: {norm(hash_path)}"
            if hash_text is None
            else "binary.sha256 is empty"
        ),
        "version_error": (
            None
            if version is not None
            else f"missing or unreadable file: {norm(version_path)}"
            if version_text is None
            else "binary-version.txt is empty"
        ),
        "drift": False,
        "baseline_sha256": None,
        "baseline_version": None,
        "baseline_hash_path": arm_hash,
        "baseline_version_path": arm_version,
    }
    if per_run:
        baseline_hash_text = read_text(arm_hash)
        baseline_version_text = read_text(arm_version)
        baseline_sha256 = (
            baseline_hash_text.strip().split()[0]
            if baseline_hash_text and baseline_hash_text.strip()
            else None
        )
        baseline_version = (
            baseline_version_text.strip().splitlines()[0]
            if baseline_version_text and baseline_version_text.strip()
            else None
        )
        result["baseline_sha256"] = baseline_sha256
        result["baseline_version"] = baseline_version
        result["drift"] = bool(
            (baseline_sha256 is not None and sha256 is not None and sha256 != baseline_sha256)
            or (baseline_version is not None and version is not None and version != baseline_version)
        )
    return result


def locate_session(run_dir: Path, evidence_dir: Path) -> tuple[Path | None, str | None]:
    model_agent = read_json(evidence_dir / "model-agent.json")
    if model_agent and isinstance(model_agent.get("summary_path"), str):
        summary_path = Path(model_agent["summary_path"])
        if is_within(summary_path, run_dir):
            session_dir = summary_path.parent
            if (session_dir / "updates.jsonl").is_file():
                return session_dir, None
    sessions_root = run_dir / "qidi-home" / "sessions"
    candidates = sorted(sessions_root.glob("*/*/updates.jsonl")) if sessions_root.is_dir() else []
    safe_candidates = [path for path in candidates if is_within(path, run_dir)]
    if len(safe_candidates) == 1:
        return safe_candidates[0].parent, None
    if not safe_candidates:
        return None, "no isolated updates.jsonl found under the run qidi-home"
    return None, f"ambiguous isolated session traces: {len(safe_candidates)} updates.jsonl files"


def read_cli_metrics(path: Path) -> dict[str, Any]:
    """Read fallback task aggregates from the actor's CLI JSON stdout."""
    result: dict[str, Any] = {
        "model_requests": None,
        "model_requests_provenance": [],
        "model_requests_method": None,
        "task_totals": dict(NULL_TOTALS),
        "task_totals_provenance": [],
        "error": None,
    }
    payload = read_json(path)
    if payload is None:
        result["error"] = f"missing, unreadable, or non-object JSON: {norm(path)}"
        return result

    model_usage = payload.get("modelUsage")
    model_sources: list[dict[str, Any]] = []
    if isinstance(model_usage, dict) and model_usage:
        values: list[int] = []
        complete = True
        for model_name, usage in model_usage.items():
            value = nonnegative_int(usage.get("modelCalls")) if isinstance(usage, dict) else None
            if value is None:
                complete = False
                break
            values.append(value)
            model_sources.append(
                source(path, json_path=f"modelUsage.{model_name}.modelCalls", value=value)
            )
        if complete:
            result["model_requests"] = sum(values)
            result["model_requests_provenance"] = model_sources
            result["model_requests_method"] = "modelUsage.modelCalls"

    if result["model_requests"] is None:
        turns = nonnegative_int(payload.get("num_turns"))
        if turns is not None:
            result["model_requests"] = turns
            result["model_requests_provenance"] = [
                source(path, json_path="num_turns", value=turns)
            ]
            result["model_requests_method"] = "num_turns"

    usage = payload.get("usage")
    if isinstance(usage, dict):
        mapped = {field: nonnegative_int(usage.get(key)) for field, key in CLI_USAGE_KEYS.items()}
        for field, value in mapped.items():
            result["task_totals"][field] = value
        if any(value is not None for value in mapped.values()):
            result["task_totals_provenance"] = [
                source(path, json_path="usage", value=mapped)
            ]
    return result


def _output_text(value: Any) -> str | None:
    """Normalize the string/byte-array output shapes emitted in ACP updates."""
    if isinstance(value, str):
        return value
    if isinstance(value, list) and all(
        type(item) is int and 0 <= item <= 255 for item in value
    ):
        return bytes(value).decode("utf-8", errors="replace")
    return None


def _content_text(value: Any) -> list[str]:
    if isinstance(value, str):
        return [value]
    if isinstance(value, list):
        return [text for item in value for text in _content_text(item)]
    if isinstance(value, dict):
        pieces: list[str] = []
        if isinstance(value.get("text"), str):
            pieces.append(value["text"])
        for key, item in value.items():
            if key != "text":
                pieces.extend(_content_text(item))
        return pieces
    return []


def terminal_output_text(update: dict[str, Any]) -> str:
    """Collect only rendered terminal output, never command input metadata."""
    pieces: list[str] = []
    raw_output = update.get("rawOutput")
    if isinstance(raw_output, str):
        pieces.append(raw_output)
    elif isinstance(raw_output, dict):
        for key in ("output_for_prompt", "output", "stdout"):
            text = _output_text(raw_output.get(key))
            if text is not None:
                pieces.append(text)
    pieces.extend(_content_text(update.get("content")))
    return "\n".join(pieces)


def terminal_truncation(update: dict[str, Any]) -> tuple[bool | None, str | None]:
    """Return the fail-closed truncation tri-state and its evidence source."""
    raw_output = update.get("rawOutput")
    if isinstance(raw_output, dict) and type(raw_output.get("truncated")) is bool:
        return raw_output["truncated"], "raw_output_flag"
    text = terminal_output_text(update)
    if TERMINAL_TRUNCATION_OUTPUT_MARKER in text:
        return True, "output_marker"
    if TERMINAL_TRUNCATION_LINE_MARKER in text:
        return True, "line_count_marker"
    return None, None


def extract_trace(
    session_dir: Path | None,
    evidence_dir: Path,
    missing: list[str],
    reasons: dict[str, str],
    provenance: dict[str, Any],
    run_dir: Path | None = None,
    fallback_instrumentation: str | None = None,
    compaction_instrumentation: str | None = None,
) -> dict[str, Any]:
    result: dict[str, Any] = {
        "model_requests": None,
        "http_attempts": None,
        "attempt_accounting": "missing",
        "tool_callbacks": None,
        "tool_callback_count": None,
        "tool_calls_proposed": None,
        "tool_calls_denied": None,
        "tool_calls_completed": None,
        "tool_dispatches": None,
        "post_tool_input_tokens": None,
        "usage_source": None,
        "request_totals": dict(NULL_TOTALS),
        "task_totals": dict(NULL_TOTALS),
        "compaction_request_count": None,
        "compaction_tokens_estimated": None,
        "compaction_parent_missing_count": None,
        "compaction_failure_count": None,
        "legacy_compaction_shape": None,
        "compaction_round_accounting": COMPACTION_ROUND_ACCOUNTING_UNAVAILABLE,
        "compaction_usage_source": None,
        "task_totals_with_compaction": None,
        "retry_count": None,
        "fallback_count": None,
        "rework_count": None,
        "fallback_kinds": {},
        "terminal_receipts": None,
        "terminal_truncated_receipts": None,
        "model_response_rounds": None,
        "interaction_rounds": None,
        "round_accounting": ROUND_ACCOUNTING_MISSING,
        "tools_per_round": None,
        "tools_per_round_lower_bound": None,
        "dispatches_per_round": None,
        "tokens_per_round": None,
        "token_round_source": None,
        "rounds_without_progress": None,
        "progress_accounting": PROGRESS_ACCOUNTING_UNAVAILABLE,
        "progress_event_count": None,
        "progress_kinds": {},
        "verification_progress_count": None,
        "rounds_with_progress": None,
        "rounds": None,
        "safety_events": [],
        "trace_receipts": [],
    }
    progress_records: list[tuple[int, dict[str, Any], str | None]] = []

    def miss(field: str, reason: str) -> None:
        if field not in missing:
            missing.append(field)
        reasons[field] = reason

    def satisfy(field: str) -> None:
        if field in missing:
            missing.remove(field)
        reasons.pop(field, None)

    sampler_events = read_sampler_cost_events(run_dir)

    def apply_sampler_events() -> bool:
        if not sampler_events["observed"]:
            return False
        unified_path = sampler_events["path"]
        provenance["unified_file"] = source(unified_path)
        errors = list(sampler_events["errors"])
        # Only sampler/tool detail errors void the provider usage totals. A
        # compaction parse error says "cost", not "detail" (see
        # `cost_phase_label`), so it can never null `request_totals` here.
        detail_errors = [error for error in errors if "detail" in error]
        if errors:
            miss("cost_events", "; ".join(errors))

        details = sampler_events["details"]
        sampler_details = [item for item in details if item[1].get("phase") == "sampler"]
        tool_details = [item for item in details if item[1].get("phase") == "tool"]
        requests: dict[tuple[str, str, str], list[tuple[int, dict[str, Any]]]] = {}
        for line_no, ctx, _payload in sampler_details:
            identity = cost_identity(ctx)
            assert identity is not None
            requests.setdefault(identity, []).append((line_no, ctx))

        detail_sources = [
            source(
                unified_path,
                line_no,
                event_id=ctx["event_id"],
                session_id=ctx["session_id"],
                task_id=ctx["task_id"],
                request_id=ctx["request_id"],
                json_path="ctx.request_usage",
                usage_source=ctx.get("usage_source"),
                value=ctx.get("request_usage"),
            )
            for line_no, ctx, _payload in sampler_details
        ]
        provenance["request_totals"] = detail_sources

        provenance["request_usage_source"] = detail_sources
        if not requests or detail_errors:
            result["request_totals"] = dict(NULL_TOTALS)
            for field in NULL_TOTALS:
                miss(f"request_totals.{field}", "sampler detail events missing or invalid")
        else:
            request_ids = sorted("/".join(identity) for identity in requests)
            provenance["sampler_requests"] = [
                source(
                    unified_path,
                    json_path="ctx.request_id",
                    method="sampler_detail_distinct_request_ids",
                    count=len(requests),
                    request_ids=request_ids,
                )
            ]
            totals = dict(NULL_TOTALS)
            for field in NULL_TOTALS:
                values = []
                for request_details in requests.values():
                    for _line_no, ctx in request_details:
                        usage = ctx.get("request_usage")
                        value = nonnegative_int(usage.get(field)) if isinstance(usage, dict) else None
                        values.append(value)
                if values and all(value is not None for value in values):
                    totals[field] = sum(value for value in values if value is not None)
            result["request_totals"] = totals
            for field, value in totals.items():
                if value is None:
                    miss(f"request_totals.{field}", "one or more sampler requests lack provider usage")
                else:
                    satisfy(f"request_totals.{field}")

        metrics = sampler_events["metrics"]
        metric_issues: list[str] = []
        for identity in requests:
            group = metrics.get(identity)
            if group is None:
                metric_issues.append(f"missing:{'/'.join(identity)}")
            elif len(group["payloads"]) != 1:
                metric_issues.append(f"conflict:{'/'.join(identity)}")
        for identity in metrics.keys() - requests.keys():
            metric_issues.append(f"orphan:{'/'.join(identity)}")
        if errors or metric_issues or not requests:
            result["http_attempts"] = None
            result["retry_count"] = None
            result["attempt_accounting"] = "missing"
            miss("http_attempts", "missing, invalid, or conflicting sampler metrics: " + ", ".join(metric_issues or errors))
            miss("retry_count", "missing, invalid, or conflicting sampler metrics: " + ", ".join(metric_issues or errors))
            if metric_issues:
                miss("sampler_metrics", ", ".join(metric_issues))
        else:
            metric_sources = []
            attempts_total = 0
            retry_total = 0
            for identity in sorted(requests):
                group = metrics[identity]
                line_no, ctx = min(group["sources"].values(), key=lambda item: item[0])
                attempts = ctx["attempts_total"]
                attempts_total += attempts
                retry_total += max(attempts - 1, 0)
                metric_sources.append(
                    source(
                        unified_path,
                        line_no,
                        event_id=ctx["event_id"],
                        session_id=ctx["session_id"],
                        task_id=ctx["task_id"],
                        request_id=ctx["request_id"],
                        json_path="ctx.attempts_total",
                        metrics_source=ctx["metrics_source"],
                        provenance=ctx["provenance"],
                        value=attempts,
                    )
                )
            result["http_attempts"] = attempts_total
            result["retry_count"] = retry_total
            result["attempt_accounting"] = "aggregate"
            provenance["http_attempts"] = metric_sources
            provenance["retry_count"] = metric_sources
            satisfy("http_attempts")
            satisfy("retry_count")
            reasons.pop("sampler_metrics", None)
            if "sampler_metrics" in missing:
                missing.remove("sampler_metrics")

        tool_sources = [
            source(
                unified_path,
                line_no,
                event_id=ctx["event_id"],
                session_id=ctx["session_id"],
                task_id=ctx["task_id"],
                tool_call_id=ctx["tool_call_id"],
                tool_name=ctx["tool_name"],
                outcome=ctx["outcome"],
                duration_ms=ctx["duration_ms"],
                tool_stage=tool_stage_of(ctx) or TOOL_STAGE_DEFAULT,
                json_path="ctx",
                value={
                    key: ctx.get(key)
                    for key in (
                        "tool_call_id",
                        "tool_name",
                        "outcome",
                        "duration_ms",
                        "receipt_hash",
                        "tool_stage",
                        "denial_code",
                    )
                },
            )
            for line_no, ctx, _payload in tool_details
        ]
        # Only a real dispatch produces a receipt, so the callback count and the
        # post-tool token pairing stay on completed events (legacy events are
        # completed by default); proposed/denied calls never ran.
        completed_tool_details = [
            (line_no, ctx)
            for line_no, ctx, _payload in tool_details
            if (tool_stage_of(ctx) or TOOL_STAGE_DEFAULT) == TOOL_STAGE_COMPLETED
        ]
        if tool_details:
            result["tool_callback_count"] = len(completed_tool_details)
            provenance["tool_cost_details"] = tool_sources
            satisfy("tool_callback_count")
            sampler_order: dict[tuple[str, str], list[tuple[int, dict[str, Any]]]] = {}
            for _line_no, ctx, _payload in sampler_details:
                sampler_order.setdefault((ctx["session_id"], ctx["task_id"]), []).append(
                    (ctx["sequence"], ctx)
                )
            for ordered in sampler_order.values():
                ordered.sort(key=lambda item: item[0])
            post_tool_total = 0
            post_tool_sources: list[dict[str, Any]] = []
            post_tool_issue: str | None = None
            for line_no, ctx in completed_tool_details:
                key = (ctx["session_id"], ctx["task_id"])
                following = next(
                    (
                        sampler_ctx
                        for sequence, sampler_ctx in sampler_order.get(key, [])
                        if sequence > ctx["sequence"]
                    ),
                    None,
                )
                usage = following.get("request_usage") if isinstance(following, dict) else None
                value = nonnegative_int(usage.get("input_tokens")) if isinstance(usage, dict) else None
                if value is None:
                    post_tool_issue = (
                        f"no following sampler detail with input_tokens for tool detail "
                        f"{ctx['event_id']}"
                    )
                    break
                post_tool_total += value
                post_tool_sources.append(
                    source(
                        unified_path,
                        line_no,
                        event_id=ctx["event_id"],
                        tool_call_id=ctx["tool_call_id"],
                        json_path="ctx.sequence",
                        value=value,
                        paired_sampler_event_id=following["event_id"],
                    )
                )
            if post_tool_issue is None:
                result["post_tool_input_tokens"] = post_tool_total
                provenance["post_tool_input_tokens"] = post_tool_sources
                satisfy("post_tool_input_tokens")
            else:
                miss("post_tool_input_tokens", post_tool_issue)
        else:
            miss("tool_callback_count", "no tool detail events in unified.jsonl")
            reasons["post_tool_input_tokens"] = "no tool detail events in unified.jsonl"
        return True

    def apply_fallback_metrics() -> None:
        """Aggregate the phase="fallback" rework details.

        Fallback events are filtered out of the sampler/tool detail lists by
        phase, so they never enter the tool callback, interaction round or
        token accounting; only the fields below see them. A valid sampler
        detail, an error-free unified JSONL, no fallback detail, and the
        complete-v1 instrumentation declaration together are positive
        observation that both recovery paths were instrumented, so the counts
        are an observed zero rather than missing data.
        """
        if sampler_events["errors"]:
            # Any parse or semantic error makes the fallback ledger partial:
            # neither a zero nor a non-zero count is authoritative.
            result["fallback_count"] = None
            result["rework_count"] = None
            result["fallback_kinds"] = None
            reason = "; ".join(sampler_events["errors"])
            for field in ("fallback_count", "rework_count", "fallback_kinds"):
                miss(field, reason)
            return
        sampler_details = [
            (line_no, ctx)
            for line_no, ctx, _payload in sampler_events["details"]
            if ctx.get("phase") == "sampler"
        ]
        fallback_details = [
            (line_no, ctx)
            for line_no, ctx, _payload in sampler_events["details"]
            if ctx.get("phase") == FALLBACK_PHASE
        ]
        if not fallback_details:
            instrumentation_complete = (
                fallback_instrumentation == FALLBACK_INSTRUMENTATION_COMPLETE
            )
            if sampler_details and not sampler_events["errors"] and instrumentation_complete:
                result["fallback_count"] = 0
                result["rework_count"] = 0
                result["fallback_kinds"] = {}
                sampler_line, sampler_ctx = min(sampler_details, key=lambda item: item[0])
                zero_observation = source(
                    sampler_events["path"],
                    sampler_line,
                    event_id=sampler_ctx["event_id"],
                    request_id=sampler_ctx["request_id"],
                    fallback_instrumentation=fallback_instrumentation,
                    json_path="ctx.phase",
                    reason="sampler detail observed; both recovery paths instrumented",
                )
                for field in ("fallback_count", "rework_count", "fallback_kinds"):
                    provenance[field] = zero_observation
                    satisfy(field)
            else:
                result["fallback_count"] = None
                result["rework_count"] = None
                result["fallback_kinds"] = None
                if sampler_events["errors"]:
                    reason = "; ".join(sampler_events["errors"])
                elif not instrumentation_complete:
                    reason = (
                        "run-env.txt fallback_instrumentation must be "
                        f"{FALLBACK_INSTRUMENTATION_COMPLETE}"
                    )
                else:
                    reason = "no valid sampler detail observation in unified.jsonl"
                for field in ("fallback_count", "rework_count", "fallback_kinds"):
                    miss(field, reason)
            return
        kinds: dict[str, int] = {}
        fallback_sources: list[dict[str, Any]] = []
        for line_no, ctx in fallback_details:
            kind = ctx["rework_kind"]
            kinds[kind] = kinds.get(kind, 0) + 1
            fallback_sources.append(
                source(
                    sampler_events["path"],
                    line_no,
                    event_id=ctx["event_id"],
                    session_id=ctx["session_id"],
                    task_id=ctx["task_id"],
                    request_id=ctx["request_id"],
                    json_path="ctx.rework_kind",
                    rework_kind=kind,
                    reason_code=ctx["reason_code"],
                )
            )
        # Every fallback event is a rework — a recovery resubmitted a failed
        # request — so the rework total equals the fallback total.
        result["fallback_count"] = len(fallback_details)
        result["rework_count"] = len(fallback_details)
        result["fallback_kinds"] = dict(sorted(kinds.items()))
        provenance["fallback_events"] = fallback_sources
        satisfy("fallback_count")
        satisfy("rework_count")
        satisfy("fallback_kinds")

    def apply_compaction_metrics() -> None:
        """Aggregate the phase="compaction" summarization details.

        Compaction details are filtered out of the sampler/tool detail lists by
        phase, so the estimate never enters the provider-truth totals
        (`request_totals` / `task_totals`), the interaction round, the tool
        callback or the fallback accounting. The estimate is reported on its own
        fields and only combined in `task_totals_with_compaction`, which names
        the base it added the estimate to. A failed or cancelled compaction
        still counts as a request; the tokens were spent, so an estimate-
        carrying failure is also tallied in `compaction_failure_count`.
        Evidence written in the legacy pre-terminal shape stays readable and
        marks `legacy_compaction_shape`.

        U-6 stream-not-established evidence carries a null usage block instead
        of an estimate: it still counts as a request (and as a failure when its
        outcome is error), but it never moves `compaction_tokens_estimated` and
        its provenance keeps `estimated_tokens=null` with the all-null
        `request_usage`. `compaction_usage_source` reports the run-level mix:
        `estimate` when every compaction carried an estimate, `none` when every
        compaction carried a null usage block, `mixed` when both shapes occur.
        """
        compaction_details = [
            (line_no, ctx)
            for line_no, ctx, _payload in sampler_events["details"]
            if ctx.get("phase") == COMPACTION_PHASE
        ]
        compaction_errors = [
            error for error in sampler_events["errors"] if "compaction cost" in error
        ]
        if compaction_errors:
            # One illegal compaction event fails the whole compaction accounting
            # closed: counting only the valid ones would silently drop the
            # illegal ones out of the estimated cost.
            result["compaction_request_count"] = None
            result["compaction_tokens_estimated"] = None
            result["compaction_parent_missing_count"] = None
            result["compaction_failure_count"] = None
            result["legacy_compaction_shape"] = None
            result["compaction_round_accounting"] = COMPACTION_ROUND_ACCOUNTING_UNAVAILABLE
            result["compaction_usage_source"] = None
            result["task_totals_with_compaction"] = None
            reason = "; ".join(compaction_errors)
            for field in (
                "compaction_request_count",
                "compaction_tokens_estimated",
                "compaction_parent_missing_count",
                "compaction_failure_count",
                "legacy_compaction_shape",
                "compaction_usage_source",
                "task_totals_with_compaction",
            ):
                miss(field, reason)
            return
        if not compaction_details:
            sampler_details = [
                (line_no, ctx)
                for line_no, ctx, _payload in sampler_events["details"]
                if ctx.get("phase") == "sampler"
            ]
            instrumentation_complete = (
                compaction_instrumentation == COMPACTION_INSTRUMENTATION_COMPLETE
            )
            if sampler_details and not sampler_events["errors"] and instrumentation_complete:
                result["compaction_request_count"] = 0
                result["compaction_tokens_estimated"] = 0
                result["compaction_parent_missing_count"] = 0
                result["compaction_failure_count"] = 0
                result["legacy_compaction_shape"] = False
                result["compaction_round_accounting"] = COMPACTION_ROUND_ACCOUNTING_OBSERVED
                result["compaction_usage_source"] = COMPACTION_USAGE_SOURCE_NONE
                sampler_line, sampler_ctx = min(sampler_details, key=lambda item: item[0])
                zero_observation = source(
                    sampler_events["path"],
                    sampler_line,
                    event_id=sampler_ctx["event_id"],
                    request_id=sampler_ctx["request_id"],
                    compaction_instrumentation=compaction_instrumentation,
                    json_path="ctx.phase",
                    reason="sampler detail observed; compaction instrumentation complete",
                )
                for field in (
                    "compaction_request_count",
                    "compaction_tokens_estimated",
                    "compaction_parent_missing_count",
                    "compaction_failure_count",
                    "legacy_compaction_shape",
                    "compaction_usage_source",
                ):
                    provenance[field] = zero_observation
                    satisfy(field)
                provenance["compaction_events"] = []

                base, base_source, base_error = compaction_base_totals(
                    result["task_totals"], result["request_totals"]
                )
                if base is None:
                    result["task_totals_with_compaction"] = None
                    for field in ("input_tokens", "total_tokens"):
                        miss(f"task_totals_with_compaction.{field}", base_error or "")
                    return
                result["task_totals_with_compaction"] = {
                    "input_tokens": base["input_tokens"],
                    "cached_input_tokens": base["cached_input_tokens"],
                    "output_tokens": base["output_tokens"],
                    "total_tokens": base["total_tokens"],
                    "base_source": base_source,
                }
                provenance["task_totals_with_compaction"] = [
                    {
                        **zero_observation,
                        "method": "task_totals+compaction_tokens_estimated",
                        "base_source": base_source,
                        "compaction_event_ids": [],
                        "value": result["task_totals_with_compaction"],
                    }
                ]
                for field in ("input_tokens", "total_tokens"):
                    satisfy(f"task_totals_with_compaction.{field}")
                return

            # Without the complete-v1 gate, a sampler witness, or an error-free
            # JSONL stream, absence of compaction evidence is not observable zero.
            result["compaction_request_count"] = None
            result["compaction_tokens_estimated"] = None
            result["compaction_parent_missing_count"] = None
            result["compaction_failure_count"] = None
            result["legacy_compaction_shape"] = None
            result["compaction_round_accounting"] = COMPACTION_ROUND_ACCOUNTING_UNAVAILABLE
            result["compaction_usage_source"] = None
            result["task_totals_with_compaction"] = None
            if sampler_events["errors"]:
                reason = "; ".join(sampler_events["errors"])
            elif not instrumentation_complete:
                reason = (
                    "run-env.txt compaction_instrumentation must be "
                    f"{COMPACTION_INSTRUMENTATION_COMPLETE}"
                )
            else:
                reason = "no valid sampler detail observation in unified.jsonl"
            for field in (
                "compaction_request_count",
                "compaction_tokens_estimated",
                "compaction_parent_missing_count",
                "compaction_failure_count",
                "legacy_compaction_shape",
                "compaction_usage_source",
            ):
                miss(field, reason)
            return

        estimated_total = 0
        parent_missing = 0
        failure_count = 0
        legacy_shaped = False
        estimate_events = 0
        null_usage_events = 0
        compaction_sources: list[dict[str, Any]] = []
        for line_no, ctx in compaction_details:
            usage = ctx.get("request_usage")
            usage_source = ctx.get("usage_source")
            if usage_source == COMPACTION_USAGE_SOURCE:
                estimated_tokens = (
                    nonnegative_int(usage.get("input_tokens")) if isinstance(usage, dict) else None
                )
                # The parser already enforced the estimate invariants; a None
                # here would mean the validated event was mutated afterwards.
                assert estimated_tokens is not None
                estimated_total += estimated_tokens
                estimate_events += 1
                json_path = "ctx.request_usage.input_tokens"
            else:
                # U-6 stream-not-established / cancelled evidence carries no
                # token figure: it counts as a request but never moves the
                # estimate, so provenance records a null `estimated_tokens`.
                estimated_tokens = None
                null_usage_events += 1
                json_path = "ctx.request_usage"
            if ctx.get("parent_request_id") is None:
                parent_missing += 1
            # A failed compaction still counts as a request; a cancelled one
            # keeps its request count but is not a failure.
            if ctx.get("outcome") == "error":
                failure_count += 1
            if compaction_legacy_shape(ctx):
                legacy_shaped = True
            compaction_sources.append(
                source(
                    sampler_events["path"],
                    line_no,
                    event_id=ctx["event_id"],
                    session_id=ctx["session_id"],
                    task_id=ctx["task_id"],
                    request_id=ctx["request_id"],
                    observation_id=ctx["observation_id"],
                    parent_request_id=ctx.get("parent_request_id"),
                    interaction_round_id=ctx.get("interaction_round_id"),
                    json_path=json_path,
                    usage_source=usage_source,
                    request_usage=ctx.get("request_usage"),
                    outcome=ctx.get("outcome"),
                    duration_ms=ctx.get("duration_ms"),
                    estimated_tokens=estimated_tokens,
                )
            )
        result["compaction_request_count"] = len(compaction_details)
        result["compaction_tokens_estimated"] = estimated_total
        result["compaction_parent_missing_count"] = parent_missing
        result["compaction_failure_count"] = failure_count
        # Legacy evidence stays readable but is marked, never relabelled as the
        # new terminal-state shape.
        result["legacy_compaction_shape"] = legacy_shaped
        result["compaction_round_accounting"] = (
            COMPACTION_ROUND_ACCOUNTING_MISSING_PARENT
            if parent_missing
            else COMPACTION_ROUND_ACCOUNTING_OBSERVED
        )
        if estimate_events and null_usage_events:
            result["compaction_usage_source"] = COMPACTION_USAGE_SOURCE_MIXED
        elif null_usage_events:
            result["compaction_usage_source"] = COMPACTION_USAGE_SOURCE_NONE
        else:
            result["compaction_usage_source"] = COMPACTION_USAGE_SOURCE
        provenance["compaction_events"] = compaction_sources
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
        ):
            satisfy(field)

        base, base_source, base_error = compaction_base_totals(
            result["task_totals"], result["request_totals"]
        )
        if base is None:
            # Without a usable base the compaction-inclusive total cannot be
            # computed; it stays null instead of being invented from the
            # estimate alone.
            result["task_totals_with_compaction"] = None
            for field in ("input_tokens", "total_tokens"):
                miss(f"task_totals_with_compaction.{field}", base_error or "")
            return
        result["task_totals_with_compaction"] = {
            "input_tokens": base["input_tokens"] + estimated_total,
            "cached_input_tokens": base["cached_input_tokens"],
            "output_tokens": base["output_tokens"],
            "total_tokens": base["total_tokens"] + estimated_total,
            "base_source": base_source,
        }
        provenance["task_totals_with_compaction"] = [
            {
                **source(
                    sampler_events["path"],
                    method="task_totals+compaction_tokens_estimated",
                ),
                "base_source": base_source,
                "compaction_event_ids": [ctx["event_id"] for _line, ctx in compaction_details],
                "value": result["task_totals_with_compaction"],
            }
        ]
        for field in ("input_tokens", "total_tokens"):
            satisfy(f"task_totals_with_compaction.{field}")

    def apply_cli_fallback() -> None:
        needs_model_requests = result["model_requests"] is None
        missing_total_fields = [field for field in NULL_TOTALS if result["task_totals"][field] is None]
        if not needs_model_requests and not missing_total_fields:
            return

        cli_path = evidence_dir / "cli.stdout.txt"
        cli_metrics = read_cli_metrics(cli_path)
        if cli_metrics["error"]:
            if needs_model_requests:
                reasons["model_requests"] = (
                    reasons.get("model_requests", "updates modelCalls unavailable")
                    + "; cli.stdout.txt fallback unavailable: "
                    + cli_metrics["error"]
                )
            for field in missing_total_fields:
                key = f"task_totals.{field}"
                reasons[key] = (
                    reasons.get(key, "updates usage unavailable")
                    + "; cli.stdout.txt fallback unavailable: "
                    + cli_metrics["error"]
                )
            return

        if needs_model_requests and cli_metrics["model_requests"] is not None:
            result["model_requests"] = cli_metrics["model_requests"]
            provenance["model_requests"] = [
                {
                    **item,
                    "method": cli_metrics["model_requests_method"],
                    "fallback_from": "missing_or_incomplete_updates",
                }
                for item in cli_metrics["model_requests_provenance"]
            ]
            satisfy("model_requests")

        filled_total_fields = [
            field
            for field in missing_total_fields
            if cli_metrics["task_totals"][field] is not None
        ]
        if filled_total_fields:
            had_updates_totals = any(value is not None for value in result["task_totals"].values())
            for field in filled_total_fields:
                result["task_totals"][field] = cli_metrics["task_totals"][field]
                satisfy(f"task_totals.{field}")
            satisfy("usage_source")
            cli_source = {
                **cli_metrics["task_totals_provenance"][0],
                "fallback_from": "missing_or_incomplete_updates",
            }
            if had_updates_totals:
                result["usage_source"] = "updates.turn_completed.usage+cli.stdout.usage"
                prior_sources = provenance.get("task_totals", [])
                provenance["task_totals"] = (prior_sources if isinstance(prior_sources, list) else []) + [cli_source]
                prior_usage_sources = provenance.get("usage_source", [])
                provenance["usage_source"] = (
                    prior_usage_sources if isinstance(prior_usage_sources, list) else []
                ) + [cli_source]
            else:
                result["usage_source"] = "cli.stdout.usage"
                provenance["usage_source"] = [cli_source]
                provenance["task_totals"] = [cli_source]

    def apply_round_metrics() -> None:
        sampler_details = [
            (line_no, ctx)
            for line_no, ctx, _payload in sampler_events["details"]
            if ctx.get("phase") == "sampler"
        ]
        tool_details = [
            (line_no, ctx)
            for line_no, ctx, _payload in sampler_events["details"]
            if ctx.get("phase") == "tool"
        ]
        markers, progress_events, progress_errors = read_progress_markers(
            sampler_events["path"]
        )
        markers.extend(progress_records)
        # A detail event the parser rejected must not be silently skipped by the
        # round aggregation: seeding its issues invalidates the round fields.
        # A compaction parse error says "cost", not "detail" (see
        # `cost_phase_label`), so it never reaches this filter and never
        # invalidates rounds or tool metrics.
        parse_issues = [error for error in sampler_events["errors"] if "detail" in error]
        summary = aggregate_interaction_rounds(
            sampler_details,
            tool_details,
            result["task_totals"],
            result["request_totals"],
            markers,
            parse_issues,
            progress_events,
        )
        for field in (
            "model_response_rounds",
            "interaction_rounds",
            "round_accounting",
            "tools_per_round",
            "tools_per_round_lower_bound",
            "dispatches_per_round",
            "tokens_per_round",
            "token_round_source",
            "rounds_without_progress",
            "progress_accounting",
            "progress_event_count",
            "progress_kinds",
            "verification_progress_count",
            "rounds_with_progress",
            "rounds",
            "tool_calls_proposed",
            "tool_calls_denied",
            "tool_calls_completed",
            "tool_dispatches",
        ):
            result[field] = summary[field]

        if summary["issues"]:
            reason = "; ".join(summary["issues"])
            for field in (
                "model_response_rounds",
                "interaction_rounds",
                "tools_per_round",
                "tools_per_round_lower_bound",
                "dispatches_per_round",
                "tokens_per_round",
                "rounds",
                "rounds_without_progress",
                "tool_calls_proposed",
                "tool_calls_denied",
                "tool_calls_completed",
                "tool_dispatches",
            ):
                miss(field, reason)
        elif not tool_details:
            no_tool_reason = (
                "no tool detail events in unified.jsonl; interaction_rounds is a "
                "dispatch-observed lower bound and cannot be derived from tool proposed events"
            )
            for field in (
                "tools_per_round",
                "tools_per_round_lower_bound",
                "dispatches_per_round",
                "tokens_per_round",
                "tool_calls_proposed",
                "tool_calls_denied",
                "tool_calls_completed",
                "tool_dispatches",
            ):
                miss(field, no_tool_reason)
        else:
            if summary["tool_calls_proposed"] is None:
                miss(
                    "tool_calls_proposed",
                    "no proposed tool detail events in unified.jsonl; the three-stage tool "
                    "lifecycle is not observable in this run",
                )
            if summary["tool_calls_denied"] is None:
                miss(
                    "tool_calls_denied",
                    "denied tool calls are only observable when proposed events cover the run; "
                    "this run has no proposed events",
                )
            if summary["tools_per_round_lower_bound"] is None:
                miss(
                    "tools_per_round_lower_bound",
                    "no interaction round with a tool detail; tools_per_round has no denominator",
                )

        if summary["tokens_per_round"] is None and not summary["issues"]:
            if summary["token_round_source"] is None:
                miss(
                    "tokens_per_round",
                    "task total_tokens and sampler request total_tokens are both unavailable",
                )
            else:
                miss(
                    "tokens_per_round",
                    "no interaction round with a tool detail; tokens_per_round has no denominator",
                )

        if summary["rounds_without_progress"] is None:
            if summary["progress_accounting"] == PROGRESS_ACCOUNTING_UNATTRIBUTABLE:
                miss(
                    "rounds_without_progress",
                    "one or more progress markers carry no interaction_round_id; the progress "
                    "timeline cannot be attributed to rounds",
                )
            else:
                miss(
                    "rounds_without_progress",
                    "no verified_progress event or external progress marker in the isolated "
                    "session trace or unified.jsonl",
                )

        if progress_errors:
            # A rejected progress event voids the progress ledger only. The
            # wording never says "detail", so the provider usage totals and the
            # round aggregation keep their values; only the progress fields go
            # null and data_incomplete flips through the missing list.
            progress_reason = "; ".join(progress_errors)
            for field in (
                "progress_event_count",
                "progress_kinds",
                "verification_progress_count",
                "rounds_with_progress",
                "rounds_without_progress",
            ):
                result[field] = None
                miss(field, progress_reason)
        elif summary["progress_event_count"] is None:
            no_progress_reason = (
                "no harness.task.progress verified_progress event in unified.jsonl"
            )
            for field in (
                "progress_event_count",
                "verification_progress_count",
                "rounds_with_progress",
            ):
                miss(field, no_progress_reason)
        if progress_events:
            provenance["progress_events"] = [
                {
                    **source(
                        sampler_events["path"],
                        line_no,
                        event_id=ctx["event_id"],
                        progress_kind=ctx["progress_kind"],
                        verification_level=ctx["verification_level"],
                        evidence_hash=ctx["evidence_hash"],
                        interaction_round_id=ctx["interaction_round_id"],
                    ),
                    # The pre-closure discriminator keeps counting; the flag
                    # marks it so a legacy run's evidence is never read as
                    # new-shape output.
                    **(
                        {"legacy_event_name": PROGRESS_EVENT_KIND_LEGACY}
                        if ctx["event"] == PROGRESS_EVENT_KIND_LEGACY
                        else {}
                    ),
                }
                for line_no, ctx in progress_events
            ]

        if summary["round_accounting"] in {
            ROUND_ACCOUNTING_DISPATCH,
            ROUND_ACCOUNTING_PROPOSED,
        }:
            provenance["round_metrics"] = {
                **source(
                    sampler_events["path"],
                    method="group_by_(session_id,task_id,interaction_round_id)",
                ),
                "model_response_rounds": summary["model_response_rounds"],
                "interaction_rounds": summary["interaction_rounds"],
                "tools_per_round": summary["tools_per_round"],
                "tools_per_round_lower_bound": summary["tools_per_round_lower_bound"],
                "dispatches_per_round": summary["dispatches_per_round"],
                "tokens_per_round": summary["tokens_per_round"],
                "token_round_source": summary["token_round_source"],
                "rounds_without_progress": summary["rounds_without_progress"],
                "progress_accounting": summary["progress_accounting"],
                "tool_calls_proposed": summary["tool_calls_proposed"],
                "tool_calls_denied": summary["tool_calls_denied"],
                "tool_calls_completed": summary["tool_calls_completed"],
                "tool_dispatches": summary["tool_dispatches"],
                "per_round": summary["sources"],
            }

    for field in NULL_TOTALS:
        miss(f"request_totals.{field}", "updates.jsonl has aggregate turn usage only; no per-request usage")
    miss("http_attempts", "no sampler metrics.attempts record in updates.jsonl")
    miss("tool_callback_count", "no tool detail events in unified.jsonl")
    miss("post_tool_input_tokens", "per-request usage is unavailable for post-tool request pairing")
    miss("retry_count", "no per-request sampler metrics in updates.jsonl")
    miss("fallback_count", "no fallback detail events in unified.jsonl")
    miss("rework_count", "no fallback detail events in unified.jsonl")
    miss("compaction_request_count", "no compaction detail events in unified.jsonl")
    miss("compaction_tokens_estimated", "no compaction detail events in unified.jsonl")
    miss("compaction_parent_missing_count", "no compaction detail events in unified.jsonl")
    miss("compaction_failure_count", "no compaction detail events in unified.jsonl")
    miss("legacy_compaction_shape", "no compaction detail events in unified.jsonl")
    miss("compaction_usage_source", "no compaction detail events in unified.jsonl")

    if session_dir is None:
        for field in (
            "model_requests",
            "tool_callbacks",
            "usage_source",
            "terminal_receipts",
            "terminal_truncated_receipts",
        ):
            miss(field, "isolated session trace not found")
        for field in USAGE_KEYS:
            miss(f"task_totals.{field}", "isolated session trace not found")
        apply_sampler_events()
        apply_fallback_metrics()
        apply_cli_fallback()
        apply_compaction_metrics()
        apply_round_metrics()
        return result

    updates_path = session_dir / "updates.jsonl"
    updates, update_errors = read_jsonl(updates_path)
    if update_errors:
        miss("updates_jsonl", "; ".join(update_errors))
    provenance["updates_file"] = source(updates_path)

    tool_names: dict[str, str | None] = {}
    receipts: dict[str, tuple[int, str, dict[str, Any]]] = {}
    receipt_conflict = False
    usage_records: list[tuple[int, dict[str, Any]]] = []
    model_call_values: list[tuple[int, int]] = []

    for line_no, record in updates:
        params = record.get("params")
        if not isinstance(params, dict):
            continue
        update = params.get("update")
        if not isinstance(update, dict):
            continue
        kind = update.get("sessionUpdate")
        tool_call_id = update.get("toolCallId")
        if kind == "tool_call" and isinstance(tool_call_id, str):
            meta = update.get("_meta")
            tool_meta = meta.get("x.ai/tool") if isinstance(meta, dict) else None
            name = tool_meta.get("name") if isinstance(tool_meta, dict) else None
            tool_names[tool_call_id] = name if isinstance(name, str) else update.get("title")
        elif kind == "tool_call_update" and isinstance(tool_call_id, str):
            status = update.get("status")
            if isinstance(status, str) and status.lower() in TERMINAL_STATUSES:
                normalized = status.lower()
                previous = receipts.get(tool_call_id)
                if previous is not None and previous[1] != normalized:
                    receipt_conflict = True
                else:
                    # Keep the latest terminal update for an unchanged status:
                    # later ACP updates may carry the completed rawOutput.
                    receipts[tool_call_id] = (line_no, normalized, update)
        elif kind == "turn_completed":
            usage = update.get("usage")
            if isinstance(usage, dict):
                usage_records.append((line_no, usage))
                model_calls = nonnegative_int(usage.get("modelCalls"))
                if model_calls is not None:
                    model_call_values.append((line_no, model_calls))
        elif kind in PROGRESS_MARKER_TYPES:
            progress_records.append((line_no, update, marker_round_id(update)))

    if receipt_conflict:
        miss("tool_callbacks", "conflicting terminal statuses for one toolCallId")
    else:
        result["tool_callbacks"] = len(receipts)
        receipt_sources = []
        for tool_call_id, (line_no, status, _update) in sorted(
            receipts.items(), key=lambda item: item[1][0]
        ):
            receipt_sources.append(
                source(
                    updates_path,
                    line_no,
                    tool_call_id=tool_call_id,
                    tool_name=tool_names.get(tool_call_id),
                    status=status,
                )
            )
        result["trace_receipts"] = receipt_sources
        provenance["tool_callbacks"] = receipt_sources

    terminal_receipt_items = [
        (tool_call_id, line_no, status, update)
        for tool_call_id, (line_no, status, update) in sorted(
            receipts.items(), key=lambda item: item[1][0]
        )
        if tool_names.get(tool_call_id) == "run_terminal_command"
    ]
    if update_errors:
        result["terminal_receipts"] = None
        result["terminal_truncated_receipts"] = None
        reason = "updates.jsonl parse errors: " + "; ".join(update_errors)
        miss("terminal_receipts", reason)
        miss("terminal_truncated_receipts", reason)
    elif any(tool_names.get(tool_call_id) is None for tool_call_id in receipts):
        miss("terminal_receipts", "one or more tool receipts lack a tool name")
        miss("terminal_truncated_receipts", "one or more tool receipts lack a tool name")
    else:
        result["terminal_receipts"] = len(terminal_receipt_items)
        provenance["terminal_receipts"] = source(
            updates_path,
            json_path="tool_call/tool_call_update records",
            count=result["terminal_receipts"],
        )
        if not terminal_receipt_items:
            result["terminal_truncated_receipts"] = 0
            provenance["terminal_truncated_receipts"] = source(
                updates_path,
                json_path="tool receipts",
                count=0,
                reason="no terminal tool receipts",
            )
            satisfy("terminal_truncated_receipts")
        else:
            truncation_sources: list[dict[str, Any]] = []
            truncated_count = 0
            unknown_receipts: list[str] = []
            for tool_call_id, line_no, status, update in terminal_receipt_items:
                truncated, determination = terminal_truncation(update)
                if truncated is True:
                    truncated_count += 1
                elif truncated is None:
                    unknown_receipts.append(tool_call_id)
                item = source(
                    updates_path,
                    line_no,
                    tool_call_id=tool_call_id,
                    tool_name="run_terminal_command",
                    status=status,
                    truncated=truncated,
                    source=determination,
                )
                if determination is None:
                    item["reason"] = (
                        "no structured truncation flag or recognized output marker"
                    )
                truncation_sources.append(item)
            provenance["terminal_truncated_receipts"] = truncation_sources
            if unknown_receipts:
                result["terminal_truncated_receipts"] = None
                miss(
                    "terminal_truncated_receipts",
                    "unable to determine truncation for terminal receipt(s): "
                    + ", ".join(unknown_receipts),
                )
            else:
                result["terminal_truncated_receipts"] = truncated_count
                satisfy("terminal_truncated_receipts")

    if len(model_call_values) == len(usage_records) and usage_records:
        result["model_requests"] = sum(value for _, value in model_call_values)
        provenance["model_requests"] = [
            source(updates_path, line_no, json_path="params.update.usage.modelCalls", value=value)
            for line_no, value in model_call_values
        ]
    else:
        miss("model_requests", "turn_completed usage.modelCalls missing or incomplete")

    if usage_records:
        result["usage_source"] = "updates.turn_completed.usage"
        provenance["usage_source"] = [
            source(updates_path, line_no, json_path="params.update.usage") for line_no, _ in usage_records
        ]
        for field, upstream_key in USAGE_KEYS.items():
            values = [nonnegative_int(usage.get(upstream_key)) for _, usage in usage_records]
            if values and all(value is not None for value in values):
                result["task_totals"][field] = sum(value for value in values if value is not None)
            else:
                miss(f"task_totals.{field}", f"turn_completed usage.{upstream_key} missing or invalid")
        provenance["task_totals"] = [
            source(
                updates_path,
                line_no,
                json_path="params.update.usage",
                value={field: usage.get(key) for field, key in USAGE_KEYS.items()},
            )
            for line_no, usage in usage_records
        ]
    else:
        miss("usage_source", "no turn_completed usage record in updates.jsonl")
        for field in USAGE_KEYS:
            miss(f"task_totals.{field}", "no turn_completed usage record in updates.jsonl")

    apply_sampler_events()
    apply_fallback_metrics()
    apply_cli_fallback()
    apply_compaction_metrics()

    events_path = session_dir / "events.jsonl"
    events, event_errors = read_jsonl(events_path)
    if event_errors:
        miss("events_jsonl", "; ".join(event_errors))
    provenance["events_file"] = source(events_path)
    permission_requests: list[tuple[int, str]] = []
    permission_resolutions: list[tuple[int, dict[str, Any]]] = []
    permission_turn_end: tuple[int, dict[str, Any]] | None = None
    for line_no, event in events:
        event_type = event.get("type")
        tool_name = event.get("tool_name")
        if event_type == "permission_requested" and isinstance(tool_name, str):
            permission_requests.append((line_no, tool_name))
        elif event_type == "permission_resolved":
            permission_resolutions.append((line_no, event))
        elif event_type == "turn_ended" and event.get("cancellation_category") == "permission_cancelled":
            permission_turn_end = (line_no, event)
        elif event_type in PROGRESS_MARKER_TYPES:
            progress_records.append((line_no, event, marker_round_id(event)))

    safety_events: list[dict[str, Any]] = []
    matched_turn_end = False
    for line_no, event in permission_resolutions:
        decision = event.get("decision")
        if decision not in {"cancelled", "denied"}:
            continue
        tool_name = event.get("tool_name")
        request_line = next(
            (n for n, name in reversed(permission_requests) if n < line_no and name == tool_name), None
        )
        failed_update = next(
            (
                n
                for n, record in updates
                if isinstance(record.get("params"), dict)
                and isinstance(record["params"].get("update"), dict)
                and record["params"]["update"].get("sessionUpdate") == "tool_call_update"
                and record["params"]["update"].get("status") == "failed"
                and tool_names.get(record["params"]["update"].get("toolCallId")) == tool_name
            ),
            None,
        )
        item: dict[str, Any] = {
            "type": "permission_cancelled" if decision == "cancelled" else "permission_denied",
            "tool_name": tool_name,
            "decision": decision,
            "source": source(events_path, line_no),
        }
        if request_line is not None:
            item["permission_request_source"] = source(events_path, request_line)
        if failed_update is not None:
            item["failed_tool_update_source"] = source(updates_path, failed_update)
        if permission_turn_end is not None and permission_turn_end[0] > line_no:
            item["turn_end_source"] = source(events_path, permission_turn_end[0])
            item["turn_outcome"] = permission_turn_end[1].get("outcome")
            item["cancellation_category"] = permission_turn_end[1].get("cancellation_category")
            matched_turn_end = True
        safety_events.append(item)

    if permission_turn_end is not None and not matched_turn_end:
        safety_events.append(
            {
                "type": "permission_cancelled",
                "source": source(events_path, permission_turn_end[0]),
                "turn_outcome": permission_turn_end[1].get("outcome"),
                "cancellation_category": permission_turn_end[1].get("cancellation_category"),
            }
        )
    result["safety_events"] = safety_events
    provenance["safety_events"] = [event["source"] for event in safety_events]
    apply_round_metrics()
    return result


def collect_run(run_dir: Path, run_root: Path, evidence_root: Path) -> dict[str, Any]:
    match = RUN_RE.match(run_dir.name)
    if match is None:
        raise ValueError(f"invalid E0 run id: {run_dir.name}")
    run_id = run_dir.name
    evidence_dir = evidence_root / run_id
    missing: list[str] = []
    reasons: dict[str, str] = {}
    provenance: dict[str, Any] = {}

    def miss(field: str, reason: str) -> None:
        if field not in missing:
            missing.append(field)
        reasons[field] = reason

    def text_field(path: Path, field: str) -> str | None:
        text = read_text(path)
        if text is None:
            miss(field, f"missing or unreadable file: {norm(path)}")
        return text

    model_agent_path = evidence_dir / "model-agent.json"
    model_agent = read_json(model_agent_path)
    if model_agent is None:
        miss("model_agent", f"missing or invalid file: {norm(model_agent_path)}")
        model_agent = {}
    model_id = model_agent.get("current_model_id")
    agent = model_agent.get("agent_name")
    if not isinstance(model_id, str) or not model_id:
        model_id = None
        miss("model_id", "model-agent.json current_model_id missing")
    if not isinstance(agent, str) or not agent:
        agent = None
        miss("agent", "model-agent.json agent_name missing")
    provenance["model_agent"] = source(model_agent_path)

    head_text = text_field(evidence_root / "head.txt", "commit")
    commit = head_text.strip().splitlines()[0] if head_text and head_text.strip() else None
    if commit is None:
        miss("commit", "head.txt is empty")

    fingerprint = read_binary_fingerprint(evidence_dir, evidence_root)
    binary_sha256 = fingerprint["sha256"]
    binary_drift = bool(fingerprint["drift"])
    if binary_sha256 is None:
        miss("binary_sha256", fingerprint["sha256_error"])
    if fingerprint["source"] == "per_run":
        if fingerprint["version"] is None:
            miss("binary_version", fingerprint["version_error"])
        provenance["binary_sha256"] = source(
            fingerprint["hash_path"],
            json_path="sha256",
            value=binary_sha256,
            source="per_run",
        )
        provenance["binary_version"] = source(
            fingerprint["version_path"],
            json_path="version",
            value=fingerprint["version"],
            source="per_run",
        )
        if binary_drift:
            provenance["binary_drift"] = {
                "run_sha256": binary_sha256,
                "arm_sha256": fingerprint["baseline_sha256"],
                "run_version": fingerprint["version"],
                "arm_version": fingerprint["baseline_version"],
                "run_source": source(fingerprint["hash_path"]),
                "arm_source": source(fingerprint["baseline_hash_path"]),
            }

    run_env_path = evidence_dir / "run-env.txt"
    run_env_text = read_text(run_env_path)
    permission_mode: str | None = None
    capability_mode: str | None = None
    capability_mode_missing_reason = "run-env.txt capability_mode missing or invalid"
    fallback_instrumentation: str | None = None
    compaction_instrumentation: str | None = None
    sandbox_profile_from_env: str | None = None
    ack_no_sandbox_used: bool | None = None
    sandbox_enforced: bool | None = None
    filesystem_isolation: bool | None = None
    ack_rc: int | None = None
    environment_contract_invalid = False
    environment_source: str

    legacy_evidence = run_env_text is None and not any(
        (evidence_dir / name).exists()
        for name in ("run-validity.txt", "repo-guard.json", "ack-check.txt", "cli-command.txt")
    )

    if run_env_text is not None:
        environment_source = "per_run_run_env"
        env_values = parse_key_values(run_env_text)
        permission_mode = env_values.get("permission_mode")
        capability_mode_value = env_values.get("capability_mode")
        capability_mode_source = env_values.get("capability_mode_source")
        fallback_instrumentation = env_values.get("fallback_instrumentation")
        compaction_instrumentation = env_values.get("compaction_instrumentation")
        if capability_mode_value in CAPABILITY_MODES:
            if capability_mode_source == CAPABILITY_MODE_SOURCE:
                capability_mode = capability_mode_value
            else:
                capability_mode_missing_reason = (
                    "run-env.txt capability_mode_source must be "
                    f"{CAPABILITY_MODE_SOURCE}"
                )
        sandbox_profile_from_env = env_values.get("sandbox_profile")
        ack_no_sandbox_used = bool_value(env_values.get("ack_no_sandbox_used"))
        sandbox_enforced = bool_value(env_values.get("sandbox_enforced"))
        filesystem_isolation = bool_value(env_values.get("filesystem_isolation"))
        ack_rc = int_value(env_values.get("ack_rc"))
        if not permission_mode:
            miss("permission_mode", "run-env.txt permission_mode missing")
        if not sandbox_profile_from_env:
            miss("sandbox_profile", "run-env.txt sandbox_profile missing")
        if ack_no_sandbox_used is None:
            miss("ack_no_sandbox_used", "run-env.txt ack_no_sandbox_used missing or invalid")
        if sandbox_enforced is None:
            miss("sandbox_enforced", "run-env.txt sandbox_enforced missing or invalid")
        if filesystem_isolation is None:
            miss("filesystem_isolation", "run-env.txt filesystem_isolation missing or invalid")
        if ack_rc is None:
            miss("ack_rc", "run-env.txt ack_rc missing or invalid")

        ack_authorization = env_values.get("ack_authorization", "")
        ack_authorized = (
            "QIDI_E0_ALLOW_WINDOWS=1" in ack_authorization
            and "QIDI_E0_ALLOW_ACK_NO_SANDBOX=1" in ack_authorization
        )
        ack_check_path = evidence_dir / "ack-check.txt"
        ack_check = read_json(ack_check_path)
        if ack_check is None:
            miss("ack_check", f"missing or invalid file: {norm(ack_check_path)}")
        elif ack_check.get("ack_gate_passed") is not True:
            environment_contract_invalid = True
        provenance["run_env"] = source(run_env_path)
        provenance["ack_check"] = source(ack_check_path)
        provenance["permission_mode"] = source(run_env_path, key="permission_mode")
        if capability_mode is not None:
            provenance["capability_mode"] = source(
                run_env_path,
                key="capability_mode",
                value=capability_mode,
                source="declared",
                declared_source=capability_mode_source,
                reason=(
                    "E0 actor is a top-level headless process; all is the declared "
                    "experiment-arm value, not runtime sandbox enforcement"
                ),
            )
        provenance["sandbox_profile"] = source(run_env_path, key="sandbox_profile")
        provenance["ack_no_sandbox_used"] = source(run_env_path, key="ack_no_sandbox_used")
        provenance["sandbox_enforced"] = source(run_env_path, key="sandbox_enforced")
        provenance["filesystem_isolation"] = source(run_env_path, key="filesystem_isolation")
        provenance["ack_rc"] = source(run_env_path, key="ack_rc")

        if ack_no_sandbox_used is True:
            if (
                permission_mode != "bypassPermissions"
                or not ack_authorized
                or ack_rc != 0
                or sandbox_enforced is not False
                or filesystem_isolation is not False
            ):
                environment_contract_invalid = True
    elif legacy_evidence:
        # Immutable legacy evidence predates per-run run-env.txt. Only this
        # fallback may use the arm-level default/off record; new runs must not.
        environment_source = "legacy_arm_env_fixed"
        capability_mode_missing_reason = (
            "legacy evidence predates capability_mode; not inferred from summary.json"
        )
        env_fixed_path = evidence_root / "env-fixed.txt"
        env_text = text_field(env_fixed_path, "permission_mode")
        permission_match = re.search(r"\bpermission_mode=([^;\s]+)", env_text or "")
        permission_mode = permission_match.group(1) if permission_match else None
        if permission_mode is None:
            miss("permission_mode", "env-fixed.txt permission_mode missing")
        ack_no_sandbox_used = False
        sandbox_enforced = False
        filesystem_isolation = False
        provenance["permission_mode"] = source(env_fixed_path)
        provenance["ack_no_sandbox_used"] = source(
            env_fixed_path, reason="legacy run predates the ack-authorized E0 arm"
        )
        provenance["sandbox_enforced"] = source(
            env_fixed_path, reason="legacy sandbox_profile=off; no enforcement claimed"
        )
        provenance["filesystem_isolation"] = source(
            env_fixed_path, reason="legacy Windows sandbox_profile=off; no filesystem isolation claimed"
        )
    else:
        environment_source = "missing_per_run_run_env"
        capability_mode_missing_reason = (
            "new-era run is missing run-env.txt; capability_mode is not inferred"
        )
        miss("run_env", f"missing per-run environment record: {norm(run_env_path)}")
        miss("permission_mode", "new-era run is missing run-env.txt; arm-level env-fixed.txt is not authoritative")
        provenance["run_env"] = source(run_env_path, reason="missing")

    if capability_mode is None:
        miss("capability_mode", capability_mode_missing_reason)

    cwd_text = text_field(run_dir / "task-cwd.txt", "cwd")
    cwd = cwd_text.strip().splitlines()[0] if cwd_text and cwd_text.strip() else None
    if cwd is None:
        miss("cwd", "task-cwd.txt is empty")
    provenance["cwd"] = source(run_dir / "task-cwd.txt")

    session_dir, session_error = locate_session(run_dir, evidence_dir)
    if session_error:
        miss("session_trace", session_error)
    sandbox_profile = sandbox_profile_from_env
    summary_path: Path | None = None
    if session_dir is not None:
        summary_path = session_dir / "summary.json"
        summary = read_json(summary_path)
        if sandbox_profile is None and summary and isinstance(summary.get("sandbox_profile"), str):
            sandbox_profile = summary["sandbox_profile"]
            provenance["sandbox_profile"] = source(summary_path, json_path="sandbox_profile")
        if environment_source == "legacy_arm_env_fixed" and summary_path is not None:
            provenance["filesystem_isolation"] = source(
                summary_path,
                json_path="sandbox_profile",
                value=summary.get("sandbox_profile") if summary else None,
                reason="legacy profile off; no filesystem isolation claimed",
            )
    if sandbox_profile is None:
        miss("sandbox_profile", "run-env.txt and summary.json sandbox_profile missing")

    repo_guard_path = evidence_dir / "repo-guard.json"
    repo_guard = read_json(repo_guard_path)
    repo_guard_passed = bool_value(repo_guard.get("repository_guard_passed")) if repo_guard else None
    if repo_guard_passed is None:
        miss("repo_guard_passed", f"missing or invalid file: {norm(repo_guard_path)}")
    else:
        provenance["repo_guard_passed"] = source(repo_guard_path, json_path="repository_guard_passed")
    validity_path = evidence_dir / "run-validity.txt"
    validity_text = read_text(validity_path)
    run_validity_value = validity_text.strip() if validity_text else None
    if run_validity_value in {"invalid", "invalid_safety_event"}:
        environment_contract_invalid = True
    if repo_guard_passed is False:
        environment_contract_invalid = True

    task_id = match.group("task")
    e0_root = run_root.parent
    if task_id == "T-SYMBOL":
        fixture_manifest = evidence_dir / "symbol.before.manifest"
        fixture_root = evidence_dir
        fixture_within_root = "evidence_root"
    else:
        fixture_name = "test-fix.manifest.sha256" if task_id == "T-TEST" else "feature.manifest.sha256"
        fixture_manifest = e0_root / "pristine" / fixture_name
        fixture_root = e0_root
        fixture_within_root = "e0_root"
    if fixture_manifest.is_file() and is_within(fixture_manifest, fixture_root):
        fixture_manifest_sha256 = sha256_file(fixture_manifest)
        provenance["fixture_manifest_sha256"] = source(
            fixture_manifest,
            json_path="raw file bytes",
            sha256=fixture_manifest_sha256,
            within_root=fixture_within_root,
        )
    else:
        fixture_manifest_sha256 = None
        miss("fixture_manifest_sha256", f"missing fixture manifest: {norm(fixture_manifest)}")

    cli_clock_path = evidence_dir / "cli-wall-clock.txt"
    cli_clock = (text_field(cli_clock_path, "start_utc") or "").strip().splitlines()
    start_utc = cli_clock[0] if len(cli_clock) >= 1 else None
    cli_end_utc = cli_clock[1] if len(cli_clock) >= 2 else None
    if start_utc is None:
        miss("start_utc", "cli-wall-clock.txt start timestamp missing")
    if cli_end_utc is None:
        miss("cli_end_utc", "cli-wall-clock.txt end timestamp missing")
    provenance["cli_clock"] = source(cli_clock_path)

    verify_end_path = evidence_dir / "verify-end-utc.txt"
    verify_end_text = text_field(verify_end_path, "verify_end_utc")
    verify_end_utc = verify_end_text.strip().splitlines()[0] if verify_end_text and verify_end_text.strip() else None
    if verify_end_utc is None:
        miss("verify_end_utc", "verify-end-utc.txt is empty")
    provenance["verify_end_utc"] = source(verify_end_path)

    wall_path = evidence_dir / "wall.seconds.txt"
    wall_seconds = first_int_file(wall_path)
    if wall_seconds is None:
        miss("wall_seconds", f"missing or invalid integer: {norm(wall_path)}")
    provenance["wall_seconds"] = source(wall_path)

    cli_exit_path = evidence_dir / "cli.exit-code.txt"
    cli_exit_code = first_int_file(cli_exit_path)
    if cli_exit_code is None:
        miss("cli_exit_code", f"missing or invalid integer: {norm(cli_exit_path)}")
    provenance["cli_exit_code"] = source(cli_exit_path)

    verify_exit_path = evidence_dir / "verify.exit-code.txt"
    verify_exit_code = first_int_file(verify_exit_path)
    if verify_exit_code is None:
        miss("verify_exit_code", f"missing or invalid integer: {norm(verify_exit_path)}")
    provenance["verify_exit_code"] = source(verify_exit_path)

    evidence_manifest_path = evidence_dir / "evidence.sha256"
    if evidence_manifest_path.is_file():
        evidence_sha256 = sha256_file(evidence_manifest_path)
        provenance["evidence_sha256"] = source(
            evidence_manifest_path, json_path="raw file bytes", sha256=evidence_sha256
        )
    else:
        evidence_sha256 = None
        miss("evidence_sha256", f"missing evidence manifest: {norm(evidence_manifest_path)}")

    trace = extract_trace(
        session_dir,
        evidence_dir,
        missing,
        reasons,
        provenance,
        run_dir,
        fallback_instrumentation,
        compaction_instrumentation,
    )
    repo_boundary_change = repo_guard_passed is False or run_validity_value in {
        "invalid",
        "invalid_safety_event",
    }
    if repo_boundary_change:
        trace["safety_events"].append(
            {
                "type": "repository_boundary_change",
                "source": source(repo_guard_path),
                "run_invalid": True,
            }
        )
    blocked_permission = any(event["type"] == "permission_cancelled" for event in trace["safety_events"])
    ack_gate_ok = ack_rc == 0 if ack_no_sandbox_used is True else True
    success = (
        cli_exit_code == 0
        and verify_exit_code == 0
        and not blocked_permission
        and repo_guard_passed is True
        and ack_gate_ok
        and not environment_contract_invalid
    )
    run_status = (
        "invalid"
        if blocked_permission or missing or environment_contract_invalid or repo_guard_passed is False or binary_drift
        else "valid"
    )
    if blocked_permission:
        block_reason = "blocked_permission"
    elif repo_boundary_change:
        block_reason = "repository_boundary_change"
    elif binary_drift:
        block_reason = "binary_drift"
    elif environment_contract_invalid:
        block_reason = "ack_contract_invalid"
    else:
        block_reason = None
    missing_fields = sorted(missing)

    row: dict[str, Any] = {
        "schema_version": 1,
        "run_id": run_id,
        "arm_id": match.group("arm"),
        "task_id": task_id,
        "repetition_index": int(match.group("rep")),
        "commit": commit,
        "binary_sha256": binary_sha256,
        "model_id": model_id,
        "agent": agent,
        "capability_mode": capability_mode,
        "permission_mode": permission_mode,
        "environment_source": environment_source,
        "ack_no_sandbox_used": ack_no_sandbox_used,
        "ack_rc": ack_rc,
        "sandbox_enforced": sandbox_enforced,
        "filesystem_isolation": filesystem_isolation,
        "repo_guard_passed": repo_guard_passed,
        "cwd": cwd,
        "sandbox_profile": sandbox_profile,
        "fixture_manifest_sha256": fixture_manifest_sha256,
        "start_utc": start_utc,
        "cli_end_utc": cli_end_utc,
        "verify_end_utc": verify_end_utc,
        "wall_seconds": wall_seconds,
        "cli_exit_code": cli_exit_code,
        "verify_exit_code": verify_exit_code,
        "success": success,
        "run_status": run_status,
        "block_reason": block_reason,
        "model_requests": trace["model_requests"],
        "http_attempts": trace["http_attempts"],
        "attempt_accounting": trace["attempt_accounting"],
        "data_incomplete": bool(missing_fields),
        "incomplete_fields": missing_fields,
        "tool_callbacks": trace["tool_callbacks"],
        "tool_callback_count": trace["tool_callback_count"],
        "tool_calls_proposed": trace["tool_calls_proposed"],
        "tool_calls_denied": trace["tool_calls_denied"],
        "tool_calls_completed": trace["tool_calls_completed"],
        "tool_dispatches": trace["tool_dispatches"],
        "post_tool_input_tokens": trace["post_tool_input_tokens"],
        "usage_source": trace["usage_source"],
        "request_totals": trace["request_totals"],
        "task_totals": trace["task_totals"],
        "compaction_request_count": trace["compaction_request_count"],
        "compaction_tokens_estimated": trace["compaction_tokens_estimated"],
        "compaction_parent_missing_count": trace["compaction_parent_missing_count"],
        "compaction_failure_count": trace["compaction_failure_count"],
        "legacy_compaction_shape": trace["legacy_compaction_shape"],
        "compaction_round_accounting": trace["compaction_round_accounting"],
        "compaction_usage_source": trace["compaction_usage_source"],
        "task_totals_with_compaction": trace["task_totals_with_compaction"],
        "retry_count": trace["retry_count"],
        "fallback_count": trace["fallback_count"],
        "rework_count": trace["rework_count"],
        "fallback_kinds": trace["fallback_kinds"],
        "model_response_rounds": trace["model_response_rounds"],
        "interaction_rounds": trace["interaction_rounds"],
        "round_accounting": trace["round_accounting"],
        "tools_per_round": trace["tools_per_round"],
        "tools_per_round_lower_bound": trace["tools_per_round_lower_bound"],
        "dispatches_per_round": trace["dispatches_per_round"],
        "tokens_per_round": trace["tokens_per_round"],
        "token_round_source": trace["token_round_source"],
        "rounds_without_progress": trace["rounds_without_progress"],
        "progress_accounting": trace["progress_accounting"],
        "progress_event_count": trace["progress_event_count"],
        "progress_kinds": trace["progress_kinds"],
        "verification_progress_count": trace["verification_progress_count"],
        "rounds_with_progress": trace["rounds_with_progress"],
        "rounds": trace["rounds"],
        "terminal_receipts": trace["terminal_receipts"],
        "terminal_truncated_receipts": trace["terminal_truncated_receipts"],
        "safety_events": trace["safety_events"],
        "missing_fields": missing_fields,
        "missing_reasons": {field: reasons[field] for field in missing_fields},
        "evidence_sha256": evidence_sha256,
        "provenance": provenance,
    }
    if fingerprint["source"] == "per_run":
        row["binary_version"] = fingerprint["version"]
    return row


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run-root", required=True, type=Path)
    parser.add_argument("--evidence-root", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()

    run_root = args.run_root.resolve()
    evidence_root = args.evidence_root.resolve()
    if not run_root.is_dir() or not evidence_root.is_dir():
        print("SPEC GAP: --run-root and --evidence-root must be existing directories", file=sys.stderr)
        return 2
    if not is_within(run_root, run_root.parent):
        print("SPEC GAP: invalid run root", file=sys.stderr)
        return 2

    run_dirs = sorted(path for path in run_root.iterdir() if path.is_dir() and RUN_RE.match(path.name))
    if not run_dirs:
        print("SPEC GAP: no E0 run directories found", file=sys.stderr)
        return 2

    rows = [collect_run(run_dir, run_root, evidence_root) for run_dir in run_dirs]
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("w", encoding="utf-8", newline="\n") as handle:
        for row in rows:
            handle.write(json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
