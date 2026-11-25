#!/usr/bin/env python3
import json
import tempfile
import unittest
from pathlib import Path

import collect_e0


DEFAULT_USAGE = {
    "input_tokens": 10,
    "cached_input_tokens": 2,
    "output_tokens": 3,
    "total_tokens": 13,
}


def detail_event(request_id, sequence=1, usage=DEFAULT_USAGE, outcome="ok", round_id=None):
    return {
        "msg": collect_e0.COST_DETAIL_EVENT,
        "ctx": {
            "event": collect_e0.COST_DETAIL_EVENT,
            "schema_version": 1,
            "event_id": f"req:{request_id}:sampler:{sequence}",
            "session_id": "session-1",
            "task_id": "task-1",
            "request_id": request_id,
            "interaction_round_id": round_id,
            "sequence": sequence,
            "phase": "sampler",
            "outcome": outcome,
            "usage_source": "provider" if usage is not None else None,
            "request_usage": usage if usage is not None else dict.fromkeys(DEFAULT_USAGE),
        },
    }


def metrics_event(request_id, attempts, sequence=101, ttft=5):
    return {
        "msg": collect_e0.COST_METRICS_EVENT,
        "ctx": {
            "event": collect_e0.COST_METRICS_EVENT,
            "schema_version": 1,
            "event_id": f"metrics:{request_id}:{sequence}",
            "session_id": "session-1",
            "task_id": "task-1",
            "request_id": request_id,
            "sequence": sequence,
            "attempts_total": attempts,
            "time_to_first_token_ms": ttft,
            "metrics_source": collect_e0.COST_METRICS_SOURCE,
            "provenance": collect_e0.COST_METRICS_PROVENANCE,
        },
    }


def tool_event(
    tool_call_id,
    sequence=2,
    duration_ms=5,
    outcome="ok",
    tool_name="read_file",
    round_id=None,
    stage=None,
    receipt_hash="a" * 64,
    denial_code=None,
):
    """Build one tool-phase cost detail event.

    `stage=None` reproduces pre-`tool_stage` evidence: no `tool_stage` key, the
    legacy `tool:<id>:tool:<seq>` event id and the completed field contract.
    Otherwise the event carries the stage plus that stage's own contract; tests
    mutate the returned ctx to exercise the fail-closed rejections.
    """
    if stage is None:
        stage_label = "tool"
        stage_key = None
    else:
        stage_label = stage
        stage_key = stage
        if stage == "proposed":
            duration_ms = None
            receipt_hash = None
            denial_code = None
            outcome = "ok"
        elif stage == "denied":
            duration_ms = None
            receipt_hash = "b" * 64
            denial_code = "permission_denied"
            outcome = "error"
    ctx = {
        "event": collect_e0.COST_DETAIL_EVENT,
        "schema_version": 1,
        "event_id": f"tool:{tool_call_id}:{stage_label}:{sequence}",
        "session_id": "session-1",
        "task_id": "task-1",
        "request_id": None,
        "tool_call_id": tool_call_id,
        "interaction_round_id": round_id,
        "sequence": sequence,
        "phase": "tool",
        "outcome": outcome,
        "duration_ms": duration_ms,
        "usage_source": None,
        "request_usage": dict.fromkeys(DEFAULT_USAGE),
        "tool_name": tool_name,
        "receipt_hash": receipt_hash,
    }
    if stage_key is not None:
        # New-era events carry the full key set, denial_code included.
        ctx["tool_stage"] = stage_key
        ctx["denial_code"] = denial_code
    return {
        "msg": collect_e0.COST_DETAIL_EVENT,
        "ctx": ctx,
    }


def fallback_event(
    request_id,
    kind="compaction_resubmit",
    reason="context_length",
    sequence=2,
    **overrides,
):
    """Build one phase="fallback" rework detail event (production shape).

    Defaults mirror cost_events_recovery.rs: retry_of == request_id, the round
    is round:<request_id>, outcome is ok, and every cost/tool field is null.
    Tests mutate the returned ctx to exercise the fail-closed rejections.
    """
    ctx = {
        "event": collect_e0.COST_DETAIL_EVENT,
        "schema_version": 1,
        "event_id": f"rework:{request_id}:{kind}:{sequence}",
        "session_id": "session-1",
        "task_id": "task-1",
        "request_id": request_id,
        "tool_call_id": None,
        "observation_id": None,
        "parent_request_id": None,
        "interaction_round_id": f"round:{request_id}",
        "sequence": sequence,
        "retry_index": None,
        "attempt_index": None,
        "phase": "fallback",
        "outcome": "ok",
        "retry_of": request_id,
        "duration_ms": None,
        "usage_source": None,
        "request_usage": {
            "input_tokens": None,
            "cached_input_tokens": None,
            "output_tokens": None,
            "total_tokens": None,
        },
        "tool_name": None,
        "receipt_hash": None,
        "rework_kind": kind,
        "reason_code": reason,
    }
    ctx.update(overrides)
    return {
        "msg": collect_e0.COST_DETAIL_EVENT,
        "ctx": ctx,
    }


def compaction_event(
    request_id,
    observation_id="obs-1",
    sequence=6,
    estimated_tokens=4321,
    parent_request_id=None,
    **overrides,
):
    """Build one phase="compaction" summarization detail event (production shape).

    Defaults mirror cost_events_compaction.rs: `usage_source` is the payload-tap
    estimate with equal input/total and null cached/output, the round is
    `round:<parent_request_id>` when a parent request is named and null without
    one, and the event carries the request's real terminal state — `outcome=ok`
    with a measured `duration_ms` and the sha256 `receipt_hash` of the summary
    bytes. Pass `outcome="error"` for a failed request, or
    `duration_ms=None, receipt_hash=None` for the legacy pre-terminal shape
    (outcome ok, both fields null). Tests mutate the returned ctx to exercise
    the fail-closed rejections.
    """
    ctx = {
        "event": collect_e0.COST_DETAIL_EVENT,
        "schema_version": 1,
        "event_id": f"compaction:{observation_id}:{sequence}",
        "session_id": "session-1",
        "task_id": "task-1",
        "request_id": request_id,
        "tool_call_id": None,
        "observation_id": observation_id,
        "parent_request_id": parent_request_id,
        "interaction_round_id": f"round:{parent_request_id}" if parent_request_id else None,
        "sequence": sequence,
        "retry_index": None,
        "attempt_index": None,
        "phase": "compaction",
        "outcome": "ok",
        "retry_of": None,
        "duration_ms": 12,
        "usage_source": "estimate",
        "request_usage": {
            "input_tokens": estimated_tokens,
            "cached_input_tokens": None,
            "output_tokens": None,
            "total_tokens": estimated_tokens,
        },
        "tool_name": None,
        "receipt_hash": "a" * 64,
    }
    ctx.update(overrides)
    return {
        "msg": collect_e0.COST_DETAIL_EVENT,
        "ctx": ctx,
    }


def legacy_compaction_event(request_id, **overrides):
    """Build one legacy pre-terminal compaction event (outcome ok, null timing
    and receipt hash). Still readable; marked legacy by the collector."""
    return compaction_event(request_id, duration_ms=None, receipt_hash=None, **overrides)


def null_usage_compaction_event(
    request_id,
    observation_id="obs-1",
    sequence=6,
    outcome="error",
    parent_request_id=None,
    **overrides,
):
    """Build one phase="compaction" detail whose request never settled on a
    usage stream (U-6): `usage_source` is null and every token field is null.

    Only a failed or cancelled request is a legal carrier of that shape, so the
    default outcome is `error`; pass `outcome="cancelled"` for the cancelled
    variant, or mutate the returned ctx to exercise the fail-closed rejections.
    """
    ctx_overrides = {
        "usage_source": None,
        "request_usage": dict.fromkeys(DEFAULT_USAGE),
        "outcome": outcome,
    }
    ctx_overrides.update(overrides)
    return compaction_event(
        request_id,
        observation_id=observation_id,
        sequence=sequence,
        parent_request_id=parent_request_id,
        **ctx_overrides,
    )


def progress_event_record(
    event_id="progress:call-1:novel_receipt:5",
    sequence=5,
    kind="novel_receipt",
    level=None,
    round_id="round:r1",
    parent_request_id="r1",
    evidence_hash="a" * 64,
    tool_call_id="call-1",
    tool_name="read_file",
    outcome="ok",
    **overrides,
):
    """Build one production `harness.task.progress` unified-log record.

    Defaults mirror cost_events_progress.rs: msg is the progress message key,
    the ctx discriminator is the closed `harness.task.progress` event name on
    schema_version 1, the round is `round:<parent_request_id>`, and
    kind/level follow the closed vocabulary. Tests mutate the returned ctx to
    exercise the fail-closed rejections.
    """
    ctx = {
        "event": collect_e0.PROGRESS_EVENT_KIND,
        "schema_version": collect_e0.PROGRESS_SCHEMA_VERSION,
        "event_id": event_id,
        "session_id": "session-1",
        "task_id": "task-1",
        "tool_call_id": tool_call_id,
        "tool_name": tool_name,
        "interaction_round_id": round_id,
        "parent_request_id": parent_request_id,
        "sequence": sequence,
        "progress_kind": kind,
        "verification_level": (
            level if level is not None else collect_e0.PROGRESS_KIND_LEVELS[kind]
        ),
        "evidence_hash": evidence_hash,
        "outcome": outcome,
    }
    ctx.update(overrides)
    return {"msg": collect_e0.PROGRESS_EVENT_MSG, "ctx": ctx}


def build_trace(
    case,
    events,
    cli=None,
    session_events=None,
    fallback_instrumentation="complete-v1",
    compaction_instrumentation="complete-v1",
    unified_suffix="",
):
    temp = tempfile.TemporaryDirectory()
    case.addCleanup(temp.cleanup)
    root = Path(temp.name)
    evidence_dir = root / "evidence"
    evidence_dir.mkdir()
    (evidence_dir / "cli.stdout.txt").write_text(json.dumps(cli or {}), encoding="utf-8")
    session_dir = root / "qidi-home" / "sessions" / "workspace" / "session"
    session_dir.mkdir(parents=True)
    (session_dir / "updates.jsonl").write_text("", encoding="utf-8")
    (session_dir / "events.jsonl").write_text(
        "".join(json.dumps(event) + "\n" for event in (session_events or [])), encoding="utf-8"
    )
    log_dir = root / "qidi-home" / "logs"
    log_dir.mkdir()
    (log_dir / "unified.jsonl").write_text(
        "".join(json.dumps(event) + "\n" for event in events) + unified_suffix,
        encoding="utf-8",
    )
    missing, reasons, provenance = [], {}, {}
    trace = collect_e0.extract_trace(
        session_dir,
        evidence_dir,
        missing,
        reasons,
        provenance,
        root,
        fallback_instrumentation,
        compaction_instrumentation,
    )
    return trace, missing, reasons, provenance


class CliFallbackTests(unittest.TestCase):
    def extract(self, updates, cli, with_session=True, cost_events=None):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        evidence_dir = root / "evidence"
        evidence_dir.mkdir()
        (evidence_dir / "cli.stdout.txt").write_text(json.dumps(cli), encoding="utf-8")
        session_dir = None
        if with_session:
            session_dir = root / "session"
            session_dir.mkdir()
            lines = [json.dumps({"params": {"update": update}}) for update in updates]
            (session_dir / "updates.jsonl").write_text(
                "".join(line + "\n" for line in lines), encoding="utf-8"
            )
            (session_dir / "events.jsonl").write_text("", encoding="utf-8")
        if cost_events is not None:
            log_dir = root / "qidi-home" / "logs"
            log_dir.mkdir(parents=True)
            (log_dir / "unified.jsonl").write_text(
                "".join(json.dumps(event) + "\n" for event in cost_events),
                encoding="utf-8",
            )
        missing, reasons, provenance = [], {}, {}
        trace = collect_e0.extract_trace(
            session_dir, evidence_dir, missing, reasons, provenance, root
        )
        return trace, missing, reasons, provenance

    def test_updates_take_precedence_over_cli(self):
        trace, missing, _, provenance = self.extract(
            [{
                "sessionUpdate": "turn_completed",
                "usage": {
                    "modelCalls": 2,
                    "inputTokens": 10,
                    "cachedReadTokens": 3,
                    "outputTokens": 4,
                    "totalTokens": 17,
                },
            }],
            {
                "modelUsage": {"model": {"modelCalls": 99}},
                "num_turns": 99,
                "usage": {
                    "input_tokens": 99,
                    "cache_read_input_tokens": 99,
                    "output_tokens": 99,
                    "total_tokens": 99,
                },
            },
        )
        self.assertEqual(trace["model_requests"], 2)
        self.assertEqual(trace["usage_source"], "updates.turn_completed.usage")
        self.assertEqual(trace["task_totals"], {
            "input_tokens": 10,
            "cached_input_tokens": 3,
            "output_tokens": 4,
            "total_tokens": 17,
        })
        self.assertNotIn("model_requests", missing)
        self.assertTrue(provenance["model_requests"][0]["file"].endswith("updates.jsonl"))
        self.assertEqual(provenance["model_requests"][0]["line"], 1)

    def test_cli_model_usage_and_usage_fallback(self):
        trace, missing, _, provenance = self.extract(
            [],
            {
                "modelUsage": {
                    "model-a": {"modelCalls": 2},
                    "model-b": {"modelCalls": 3},
                },
                "num_turns": 99,
                "usage": {
                    "input_tokens": 11,
                    "cache_read_input_tokens": 5,
                    "output_tokens": 6,
                    "total_tokens": 22,
                },
            },
        )
        self.assertEqual(trace["model_requests"], 5)
        self.assertEqual(trace["usage_source"], "cli.stdout.usage")
        self.assertEqual(trace["task_totals"], {
            "input_tokens": 11,
            "cached_input_tokens": 5,
            "output_tokens": 6,
            "total_tokens": 22,
        })
        self.assertNotIn("model_requests", missing)
        self.assertNotIn("usage_source", missing)
        self.assertNotIn("task_totals.total_tokens", missing)
        self.assertEqual(provenance["model_requests"][0]["method"], "modelUsage.modelCalls")
        self.assertEqual(provenance["model_requests"][0]["fallback_from"], "missing_or_incomplete_updates")
        self.assertEqual(provenance["task_totals"][0]["json_path"], "usage")

    def test_num_turns_fallback_and_partial_usage_stays_null(self):
        trace, missing, _, provenance = self.extract(
            [],
            {
                "modelUsage": {"model": {"inputTokens": 1}},
                "num_turns": 4,
                "usage": {"input_tokens": 8, "output_tokens": 2},
            },
        )
        self.assertEqual(trace["model_requests"], 4)
        self.assertEqual(provenance["model_requests"][0]["method"], "num_turns")
        self.assertEqual(trace["task_totals"]["input_tokens"], 8)
        self.assertEqual(trace["task_totals"]["output_tokens"], 2)
        self.assertIsNone(trace["task_totals"]["cached_input_tokens"])
        self.assertIsNone(trace["task_totals"]["total_tokens"])
        self.assertIn("task_totals.cached_input_tokens", missing)
        self.assertIn("task_totals.total_tokens", missing)

    def test_missing_metrics_are_null_not_zero(self):
        trace, missing, _, _ = self.extract([], {})
        self.assertIsNone(trace["model_requests"])
        self.assertTrue(all(value is None for value in trace["task_totals"].values()))
        self.assertIn("model_requests", missing)
        for field in collect_e0.NULL_TOTALS:
            self.assertIn(f"task_totals.{field}", missing)

    def test_observed_zero_is_preserved(self):
        trace, missing, _, _ = self.extract(
            [],
            {
                "modelUsage": {"model": {"modelCalls": 0}},
                "usage": {
                    "input_tokens": 0,
                    "cache_read_input_tokens": 0,
                    "output_tokens": 0,
                    "total_tokens": 0,
                },
            },
        )
        self.assertEqual(trace["model_requests"], 0)
        self.assertEqual(trace["task_totals"], {
            "input_tokens": 0,
            "cached_input_tokens": 0,
            "output_tokens": 0,
            "total_tokens": 0,
        })
        self.assertNotIn("model_requests", missing)
        self.assertNotIn("task_totals.total_tokens", missing)

    def test_cli_fallback_works_without_isolated_session(self):
        trace, missing, _, provenance = self.extract(
            [],
            {
                "modelUsage": {"model": {"modelCalls": 6}},
                "usage": {
                    "input_tokens": 10,
                    "cache_read_input_tokens": 4,
                    "output_tokens": 2,
                    "total_tokens": 16,
                },
            },
            with_session=False,
        )
        self.assertEqual(trace["model_requests"], 6)
        self.assertEqual(trace["usage_source"], "cli.stdout.usage")
        self.assertIsNone(trace["tool_callbacks"])
        self.assertIn("tool_callbacks", missing)
        self.assertEqual(provenance["model_requests"][0]["json_path"], "modelUsage.model.modelCalls")

    def test_partial_updates_usage_uses_cli_for_missing_fields(self):
        trace, missing, _, provenance = self.extract(
            [{
                "sessionUpdate": "turn_completed",
                "usage": {"modelCalls": 1, "inputTokens": 10},
            }],
            {
                "modelUsage": {"model": {"modelCalls": 99}},
                "usage": {
                    "input_tokens": 999,
                    "cache_read_input_tokens": 5,
                    "output_tokens": 2,
                    "total_tokens": 17,
                },
            },
        )
        self.assertEqual(trace["model_requests"], 1)
        self.assertEqual(trace["task_totals"], {
            "input_tokens": 10,
            "cached_input_tokens": 5,
            "output_tokens": 2,
            "total_tokens": 17,
        })
        self.assertEqual(trace["usage_source"], "updates.turn_completed.usage+cli.stdout.usage")
        self.assertNotIn("task_totals.total_tokens", missing)
        self.assertEqual(len(provenance["task_totals"]), 2)


class SamplerCostEventTests(unittest.TestCase):
    def extract(self, events, cli=None):
        return build_trace(self, events, cli)

    def test_two_requests_aggregate_usage_attempts_and_retries(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", usage={
                "input_tokens": 10,
                "cached_input_tokens": 2,
                "output_tokens": 3,
                "total_tokens": 13,
            }),
            metrics_event("r1", 2),
            detail_event("r2", sequence=2, usage={
                "input_tokens": 20,
                "cached_input_tokens": 4,
                "output_tokens": 5,
                "total_tokens": 25,
            }),
            metrics_event("r2", 1, sequence=102),
        ])
        self.assertEqual(trace["request_totals"], {
            "input_tokens": 30,
            "cached_input_tokens": 6,
            "output_tokens": 8,
            "total_tokens": 38,
        })
        self.assertEqual(trace["http_attempts"], 3)
        self.assertEqual(trace["retry_count"], 1)
        self.assertEqual(trace["attempt_accounting"], "aggregate")
        for field in ("http_attempts", "retry_count"):
            self.assertNotIn(field, missing)
        self.assertTrue(provenance["unified_file"]["file"].endswith("qidi-home/logs/unified.jsonl"))
        self.assertTrue(all(
            item["usage_source"] == "provider"
            for item in provenance["request_usage_source"]
        ))
        self.assertEqual(
            [item["event_id"] for item in provenance["http_attempts"]],
            ["metrics:r1:101", "metrics:r2:102"],
        )

    def test_sampler_events_leave_task_aggregate_fallback_intact(self):
        trace, _, _, _ = self.extract([
            detail_event("r1"),
            metrics_event("r1", 1),
        ], {
            "modelUsage": {"model": {"modelCalls": 7}},
            "usage": {
                "input_tokens": 70,
                "cache_read_input_tokens": 14,
                "output_tokens": 21,
                "total_tokens": 91,
            },
        })
        self.assertEqual(trace["model_requests"], 7)
        self.assertEqual(trace["usage_source"], "cli.stdout.usage")
        self.assertEqual(trace["task_totals"]["total_tokens"], 91)
        self.assertEqual(trace["request_totals"]["total_tokens"], 13)
        self.assertEqual(trace["http_attempts"], 1)

    def test_missing_metrics_stays_null_and_incomplete(self):
        trace, missing, reasons, _ = self.extract([detail_event("r1")])
        self.assertIsNone(trace["http_attempts"])
        self.assertIsNone(trace["retry_count"])
        self.assertEqual(trace["attempt_accounting"], "missing")
        self.assertIn("http_attempts", missing)
        self.assertIn("retry_count", missing)
        self.assertIn("r1", reasons["http_attempts"])

    def test_duplicate_metrics_payload_does_not_increase_attempts(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1"),
            metrics_event("r1", 2),
            metrics_event("r1", 2, sequence=102),
        ])
        self.assertEqual(trace["http_attempts"], 2)
        self.assertEqual(trace["retry_count"], 1)
        self.assertNotIn("http_attempts", missing)
        self.assertEqual(len(provenance["http_attempts"]), 1)

    def test_conflicting_metrics_invalidate_attempt_totals(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1"),
            metrics_event("r1", 2),
            metrics_event("r1", 3, sequence=102),
        ])
        self.assertIsNone(trace["http_attempts"])
        self.assertIsNone(trace["retry_count"])
        self.assertEqual(trace["attempt_accounting"], "missing")
        self.assertIn("http_attempts", missing)
        self.assertIn("retry_count", missing)

    def test_missing_request_usage_stays_null_not_zero(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1"),
            metrics_event("r1", 1),
            detail_event("r2", sequence=2, usage=None),
            metrics_event("r2", 1, sequence=102),
        ])
        self.assertTrue(all(value is None for value in trace["request_totals"].values()))
        self.assertEqual(trace["http_attempts"], 2)
        for field in collect_e0.NULL_TOTALS:
            self.assertIn(f"request_totals.{field}", missing)

    def test_duplicate_detail_is_counted_once_and_conflict_is_incomplete(self):
        duplicated, missing, _, _ = self.extract([
            detail_event("r1"),
            detail_event("r1"),
            metrics_event("r1", 1),
        ])
        self.assertEqual(duplicated["request_totals"]["total_tokens"], 13)
        self.assertNotIn("request_totals.total_tokens", missing)

        conflicted, missing, _, _ = self.extract([
            detail_event("r1"),
            detail_event("r1", usage={
                "input_tokens": 99,
                "cached_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 99,
            }),
            metrics_event("r1", 1),
        ])
        self.assertTrue(all(value is None for value in conflicted["request_totals"].values()))
        self.assertIn("cost_events", missing)

    def test_old_evidence_without_unified_events_keeps_cli_fallback(self):
        trace, missing, _, provenance = self.extract([], {
            "modelUsage": {"model": {"modelCalls": 4}},
            "usage": {
                "input_tokens": 40,
                "cache_read_input_tokens": 8,
                "output_tokens": 10,
                "total_tokens": 50,
            },
        })
        self.assertEqual(trace["model_requests"], 4)
        self.assertEqual(trace["usage_source"], "cli.stdout.usage")
        self.assertEqual(trace["task_totals"]["total_tokens"], 50)
        self.assertIsNone(trace["http_attempts"])
        self.assertIn("http_attempts", missing)
        self.assertEqual(provenance["model_requests"][0]["method"], "modelUsage.modelCalls")


def usage_for(input_tokens):
    return {
        "input_tokens": input_tokens,
        "cached_input_tokens": 0,
        "output_tokens": 0,
        "total_tokens": input_tokens,
    }


# Two sampler rounds, each with one completed tool dispatch, and provider usage
# on both the request and task side: the baseline every progress test mutates.
PROGRESS_BASE_EVENTS = [
    detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
    tool_event("call-1", sequence=2, round_id="round:r1"),
    detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
    tool_event("call-2", sequence=4, round_id="round:r2"),
]
PROGRESS_CLI_USAGE = {
    "usage": {
        "input_tokens": 60,
        "cache_read_input_tokens": 0,
        "output_tokens": 0,
        "total_tokens": 60,
    }
}


class ToolCostEventTests(unittest.TestCase):
    def extract(self, events, cli=None):
        return build_trace(self, events, cli)

    def test_tool_details_count_and_post_tool_tokens_pair_with_next_sampler(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10)),
            tool_event("call-1", sequence=2),
            detail_event("r2", sequence=3, usage=usage_for(20)),
            tool_event("call-2", sequence=4),
            detail_event("r3", sequence=5, usage=usage_for(30)),
        ])
        self.assertEqual(trace["tool_callback_count"], 2)
        self.assertEqual(trace["post_tool_input_tokens"], 50)
        self.assertNotIn("tool_callback_count", missing)
        self.assertNotIn("post_tool_input_tokens", missing)
        self.assertEqual(trace["request_totals"]["input_tokens"], 60)
        self.assertEqual(
            [item["tool_call_id"] for item in provenance["tool_cost_details"]],
            ["call-1", "call-2"],
        )
        self.assertTrue(all(
            item["json_path"] == "ctx" and item["event_id"].startswith("tool:")
            for item in provenance["tool_cost_details"]
        ))
        self.assertEqual(
            [item["paired_sampler_event_id"] for item in provenance["post_tool_input_tokens"]],
            ["req:r2:sampler:3", "req:r3:sampler:5"],
        )

    def test_duplicate_tool_detail_is_counted_once(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1),
            tool_event("call-1", sequence=2),
            tool_event("call-1", sequence=2),
            detail_event("r2", sequence=3, usage=usage_for(20)),
        ])
        self.assertEqual(trace["tool_callback_count"], 1)
        self.assertEqual(trace["post_tool_input_tokens"], 20)
        self.assertNotIn("tool_callback_count", missing)
        self.assertNotIn("cost_events", missing)

    def test_conflicting_tool_detail_marks_data_incomplete(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1),
            tool_event("call-1", sequence=2, duration_ms=5),
            tool_event("call-1", sequence=2, duration_ms=7),
            detail_event("r2", sequence=3, usage=usage_for(20)),
        ])
        self.assertIn("cost_events", missing)
        self.assertTrue(missing)

    def test_tool_detail_without_following_sampler_stays_null(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1),
            tool_event("call-1", sequence=2),
        ])
        self.assertEqual(trace["tool_callback_count"], 1)
        self.assertIsNone(trace["post_tool_input_tokens"])
        self.assertIn("post_tool_input_tokens", missing)
        self.assertIn("call-1", reasons["post_tool_input_tokens"])

    def test_no_tool_events_keep_null_and_missing(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1),
            metrics_event("r1", 1),
        ])
        self.assertIsNone(trace["tool_callback_count"])
        self.assertIsNone(trace["post_tool_input_tokens"])
        self.assertIn("tool_callback_count", missing)
        self.assertIn("post_tool_input_tokens", missing)

    def test_unsupported_detail_phase_is_not_silently_accepted(self):
        # `compaction` is a supported phase now (see CompactionCostEventTests);
        # `retry` is reserved by the plan but has no emitter, so it must still
        # be rejected instead of being silently coerced into another phase.
        unsupported = detail_event("r1", sequence=1)
        unsupported["ctx"]["phase"] = "retry"
        trace, missing, reasons, _ = self.extract([
            unsupported,
            metrics_event("r1", 1),
        ])
        self.assertIn("cost_events", missing)
        self.assertIn("unsupported detail phase 'retry'", reasons["cost_events"])
        self.assertIsNone(trace["tool_callback_count"])
        self.assertTrue(all(value is None for value in trace["request_totals"].values()))


class InteractionRoundTests(unittest.TestCase):
    def extract(self, events, cli=None, session_events=None):
        return build_trace(self, events, cli, session_events=session_events)

    def test_three_rounds_two_with_tools_one_final_text(self):
        trace, missing, reasons, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            tool_event("call-2", sequence=4, round_id="round:r2"),
            detail_event("r3", sequence=5, usage=usage_for(30), round_id="round:r3"),
        ], {
            "modelUsage": {"model": {"modelCalls": 3}},
            "usage": {
                "input_tokens": 60,
                "cache_read_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 60,
            },
        })
        self.assertEqual(trace["model_response_rounds"], 3)
        self.assertEqual(trace["interaction_rounds"], 2)
        self.assertEqual(trace["round_accounting"], "dispatch_observed")
        self.assertEqual(trace["tools_per_round"], 1.0)
        self.assertEqual(trace["dispatches_per_round"], 1.0)
        self.assertEqual(trace["tokens_per_round"], 30.0)
        self.assertEqual(trace["token_round_source"], "task_total")
        self.assertEqual(
            [
                (
                    row["interaction_round_id"],
                    row["request_id"],
                    row["tool_calls_logical"],
                    row["tool_dispatches"],
                    row["input_tokens"],
                    row["output_tokens"],
                    row["total_tokens"],
                    row["has_tools"],
                    row["final_text_only"],
                )
                for row in trace["rounds"]
            ],
            [
                ("round:r1", "r1", 1, 1, 10, 0, 10, True, False),
                ("round:r2", "r2", 1, 1, 20, 0, 20, True, False),
                ("round:r3", "r3", 0, 0, 30, 0, 30, False, True),
            ],
        )
        self.assertEqual(provenance["round_metrics"]["interaction_rounds"], 2)
        self.assertEqual(
            provenance["round_metrics"]["method"],
            "group_by_(session_id,task_id,interaction_round_id)",
        )
        self.assertEqual(
            [row["tool_event_ids"] for row in provenance["round_metrics"]["per_round"]],
            [["tool:call-1:tool:2"], ["tool:call-2:tool:4"], []],
        )
        for field in (
            "model_response_rounds",
            "interaction_rounds",
            "tools_per_round",
            "dispatches_per_round",
            "tokens_per_round",
            "rounds",
        ):
            self.assertNotIn(field, missing)

    def test_same_round_two_tool_call_ids_with_auth_retry_dispatch(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(40), round_id="round:r1"),
            tool_event("call-a", sequence=2, round_id="round:r1"),
            tool_event("call-b", sequence=3, round_id="round:r1"),
            tool_event("call-a", sequence=4, round_id="round:r1"),
        ])
        self.assertEqual(trace["tool_callback_count"], 3)
        self.assertEqual(trace["interaction_rounds"], 1)
        self.assertEqual(trace["tools_per_round"], 2.0)
        self.assertEqual(trace["dispatches_per_round"], 3.0)
        self.assertEqual(trace["model_response_rounds"], 1)
        self.assertEqual(trace["rounds"][0]["tool_calls_logical"], 2)
        self.assertEqual(trace["rounds"][0]["tool_dispatches"], 3)
        self.assertFalse(trace["rounds"][0]["final_text_only"])
        self.assertNotIn("tools_per_round", missing)
        self.assertNotIn("dispatches_per_round", missing)

    def test_missing_round_id_keeps_round_fields_null(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1),
            tool_event("call-1", sequence=2),
        ])
        self.assertIsNone(trace["model_response_rounds"])
        self.assertIsNone(trace["interaction_rounds"])
        self.assertIsNone(trace["tools_per_round"])
        self.assertIsNone(trace["dispatches_per_round"])
        self.assertIsNone(trace["tokens_per_round"])
        self.assertIsNone(trace["rounds"])
        self.assertEqual(trace["round_accounting"], "missing")
        for field in (
            "model_response_rounds",
            "interaction_rounds",
            "tools_per_round",
            "dispatches_per_round",
            "tokens_per_round",
            "rounds",
        ):
            self.assertIn(field, missing)
        self.assertIn("interaction_round_id", reasons["interaction_rounds"])

    def test_orphan_tool_round_is_not_silently_dropped(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:orphan"),
        ])
        self.assertIsNone(trace["model_response_rounds"])
        self.assertIsNone(trace["interaction_rounds"])
        self.assertIsNone(trace["rounds"])
        self.assertEqual(trace["round_accounting"], "missing")
        self.assertIn("round:orphan", reasons["interaction_rounds"])
        self.assertIn("no sampler detail to join", reasons["interaction_rounds"])
        self.assertTrue(missing)

    def test_two_sampler_details_in_one_round_invalidate_aggregation(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            detail_event("r2", sequence=2, usage=usage_for(20), round_id="round:r1"),
            tool_event("call-1", sequence=3, round_id="round:r1"),
        ])
        self.assertIsNone(trace["model_response_rounds"])
        self.assertIsNone(trace["interaction_rounds"])
        self.assertIsNone(trace["rounds"])
        self.assertEqual(trace["round_accounting"], "missing")
        self.assertIn("already claimed", reasons["model_response_rounds"])
        self.assertIn("model_response_rounds", missing)

    def test_one_tool_call_id_in_two_rounds_invalidates_aggregation(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            tool_event("call-1", sequence=4, round_id="round:r2"),
        ])
        self.assertIsNone(trace["interaction_rounds"])
        self.assertIsNone(trace["tools_per_round"])
        self.assertIsNone(trace["rounds"])
        self.assertEqual(trace["round_accounting"], "missing")
        self.assertIn("dispatched in both round", reasons["interaction_rounds"])

    def test_run_without_cost_events_keeps_round_fields_null(self):
        trace, missing, reasons, _ = self.extract([])
        self.assertIsNone(trace["model_response_rounds"])
        self.assertIsNone(trace["interaction_rounds"])
        self.assertIsNone(trace["tools_per_round"])
        self.assertIsNone(trace["rounds"])
        self.assertEqual(trace["round_accounting"], "missing")
        self.assertIn("no sampler or tool detail events", reasons["interaction_rounds"])
        self.assertIn("interaction_rounds", missing)

    def test_round_ids_without_tool_details_report_zero_interaction_rounds(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["model_response_rounds"], 1)
        self.assertEqual(trace["interaction_rounds"], 0)
        self.assertEqual(trace["round_accounting"], "dispatch_observed")
        self.assertIsNone(trace["tools_per_round"])
        self.assertIsNone(trace["dispatches_per_round"])
        self.assertIsNone(trace["tokens_per_round"])
        self.assertEqual([row["final_text_only"] for row in trace["rounds"]], [True])
        for field in ("tools_per_round", "dispatches_per_round", "tokens_per_round"):
            self.assertIn(field, missing)
        self.assertIn("dispatch-observed lower bound", reasons["tools_per_round"])
        self.assertIn("no denominator", reasons["tokens_per_round"])

    def test_tokens_per_round_falls_back_to_request_sum(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            detail_event("r2", sequence=3, usage=usage_for(30), round_id="round:r2"),
            tool_event("call-2", sequence=4, round_id="round:r2"),
        ])
        self.assertEqual(trace["token_round_source"], "request_sum")
        self.assertEqual(trace["tokens_per_round"], 20.0)
        self.assertNotIn("tokens_per_round", missing)

    def test_no_verified_progress_keeps_rounds_without_progress_null(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            tool_event("call-2", sequence=4, round_id="round:r2"),
        ])
        self.assertEqual(trace["interaction_rounds"], 2)
        self.assertIsNone(trace["rounds_without_progress"])
        self.assertEqual(trace["progress_accounting"], "unavailable")
        self.assertIn("rounds_without_progress", missing)
        self.assertIn("verified_progress", reasons["rounds_without_progress"])

    def test_verified_progress_marker_makes_rounds_without_progress_computable(self):
        trace, missing, _, _ = self.extract(
            [
                detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                tool_event("call-1", sequence=2, round_id="round:r1"),
                detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
                tool_event("call-2", sequence=4, round_id="round:r2"),
            ],
            session_events=[
                {"type": "verified_progress", "interaction_round_id": "round:r1"},
            ],
        )
        self.assertEqual(trace["progress_accounting"], "observed")
        self.assertEqual(trace["rounds_without_progress"], 1)
        self.assertNotIn("rounds_without_progress", missing)

    def test_mixed_progress_markers_are_unattributable_not_partially_counted(self):
        trace, missing, reasons, _ = self.extract(
            [
                detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                tool_event("call-1", sequence=2, round_id="round:r1"),
                detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
                tool_event("call-2", sequence=4, round_id="round:r2"),
            ],
            session_events=[
                {"type": "verified_progress", "interaction_round_id": "round:r1"},
                {"type": "verified_progress", "note": "no round id on this one"},
            ],
        )
        self.assertEqual(trace["interaction_rounds"], 2)
        self.assertIsNone(trace["rounds_without_progress"])
        self.assertEqual(trace["progress_accounting"], "unattributable")
        self.assertIn("rounds_without_progress", missing)
        self.assertIn("one or more progress markers", reasons["rounds_without_progress"])

    def test_progress_markers_without_any_round_id_are_unattributable(self):
        trace, missing, reasons, _ = self.extract(
            [
                detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                tool_event("call-1", sequence=2, round_id="round:r1"),
            ],
            session_events=[
                {"type": "verified_progress", "note": "no round id"},
            ],
        )
        self.assertIsNone(trace["rounds_without_progress"])
        self.assertEqual(trace["progress_accounting"], "unattributable")
        self.assertIn("rounds_without_progress", missing)
        self.assertIn("cannot be attributed to rounds", reasons["rounds_without_progress"])


class VerifiedProgressTests(unittest.TestCase):
    def extract(self, events, cli=None, session_events=None):
        return build_trace(self, events, cli, session_events=session_events)

    def test_three_kinds_across_two_rounds_aggregate(self):
        trace, missing, _, provenance = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:verification_passed:5",
                    sequence=5,
                    kind="verification_passed",
                    tool_call_id="call-1",
                    tool_name="run_terminal_command",
                    evidence_hash="b" * 64,
                ),
                progress_event_record(
                    event_id="progress:call-2:artifact_write:6",
                    sequence=6,
                    kind="artifact_write",
                    tool_call_id="call-2",
                    tool_name="search_replace",
                    evidence_hash="c" * 64,
                ),
                progress_event_record(
                    event_id="progress:call-3:novel_receipt:7",
                    sequence=7,
                    kind="novel_receipt",
                    round_id="round:r2",
                    parent_request_id="r2",
                    tool_call_id="call-3",
                    evidence_hash="d" * 64,
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertEqual(trace["progress_event_count"], 3)
        self.assertEqual(
            trace["progress_kinds"],
            {"artifact_write": 1, "novel_receipt": 1, "verification_passed": 1},
        )
        self.assertEqual(trace["verification_progress_count"], 1)
        self.assertEqual(trace["rounds_with_progress"], 2)
        self.assertEqual(trace["progress_accounting"], "observed")
        self.assertEqual(trace["rounds_without_progress"], 0)
        for field in (
            "progress_event_count",
            "verification_progress_count",
            "rounds_with_progress",
            "rounds_without_progress",
        ):
            self.assertNotIn(field, missing)
        self.assertEqual(
            [
                (
                    item["event_id"],
                    item["progress_kind"],
                    item["verification_level"],
                    item["evidence_hash"],
                    item["interaction_round_id"],
                )
                for item in provenance["progress_events"]
            ],
            [
                (
                    "progress:call-1:verification_passed:5",
                    "verification_passed",
                    "command_exit",
                    "b" * 64,
                    "round:r1",
                ),
                (
                    "progress:call-2:artifact_write:6",
                    "artifact_write",
                    "tool_success",
                    "c" * 64,
                    "round:r1",
                ),
                (
                    "progress:call-3:novel_receipt:7",
                    "novel_receipt",
                    "tool_receipt",
                    "d" * 64,
                    "round:r2",
                ),
            ],
        )

    def test_round_without_progress_is_counted_when_markers_are_attributable(self):
        trace, missing, _, _ = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:artifact_write:5",
                    sequence=5,
                    kind="artifact_write",
                    tool_name="search_replace",
                    evidence_hash="b" * 64,
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertEqual(trace["progress_event_count"], 1)
        self.assertEqual(trace["rounds_with_progress"], 1)
        self.assertEqual(trace["progress_accounting"], "observed")
        self.assertEqual(trace["rounds_without_progress"], 1)
        self.assertNotIn("rounds_without_progress", missing)

    def test_invalid_progress_kind_fails_closed_and_keeps_provider_usage(self):
        trace, missing, reasons, _ = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-9:made_up:8",
                    sequence=8,
                    kind="made_up",
                    level="command_exit",
                    evidence_hash="e" * 64,
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertIsNone(trace["progress_event_count"])
        self.assertIsNone(trace["progress_kinds"])
        self.assertIsNone(trace["verification_progress_count"])
        self.assertIsNone(trace["rounds_with_progress"])
        self.assertIsNone(trace["rounds_without_progress"])
        for field in (
            "progress_event_count",
            "progress_kinds",
            "verification_progress_count",
            "rounds_with_progress",
            "rounds_without_progress",
        ):
            self.assertIn(field, missing)
        self.assertIn("made_up", reasons["progress_event_count"])
        # The rejected progress event must not void the provider token truth.
        self.assertEqual(trace["request_totals"]["total_tokens"], 30)
        self.assertEqual(trace["task_totals"]["total_tokens"], 60)
        self.assertEqual(trace["interaction_rounds"], 2)
        self.assertEqual(trace["round_accounting"], "dispatch_observed")
        self.assertNotIn("request_totals.total_tokens", missing)
        self.assertNotIn("task_totals.total_tokens", missing)

    def test_default_progress_event_name_is_the_closed_dotted_shape(self):
        trace, missing, _, provenance = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:artifact_write:5",
                    sequence=5,
                    kind="artifact_write",
                    tool_name="search_replace",
                    evidence_hash="b" * 64,
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertEqual(trace["progress_event_count"], 1)
        self.assertNotIn("progress_event_count", missing)
        self.assertNotIn(
            "legacy_event_name",
            provenance["progress_events"][0],
            "a new-shape event carries no legacy marker",
        )

    def test_legacy_progress_event_name_still_counts_and_is_marked(self):
        trace, missing, _, provenance = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:artifact_write:5",
                    sequence=5,
                    kind="artifact_write",
                    tool_name="search_replace",
                    evidence_hash="b" * 64,
                    event=collect_e0.PROGRESS_EVENT_KIND_LEGACY,
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        # The pre-closure discriminator is readable evidence, not an error.
        self.assertEqual(trace["progress_event_count"], 1)
        self.assertEqual(trace["progress_kinds"], {"artifact_write": 1})
        self.assertNotIn("progress_event_count", missing)
        # It is marked legacy in the provenance, never silently relabelled.
        self.assertEqual(
            provenance["progress_events"][0]["legacy_event_name"],
            collect_e0.PROGRESS_EVENT_KIND_LEGACY,
        )

    def test_unknown_progress_event_name_fails_closed(self):
        trace, missing, reasons, _ = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:artifact_write:5",
                    sequence=5,
                    kind="artifact_write",
                    tool_name="search_replace",
                    evidence_hash="b" * 64,
                    event="bogus_name",
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertIsNone(trace["progress_event_count"])
        self.assertIn("progress_event_count", missing)
        self.assertIn(
            "not a harness.task.progress event", reasons["progress_event_count"]
        )
        self.assertEqual(trace["request_totals"]["total_tokens"], 30)

    def test_progress_level_must_match_its_kind(self):
        trace, missing, reasons, _ = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:verification_passed:5",
                    sequence=5,
                    kind="verification_passed",
                    level="tool_success",
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertIsNone(trace["progress_event_count"])
        self.assertIn("progress_event_count", missing)
        self.assertIn("does not match", reasons["progress_event_count"])
        self.assertEqual(trace["request_totals"]["total_tokens"], 30)

    def test_progress_round_must_be_derived_from_parent_request(self):
        trace, missing, reasons, _ = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:novel_receipt:5",
                    sequence=5,
                    round_id="round:other",
                    parent_request_id="r1",
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertIsNone(trace["progress_event_count"])
        self.assertIn("progress_event_count", missing)
        self.assertIn("round:other", reasons["progress_event_count"])
        self.assertEqual(trace["request_totals"]["total_tokens"], 30)

    def test_progress_evidence_hash_must_be_lowercase_hex64(self):
        for bad_hash in ("A" * 64, "a" * 63, "a" * 65, 12345, None):
            with self.subTest(evidence_hash=bad_hash):
                trace, missing, reasons, _ = self.extract(
                    PROGRESS_BASE_EVENTS
                    + [
                        progress_event_record(
                            event_id=f"progress:call-1:novel_receipt:{5 if bad_hash != 12345 else 6}",
                            sequence=5,
                            evidence_hash=bad_hash,
                        ),
                    ],
                    cli=PROGRESS_CLI_USAGE,
                )
                self.assertIsNone(trace["progress_event_count"])
                self.assertIn("progress_event_count", missing)
                self.assertIn("evidence_hash", reasons["progress_event_count"])
                self.assertEqual(trace["request_totals"]["total_tokens"], 30)

    def test_progress_missing_or_illegal_fields_fail_closed(self):
        cases = {
            "event_id": {"event_id": None},
            "tool_name": {"tool_name": ""},
            "session_id": {"session_id": None},
            "task_id": {"task_id": None},
            "parent_request_id": {"parent_request_id": None},
            "sequence_zero": {"sequence": 0},
            "sequence_string": {"sequence": "5"},
            "schema_version": {"schema_version": 2},
            "outcome": {"outcome": "error"},
        }
        for name, overrides in cases.items():
            with self.subTest(case=name):
                trace, missing, reasons, _ = self.extract(
                    PROGRESS_BASE_EVENTS + [progress_event_record(**overrides)],
                    cli=PROGRESS_CLI_USAGE,
                )
                self.assertIsNone(trace["progress_event_count"])
                self.assertIn("progress_event_count", missing)
                self.assertIn("progress", reasons["progress_event_count"])
                self.assertEqual(trace["request_totals"]["total_tokens"], 30)
                self.assertEqual(trace["task_totals"]["total_tokens"], 60)

    def test_duplicate_progress_event_is_counted_once(self):
        record = progress_event_record(
            event_id="progress:call-1:novel_receipt:5", sequence=5
        )
        trace, missing, _, _ = self.extract(
            PROGRESS_BASE_EVENTS + [record, dict(record)], cli=PROGRESS_CLI_USAGE
        )
        self.assertEqual(trace["progress_event_count"], 1)
        self.assertEqual(trace["rounds_with_progress"], 1)
        self.assertNotIn("progress_event_count", missing)

    def test_conflicting_progress_event_id_is_invalid(self):
        trace, missing, reasons, _ = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:novel_receipt:5",
                    sequence=5,
                    evidence_hash="a" * 64,
                ),
                progress_event_record(
                    event_id="progress:call-1:novel_receipt:5",
                    sequence=5,
                    evidence_hash="b" * 64,
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertIsNone(trace["progress_event_count"])
        self.assertIn("progress_event_count", missing)
        self.assertIn("conflicting progress event_id", reasons["progress_event_count"])
        self.assertEqual(trace["request_totals"]["total_tokens"], 30)

    def test_same_evidence_same_round_counts_once_other_round_is_kept(self):
        trace, missing, _, _ = self.extract(
            PROGRESS_BASE_EVENTS
            + [
                progress_event_record(
                    event_id="progress:call-1:novel_receipt:5",
                    sequence=5,
                    round_id="round:r1",
                    parent_request_id="r1",
                    evidence_hash="e" * 64,
                ),
                progress_event_record(
                    event_id="progress:call-2:novel_receipt:6",
                    sequence=6,
                    round_id="round:r1",
                    parent_request_id="r1",
                    evidence_hash="e" * 64,
                ),
                progress_event_record(
                    event_id="progress:call-3:novel_receipt:7",
                    sequence=7,
                    round_id="round:r2",
                    parent_request_id="r2",
                    evidence_hash="e" * 64,
                ),
            ],
            cli=PROGRESS_CLI_USAGE,
        )
        self.assertEqual(trace["progress_event_count"], 2)
        self.assertEqual(trace["rounds_with_progress"], 2)
        self.assertNotIn("progress_event_count", missing)

    def test_run_without_progress_events_keeps_fields_null(self):
        trace, missing, reasons, _ = self.extract(
            PROGRESS_BASE_EVENTS, cli=PROGRESS_CLI_USAGE
        )
        self.assertIsNone(trace["progress_event_count"])
        self.assertEqual(trace["progress_kinds"], {})
        self.assertIsNone(trace["verification_progress_count"])
        self.assertIsNone(trace["rounds_with_progress"])
        self.assertIsNone(trace["rounds_without_progress"])
        self.assertEqual(trace["progress_accounting"], "unavailable")
        for field in (
            "progress_event_count",
            "verification_progress_count",
            "rounds_with_progress",
            "rounds_without_progress",
        ):
            self.assertIn(field, missing)
        self.assertNotIn("progress_kinds", missing)
        self.assertIn("harness.task.progress", reasons["progress_event_count"])


class ToolStageTests(unittest.TestCase):
    """tool_stage=proposed|denied|completed semantics and legacy compatibility."""

    def extract(self, events, cli=None, session_events=None):
        return build_trace(self, events, cli, session_events=session_events)

    def test_legacy_completed_without_stage_stays_dispatch_observed(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            tool_event("call-2", sequence=4, round_id="round:r2"),
        ], {
            "modelUsage": {"model": {"modelCalls": 2}},
            "usage": {
                "input_tokens": 30,
                "cache_read_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 30,
            },
        })
        self.assertEqual(trace["round_accounting"], "dispatch_observed")
        self.assertIsNone(trace["tool_calls_proposed"])
        self.assertIn("tool_calls_proposed", missing)
        self.assertIn("three-stage", reasons["tool_calls_proposed"])
        self.assertIsNone(trace["tool_calls_denied"])
        self.assertIn("tool_calls_denied", missing)
        self.assertEqual(trace["tool_calls_completed"], 2)
        self.assertEqual(trace["tool_dispatches"], 2)
        self.assertEqual(trace["tool_callback_count"], 2)
        self.assertEqual(trace["interaction_rounds"], 2)
        self.assertEqual(trace["tools_per_round"], 1.0)
        self.assertIs(trace["tools_per_round_lower_bound"], True)
        for field in ("tool_calls_completed", "tool_dispatches", "tools_per_round"):
            self.assertNotIn(field, missing)

    def test_proposed_round_fully_denied_still_counts_as_interaction_round(self):
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="proposed"),
            tool_event("call-1", sequence=3, round_id="round:r1", stage="denied"),
        ], {
            "modelUsage": {"model": {"modelCalls": 1}},
            "usage": {
                "input_tokens": 10,
                "cache_read_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 10,
            },
        })
        self.assertEqual(trace["round_accounting"], "proposed_observed")
        self.assertEqual(trace["model_response_rounds"], 1)
        self.assertEqual(trace["interaction_rounds"], 1)
        self.assertEqual(trace["tool_calls_proposed"], 1)
        self.assertEqual(trace["tool_calls_denied"], 1)
        self.assertEqual(trace["tool_calls_completed"], 0)
        self.assertEqual(trace["tool_dispatches"], 0)
        self.assertEqual(trace["tool_callback_count"], 0)
        self.assertEqual(trace["tools_per_round"], 1.0)
        self.assertIs(trace["tools_per_round_lower_bound"], False)
        self.assertEqual(trace["dispatches_per_round"], 0.0)
        self.assertEqual(trace["tokens_per_round"], 10.0)
        self.assertEqual(trace["rounds"][0]["tool_calls_proposed"], 1)
        self.assertEqual(trace["rounds"][0]["tool_calls_denied"], 1)
        self.assertEqual(trace["rounds"][0]["tool_calls_completed"], 0)
        self.assertFalse(trace["rounds"][0]["final_text_only"])
        for field in (
            "tool_calls_proposed",
            "tool_calls_denied",
            "tool_calls_completed",
            "tool_dispatches",
            "dispatches_per_round",
        ):
            self.assertNotIn(field, missing)

    def test_completed_without_proposed_is_missing_not_dispatch_observed(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="completed"),
        ])
        self.assertNotIn("cost_events", missing)
        self.assertEqual(trace["round_accounting"], "missing")
        for field in (
            "model_response_rounds",
            "interaction_rounds",
            "tools_per_round",
            "tools_per_round_lower_bound",
            "dispatches_per_round",
            "tokens_per_round",
            "rounds",
            "tool_calls_proposed",
            "tool_calls_denied",
            "tool_calls_completed",
            "tool_dispatches",
        ):
            self.assertIsNone(trace[field])
            self.assertIn(field, missing)
        self.assertIn("tool_stage", reasons["interaction_rounds"])
        self.assertIn("no proposed event", reasons["interaction_rounds"])

    def test_three_stage_lifecycle_aggregates_proposed_denied_completed(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="proposed"),
            tool_event("call-2", sequence=3, round_id="round:r1", stage="proposed"),
            tool_event("call-2", sequence=4, round_id="round:r1", stage="denied"),
            tool_event("call-1", sequence=5, round_id="round:r1", stage="completed"),
            detail_event("r2", sequence=6, usage=usage_for(20), round_id="round:r2"),
            tool_event("call-3", sequence=7, round_id="round:r2", stage="proposed"),
            tool_event("call-3", sequence=8, round_id="round:r2", stage="completed"),
            detail_event("r3", sequence=9, usage=usage_for(30), round_id="round:r3"),
        ], {
            "modelUsage": {"model": {"modelCalls": 3}},
            "usage": {
                "input_tokens": 60,
                "cache_read_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 60,
            },
        })
        self.assertEqual(trace["round_accounting"], "proposed_observed")
        self.assertEqual(trace["model_response_rounds"], 3)
        self.assertEqual(trace["interaction_rounds"], 2)
        self.assertEqual(trace["tool_calls_proposed"], 3)
        self.assertEqual(trace["tool_calls_denied"], 1)
        self.assertEqual(trace["tool_calls_completed"], 2)
        self.assertEqual(trace["tool_dispatches"], 2)
        self.assertEqual(trace["tool_callback_count"], 2)
        self.assertEqual(trace["tools_per_round"], 1.5)
        self.assertIs(trace["tools_per_round_lower_bound"], False)
        self.assertEqual(trace["dispatches_per_round"], 1.0)
        self.assertEqual(trace["tokens_per_round"], 30.0)
        self.assertEqual(
            [
                (
                    row["interaction_round_id"],
                    row["tool_calls_proposed"],
                    row["tool_calls_denied"],
                    row["tool_calls_completed"],
                    row["tool_dispatches"],
                    row["final_text_only"],
                )
                for row in trace["rounds"]
            ],
            [
                ("round:r1", 2, 1, 1, 1, False),
                ("round:r2", 1, 0, 1, 1, False),
                ("round:r3", 0, 0, 0, 0, True),
            ],
        )
        # Only completed dispatches are receipts: the proposed/denied events of
        # call-1/call-2 must not enter the post-tool token pairing.
        self.assertEqual(trace["post_tool_input_tokens"], 50)
        self.assertEqual(
            [item["event_id"] for item in provenance["post_tool_input_tokens"]],
            ["tool:call-1:completed:5", "tool:call-3:completed:8"],
        )
        self.assertEqual(
            [item["tool_stage"] for item in provenance["tool_cost_details"]],
            ["proposed", "proposed", "denied", "completed", "proposed", "completed"],
        )
        self.assertEqual(
            [
                [entry["tool_stage"] for entry in row["tool_stage_events"]]
                for row in provenance["round_metrics"]["per_round"]
            ],
            [["proposed", "proposed", "denied", "completed"], ["proposed", "completed"], []],
        )
        for field in (
            "tool_calls_proposed",
            "tool_calls_denied",
            "tool_calls_completed",
            "tool_dispatches",
            "post_tool_input_tokens",
        ):
            self.assertNotIn(field, missing)

    def test_duplicate_proposed_dedupes_and_conflicting_proposed_is_invalid(self):
        replayed, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="proposed"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="proposed"),
            tool_event("call-1", sequence=3, round_id="round:r1", stage="completed"),
        ])
        self.assertEqual(replayed["round_accounting"], "proposed_observed")
        self.assertEqual(replayed["tool_calls_proposed"], 1)
        self.assertEqual(replayed["tool_calls_completed"], 1)
        self.assertNotIn("cost_events", missing)

        retried, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="proposed"),
            tool_event("call-1", sequence=3, round_id="round:r1", stage="completed"),
            tool_event("call-1", sequence=4, round_id="round:r1", stage="completed"),
        ])
        self.assertEqual(retried["round_accounting"], "proposed_observed")
        self.assertEqual(retried["tool_calls_completed"], 1)
        self.assertEqual(retried["tool_dispatches"], 2)
        self.assertEqual(retried["tool_callback_count"], 2)
        self.assertNotIn("cost_events", missing)

        # A duplicate denied stage is rejected the same way as a duplicate
        # proposed stage; only completed may repeat.
        denied_twice, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="proposed"),
            tool_event("call-1", sequence=3, round_id="round:r1", stage="denied"),
            tool_event("call-1", sequence=4, round_id="round:r1", stage="denied"),
        ])
        self.assertIn("cost_events", missing)
        self.assertIn("duplicate denied", reasons["cost_events"])

        conflicted, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1", stage="proposed"),
            tool_event("call-1", sequence=4, round_id="round:r1", stage="proposed"),
        ])
        self.assertIn("cost_events", missing)
        self.assertIn("duplicate proposed", reasons["cost_events"])
        self.assertEqual(conflicted["round_accounting"], "missing")
        self.assertIsNone(conflicted["tool_calls_proposed"])
        self.assertIsNone(conflicted["interaction_rounds"])

    def test_illegal_stage_field_combinations_fail_closed(self):
        cases = {
            "unknown tool_stage": ("completed", {"tool_stage": "weird"}),
            "explicit null tool_stage": ("completed", {"tool_stage": None}),
            "proposed with duration_ms": ("proposed", {"duration_ms": 5}),
            "proposed with receipt_hash": ("proposed", {"receipt_hash": "a" * 64}),
            "proposed with denial_code": ("proposed", {"denial_code": "permission_denied"}),
            "proposed with error outcome": ("proposed", {"outcome": "error"}),
            "denied with ok outcome": ("denied", {"outcome": "ok"}),
            "denied without denial_code": ("denied", {"denial_code": None}),
            "denied without receipt_hash": ("denied", {"receipt_hash": None}),
            "denied with duration_ms": ("denied", {"duration_ms": 5}),
            "completed without duration_ms": ("completed", {"duration_ms": None}),
            "completed with negative duration_ms": ("completed", {"duration_ms": -1}),
            "completed without receipt_hash": ("completed", {"receipt_hash": None}),
            "completed with denial_code": ("completed", {"denial_code": "permission_denied"}),
        }
        for name, (stage, overrides) in cases.items():
            with self.subTest(case=name):
                event = tool_event("call-1", sequence=2, round_id="round:r1", stage=stage)
                event["ctx"].update(overrides)
                trace, missing, reasons, _ = self.extract([
                    detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                    event,
                ])
                self.assertIn("cost_events", missing, name)
                self.assertIn("invalid tool detail semantics", reasons["cost_events"], name)
                self.assertEqual(trace["round_accounting"], "missing", name)
                self.assertIsNone(trace["interaction_rounds"], name)
                self.assertIsNone(trace["tool_callback_count"], name)
                self.assertIsNone(trace["tool_calls_proposed"], name)
                self.assertIsNone(trace["tool_calls_completed"], name)
                self.assertIsNone(trace["tool_dispatches"], name)
                self.assertTrue(missing, name)


class FallbackReworkTests(unittest.TestCase):
    """phase="fallback" rework detail semantics and honest aggregation."""

    def extract(self, events, cli=None):
        return build_trace(self, events, cli)

    def test_compaction_and_auth_fallbacks_are_counted_without_polluting_rounds(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            metrics_event("r1", 1, sequence=101),
            metrics_event("r2", 1, sequence=102),
            fallback_event("r1", sequence=4),
            fallback_event("r2", kind="auth_refresh_resubmit", reason="auth_401", sequence=5),
        ], {
            "modelUsage": {"model": {"modelCalls": 2}},
            "usage": {
                "input_tokens": 30,
                "cache_read_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 30,
            },
        })
        self.assertEqual(trace["fallback_count"], 2)
        self.assertEqual(trace["rework_count"], 2)
        self.assertEqual(trace["fallback_kinds"], {
            "compaction_resubmit": 1,
            "auth_refresh_resubmit": 1,
        })
        for field in ("fallback_count", "rework_count"):
            self.assertNotIn(field, missing)
        self.assertNotIn("cost_events", missing)
        # Fallback events never enter the round, tool-callback, retry or token
        # accounting even though they name a round and a request id.
        self.assertEqual(trace["model_response_rounds"], 2)
        self.assertEqual(trace["interaction_rounds"], 1)
        self.assertEqual(trace["tool_callback_count"], 1)
        self.assertEqual(trace["retry_count"], 0)
        self.assertEqual(trace["request_totals"], usage_for(30))
        self.assertEqual(
            [
                (item["event_id"], item["rework_kind"], item["reason_code"])
                for item in provenance["fallback_events"]
            ],
            [
                ("rework:r1:compaction_resubmit:4", "compaction_resubmit", "context_length"),
                ("rework:r2:auth_refresh_resubmit:5", "auth_refresh_resubmit", "auth_401"),
            ],
        )

    def test_illegal_fallback_combinations_fail_closed(self):
        cases = {
            "reason/kind mismatch (compaction + auth_401)": {"reason_code": "auth_401"},
            "reason/kind mismatch (auth + context_length)": {
                "kind": "auth_refresh_resubmit",
                "reason_code": "context_length",
            },
            "unknown rework_kind": {"kind": "weird", "reason_code": "context_length"},
            "missing rework_kind": {"rework_kind": None},
            "missing reason_code": {"reason_code": None},
            "retry_of mismatch": {"retry_of": "other-request"},
            "missing retry_of": {"retry_of": None},
            "round mismatch": {"interaction_round_id": "round:other"},
            "missing round id": {"interaction_round_id": None},
            "missing request_id": {
                "request_id": None,
                "interaction_round_id": "round:r1",
                "retry_of": "r1",
            },
            "error outcome": {"outcome": "error"},
            "cancelled outcome": {"outcome": "cancelled"},
            "non-null duration_ms": {"duration_ms": 5},
            "non-null usage_source": {"usage_source": "provider"},
            "non-null request_usage": {"request_usage": usage_for(5)},
            "non-null tool_call_id": {"tool_call_id": "call-1"},
            "non-null observation_id": {"observation_id": "obs-1"},
            "non-null tool_name": {"tool_name": "read_file"},
            "non-null receipt_hash": {"receipt_hash": "a" * 64},
        }
        for name, overrides in cases.items():
            with self.subTest(case=name):
                overrides = dict(overrides)
                request_id = overrides.pop("request_id", "r1")
                trace, missing, reasons, _ = self.extract([
                    detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                    fallback_event(request_id, sequence=2, **overrides),
                ])
                self.assertIn("cost_events", missing, name)
                self.assertIn("invalid fallback detail semantics", reasons["cost_events"], name)
                self.assertIsNone(trace["fallback_count"], name)
                self.assertIsNone(trace["rework_count"], name)
                self.assertIsNone(trace["fallback_kinds"], name)
                for field in ("fallback_count", "rework_count", "fallback_kinds"):
                    self.assertIn(field, missing, name)

    def test_duplicate_fallback_dedupes_and_conflict_is_invalid(self):
        replayed, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            fallback_event("r1", sequence=2),
            fallback_event("r1", sequence=2),
            metrics_event("r1", 1),
        ])
        self.assertEqual(replayed["fallback_count"], 1)
        self.assertEqual(replayed["rework_count"], 1)
        self.assertEqual(replayed["fallback_kinds"], {"compaction_resubmit": 1})
        self.assertNotIn("cost_events", missing)
        self.assertNotIn("fallback_count", missing)

        # Same event_id with a different payload (sequence here) is a conflict,
        # not a second fallback: the whole fallback accounting fails closed.
        conflicting = fallback_event("r1", sequence=3)
        conflicting["ctx"]["event_id"] = "rework:r1:compaction_resubmit:2"
        conflicted, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            fallback_event("r1", sequence=2),
            conflicting,
        ])
        self.assertIn("cost_events", missing)
        self.assertIn("conflicting fallback", reasons["cost_events"])
        self.assertIsNone(conflicted["fallback_count"])
        self.assertIsNone(conflicted["rework_count"])
        self.assertIsNone(conflicted["fallback_kinds"])
        self.assertIn("fallback_count", missing)

    def test_no_sampler_observation_stays_null_and_missing(self):
        trace, missing, reasons, _ = self.extract([])
        self.assertIsNone(trace["fallback_count"])
        self.assertIsNone(trace["rework_count"])
        self.assertIsNone(trace["fallback_kinds"])
        for field in ("fallback_count", "rework_count", "fallback_kinds"):
            self.assertIn(field, missing)
        self.assertIn("no valid sampler detail observation", reasons["fallback_count"])

    def test_sampler_without_fallback_is_observed_zero(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            metrics_event("r1", 1),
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


class CompactionCostEventTests(unittest.TestCase):
    """phase="compaction" summarization semantics and honest aggregation."""

    def extract(self, events, cli=None, **kwargs):
        return build_trace(self, events, cli, **kwargs)

    def test_two_compactions_report_estimate_without_polluting_provider_truth(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            compaction_event("compact-1", observation_id="obs-1", sequence=6, estimated_tokens=4321),
            compaction_event(
                "compact-2",
                observation_id="obs-2",
                sequence=7,
                estimated_tokens=100,
                parent_request_id="r1",
            ),
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            metrics_event("r1", 1, sequence=101),
            metrics_event("r2", 1, sequence=102),
        ], {
            "modelUsage": {"model": {"modelCalls": 2}},
            "usage": {
                "input_tokens": 30,
                "cache_read_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 30,
            },
        })
        self.assertEqual(trace["compaction_request_count"], 2)
        self.assertEqual(trace["compaction_tokens_estimated"], 4421)
        self.assertEqual(trace["compaction_parent_missing_count"], 1)
        self.assertEqual(trace["compaction_failure_count"], 0)
        self.assertEqual(trace["legacy_compaction_shape"], False)
        self.assertEqual(trace["compaction_round_accounting"], "missing_parent")
        self.assertEqual(trace["compaction_usage_source"], "estimate")
        self.assertEqual(trace["task_totals_with_compaction"], {
            "input_tokens": 4451,
            "cached_input_tokens": 0,
            "output_tokens": 0,
            "total_tokens": 4451,
            "base_source": "task_total",
        })
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
            "task_totals_with_compaction.input_tokens",
            "task_totals_with_compaction.total_tokens",
        ):
            self.assertNotIn(field, missing)
        self.assertNotIn("cost_events", missing)
        # Provider truth keeps only the provider-accounted requests: the
        # estimate never enters request_totals or task_totals.
        self.assertEqual(trace["request_totals"], usage_for(30))
        self.assertEqual(trace["task_totals"]["input_tokens"], 30)
        self.assertEqual(trace["task_totals"]["total_tokens"], 30)
        # The estimate never enters the round, tool-callback or fallback
        # accounting even though a compaction names a request and a round.
        self.assertEqual(trace["model_response_rounds"], 2)
        self.assertEqual(trace["interaction_rounds"], 1)
        self.assertEqual(trace["tool_callback_count"], 1)
        self.assertEqual(trace["retry_count"], 0)
        self.assertEqual(trace["fallback_count"], 0)
        self.assertEqual(trace["rework_count"], 0)
        self.assertEqual(trace["fallback_kinds"], {})
        self.assertEqual(
            [
                (
                    item["event_id"],
                    item["request_id"],
                    item["observation_id"],
                    item["parent_request_id"],
                    item["interaction_round_id"],
                    item["estimated_tokens"],
                )
                for item in provenance["compaction_events"]
            ],
            [
                ("compaction:obs-1:6", "compact-1", "obs-1", None, None, 4321),
                ("compaction:obs-2:7", "compact-2", "obs-2", "r1", "round:r1", 100),
            ],
        )

    def test_failed_compaction_counts_as_request_and_cost(self):
        # A failed request spent its tokens: it still counts as a request and
        # as estimated cost, and it is tallied in compaction_failure_count.
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event("compact-1", observation_id="obs-1", sequence=6, estimated_tokens=4321),
            compaction_event(
                "compact-2",
                observation_id="obs-2",
                sequence=7,
                estimated_tokens=100,
                outcome="error",
                duration_ms=30000,
                receipt_hash="b" * 64,
            ),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["compaction_request_count"], 2)
        self.assertEqual(trace["compaction_tokens_estimated"], 4421)
        self.assertEqual(trace["compaction_failure_count"], 1)
        self.assertEqual(trace["legacy_compaction_shape"], False)
        self.assertNotIn("cost_events", missing)
        self.assertNotIn("compaction_failure_count", missing)
        self.assertEqual(
            [
                (item["event_id"], item["outcome"], item["duration_ms"])
                for item in provenance["compaction_events"]
            ],
            [
                ("compaction:obs-1:6", "ok", 12),
                ("compaction:obs-2:7", "error", 30000),
            ],
        )

    def test_estimate_cancelled_counts_as_request_without_failure(self):
        # U-6: a request cancelled after the usage stream was established keeps
        # its estimate; it counts as a request but not as a failure.
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event(
                "compact-1",
                observation_id="obs-1",
                sequence=6,
                estimated_tokens=4321,
                outcome="cancelled",
                duration_ms=30000,
                receipt_hash="b" * 64,
            ),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["compaction_request_count"], 1)
        self.assertEqual(trace["compaction_tokens_estimated"], 4321)
        self.assertEqual(trace["compaction_failure_count"], 0)
        self.assertEqual(trace["legacy_compaction_shape"], False)
        self.assertEqual(trace["compaction_usage_source"], "estimate")
        self.assertNotIn("cost_events", missing)
        self.assertNotIn("compaction_request_count", missing)
        self.assertEqual(
            [
                (item["event_id"], item["outcome"], item["estimated_tokens"])
                for item in provenance["compaction_events"]
            ],
            [("compaction:obs-1:6", "cancelled", 4321)],
        )

    def test_null_usage_error_and_cancelled_count_without_tokens(self):
        # U-6: a request that failed or was cancelled before the usage stream
        # was established reports a null usage block. It still counts as a
        # request, never moves the estimate, and only `error` counts as a
        # failure.
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            null_usage_compaction_event("compact-1", observation_id="obs-1", sequence=6),
            null_usage_compaction_event(
                "compact-2",
                observation_id="obs-2",
                sequence=7,
                outcome="cancelled",
            ),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["compaction_request_count"], 2)
        self.assertEqual(trace["compaction_tokens_estimated"], 0)
        self.assertEqual(trace["compaction_failure_count"], 1)
        self.assertEqual(trace["legacy_compaction_shape"], False)
        self.assertEqual(trace["compaction_usage_source"], "none")
        self.assertEqual(trace["compaction_round_accounting"], "missing_parent")
        self.assertNotIn("cost_events", missing)
        self.assertNotIn("compaction_tokens_estimated", missing)
        # The null block is kept verbatim and the estimate stays null: nothing
        # is invented for a request that never reported usage.
        self.assertEqual(
            [
                (
                    item["event_id"],
                    item["usage_source"],
                    item["estimated_tokens"],
                    item["request_usage"],
                    item["outcome"],
                    item["json_path"],
                )
                for item in provenance["compaction_events"]
            ],
            [
                (
                    "compaction:obs-1:6",
                    None,
                    None,
                    dict.fromkeys(DEFAULT_USAGE),
                    "error",
                    "ctx.request_usage",
                ),
                (
                    "compaction:obs-2:7",
                    None,
                    None,
                    dict.fromkeys(DEFAULT_USAGE),
                    "cancelled",
                    "ctx.request_usage",
                ),
            ],
        )
        self.assertEqual(trace["task_totals_with_compaction"], {
            "input_tokens": 10,
            "cached_input_tokens": 0,
            "output_tokens": 0,
            "total_tokens": 10,
            "base_source": "request_sum",
        })

    def test_null_usage_ok_fails_closed(self):
        # U-6: a successful request always carries the payload-tap estimate, so
        # an ok outcome with a null usage block stays illegal.
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            null_usage_compaction_event("compact-1", sequence=6, outcome="ok"),
            metrics_event("r1", 1),
        ])
        self.assertIn("cost_events", missing)
        self.assertIn("invalid compaction cost semantics", reasons["cost_events"])
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_failure_count",
            "compaction_usage_source",
        ):
            self.assertIsNone(trace[field], field)

    def test_null_usage_carrier_malformation_fails_closed(self):
        # The null branch relaxes the usage block only: the identity, terminal
        # state, round/retry/tool rules are identical to the estimate branch.
        cases = {
            "cancelled without terminal-state fields": {
                "outcome": "cancelled",
                "duration_ms": None,
                "receipt_hash": None,
            },
            "error without receipt hash": {"outcome": "error", "receipt_hash": None},
            "uppercase receipt hash": {
                "outcome": "error",
                "receipt_hash": "A" * 64,
            },
            "timeout outcome": {"outcome": "timeout"},
            "ok outcome": {"outcome": "ok"},
            "missing usage block": {"outcome": "error", "request_usage": None},
            "partial cached tokens": {
                "outcome": "error",
                "request_usage": {
                    "input_tokens": None,
                    "cached_input_tokens": 3,
                    "output_tokens": None,
                    "total_tokens": None,
                },
            },
            "non-null output tokens": {
                "outcome": "error",
                "request_usage": {
                    "input_tokens": None,
                    "cached_input_tokens": None,
                    "output_tokens": 3,
                    "total_tokens": None,
                },
            },
        }
        for name, overrides in cases.items():
            with self.subTest(case=name):
                trace, missing, reasons, _ = self.extract([
                    detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                    null_usage_compaction_event("compact-1", sequence=6, **overrides),
                    metrics_event("r1", 1),
                ])
                self.assertIn("cost_events", missing, name)
                self.assertIn("invalid compaction cost semantics", reasons["cost_events"], name)
                self.assertIsNone(trace["compaction_request_count"], name)
                self.assertIsNone(trace["compaction_tokens_estimated"], name)
                self.assertIsNone(trace["compaction_usage_source"], name)

    def test_mixed_estimate_and_null_usage_aggregate_correctly(self):
        # estimate + null usage in one run: both count as requests, only the
        # estimate moves the token total, and the run-level source is `mixed`.
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event("compact-1", observation_id="obs-1", sequence=6, estimated_tokens=4321),
            null_usage_compaction_event("compact-2", observation_id="obs-2", sequence=7),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["compaction_request_count"], 2)
        self.assertEqual(trace["compaction_tokens_estimated"], 4321)
        self.assertEqual(trace["compaction_parent_missing_count"], 2)
        self.assertEqual(trace["compaction_failure_count"], 1)
        self.assertEqual(trace["legacy_compaction_shape"], False)
        self.assertEqual(trace["compaction_usage_source"], "mixed")
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_failure_count",
            "compaction_usage_source",
        ):
            self.assertNotIn(field, missing)
        self.assertEqual(
            [
                (item["event_id"], item["usage_source"], item["estimated_tokens"])
                for item in provenance["compaction_events"]
            ],
            [
                ("compaction:obs-1:6", "estimate", 4321),
                ("compaction:obs-2:7", None, None),
            ],
        )
        # Only the estimate is added to the base; the null-usage request adds
        # nothing it never measured.
        self.assertEqual(trace["task_totals_with_compaction"], {
            "input_tokens": 4331,
            "cached_input_tokens": 0,
            "output_tokens": 0,
            "total_tokens": 4331,
            "base_source": "request_sum",
        })

    def test_legacy_compaction_shape_stays_readable_and_is_marked(self):
        # Evidence written before the terminal-state contract (outcome ok with
        # null duration/receipt hash) keeps parsing exactly as before and is
        # marked legacy instead of being rejected or relabelled.
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            legacy_compaction_event("compact-1", sequence=6, estimated_tokens=4321),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["compaction_request_count"], 1)
        self.assertEqual(trace["compaction_tokens_estimated"], 4321)
        self.assertEqual(trace["compaction_failure_count"], 0)
        self.assertEqual(trace["legacy_compaction_shape"], True)
        self.assertNotIn("cost_events", missing)
        self.assertNotIn("legacy_compaction_shape", missing)

    def test_legacy_shape_mixed_with_new_shape_is_marked_legacy(self):
        # A run holding both shapes stays readable; the marker records that at
        # least one event predates the terminal-state contract.
        trace, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            legacy_compaction_event("compact-1", observation_id="obs-1", sequence=6),
            compaction_event("compact-2", observation_id="obs-2", sequence=7, estimated_tokens=100),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["compaction_request_count"], 2)
        self.assertEqual(trace["compaction_tokens_estimated"], 4421)
        self.assertEqual(trace["compaction_failure_count"], 0)
        self.assertEqual(trace["legacy_compaction_shape"], True)
        self.assertNotIn("cost_events", missing)

    def test_parent_round_linkage_rules(self):
        with_parent, _, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event("compact-1", sequence=6, parent_request_id="r1"),
            metrics_event("r1", 1),
        ])
        self.assertEqual(with_parent["compaction_parent_missing_count"], 0)
        self.assertEqual(with_parent["compaction_round_accounting"], "observed")
        self.assertEqual(
            [
                (item["parent_request_id"], item["interaction_round_id"])
                for item in provenance["compaction_events"]
            ],
            [("r1", "round:r1")],
        )

        without_parent, _, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event("compact-1", sequence=6),
            metrics_event("r1", 1),
        ])
        self.assertEqual(without_parent["compaction_parent_missing_count"], 1)
        self.assertEqual(without_parent["compaction_round_accounting"], "missing_parent")
        self.assertEqual(
            [
                (item["parent_request_id"], item["interaction_round_id"])
                for item in provenance["compaction_events"]
            ],
            [(None, None)],
        )

    def test_illegal_compaction_combinations_fail_closed(self):
        cases = {
            "missing request_id": {"request_id": None},
            "missing observation_id": {"observation_id": None},
            "timeout outcome": {"outcome": "timeout"},
            "unknown outcome": {"outcome": "degraded"},
            "provider usage_source": {"usage_source": "provider"},
            "missing usage_source": {"usage_source": None},
            "input/total mismatch": {
                "request_usage": {
                    "input_tokens": 10,
                    "cached_input_tokens": None,
                    "output_tokens": None,
                    "total_tokens": 11,
                }
            },
            "negative estimated tokens": {
                "request_usage": {
                    "input_tokens": -1,
                    "cached_input_tokens": None,
                    "output_tokens": None,
                    "total_tokens": -1,
                }
            },
            "non-null cached tokens": {
                "request_usage": {
                    "input_tokens": 10,
                    "cached_input_tokens": 3,
                    "output_tokens": None,
                    "total_tokens": 10,
                }
            },
            "non-null output tokens": {
                "request_usage": {
                    "input_tokens": 10,
                    "cached_input_tokens": None,
                    "output_tokens": 3,
                    "total_tokens": 10,
                }
            },
            "missing usage block": {"request_usage": None},
            "parent without round id": {"parent_request_id": "r1", "interaction_round_id": None},
            "parent round mismatch": {
                "parent_request_id": "r1",
                "interaction_round_id": "round:other",
            },
            "no parent but round id present": {
                "parent_request_id": None,
                "interaction_round_id": "round:r1",
            },
            "empty parent id": {"parent_request_id": "", "interaction_round_id": None},
            "negative duration_ms": {"duration_ms": -1},
            "non-integer duration_ms": {"duration_ms": "12"},
            "float duration_ms": {"duration_ms": 12.0},
            "error outcome without terminal-state fields": {
                "outcome": "error",
                "duration_ms": None,
                "receipt_hash": None,
            },
            "duration without receipt hash": {"receipt_hash": None},
            "receipt hash without duration": {"duration_ms": None},
            "uppercase receipt hash": {"receipt_hash": "A" * 64},
            "short receipt hash": {"receipt_hash": "a" * 63},
            "non-string receipt hash": {"receipt_hash": 12345},
            "non-null retry_of": {"retry_of": "r1"},
            "non-null retry_index": {"retry_index": 1},
            "non-null attempt_index": {"attempt_index": 2},
            "non-null tool_call_id": {"tool_call_id": "call-1"},
            "non-null tool_name": {"tool_name": "read_file"},
        }
        for name, overrides in cases.items():
            with self.subTest(case=name):
                overrides = dict(overrides)
                request_id = overrides.pop("request_id", "compact-1")
                trace, missing, reasons, _ = self.extract([
                    detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                    compaction_event(request_id, sequence=6, **overrides),
                    metrics_event("r1", 1),
                ])
                self.assertIn("cost_events", missing, name)
                self.assertIn("invalid compaction cost semantics", reasons["cost_events"], name)
                self.assertIsNone(trace["compaction_request_count"], name)
                self.assertIsNone(trace["compaction_tokens_estimated"], name)
                self.assertIsNone(trace["compaction_parent_missing_count"], name)
                self.assertIsNone(trace["compaction_failure_count"], name)
                self.assertIsNone(trace["legacy_compaction_shape"], name)
                self.assertIsNone(trace["compaction_usage_source"], name)
                # The round linkage is not observable once an event is rejected.
                self.assertEqual(
                    trace["compaction_round_accounting"], "unavailable", name
                )
                self.assertIsNone(trace["task_totals_with_compaction"], name)
                for field in (
                    "compaction_request_count",
                    "compaction_tokens_estimated",
                    "compaction_parent_missing_count",
                    "compaction_failure_count",
                    "legacy_compaction_shape",
                    "compaction_usage_source",
                    "task_totals_with_compaction",
                ):
                    self.assertIn(field, missing, name)

    def assert_provider_usage_and_rounds_intact(self, trace, missing):
        """Shared expectation: only the compaction accounting may fail closed.

        An illegal compaction is not a sampler/tool detail error, so it must not
        void the provider usage totals, the round/tool metrics or the attempt
        accounting.
        """
        self.assertEqual(trace["request_totals"], usage_for(30))
        self.assertEqual(trace["task_totals"], usage_for(30))
        self.assertEqual(trace["usage_source"], "cli.stdout.usage")
        for field in (
            "request_totals.input_tokens",
            "request_totals.cached_input_tokens",
            "request_totals.output_tokens",
            "request_totals.total_tokens",
            "task_totals.input_tokens",
            "task_totals.cached_input_tokens",
            "task_totals.output_tokens",
            "task_totals.total_tokens",
        ):
            self.assertNotIn(field, missing)
        self.assertEqual(trace["model_response_rounds"], 2)
        self.assertEqual(trace["interaction_rounds"], 1)
        self.assertEqual(trace["round_accounting"], "dispatch_observed")
        self.assertEqual(trace["tool_callback_count"], 1)
        self.assertEqual(trace["post_tool_input_tokens"], 20)
        for field in (
            "model_response_rounds",
            "interaction_rounds",
            "tool_callback_count",
            "post_tool_input_tokens",
        ):
            self.assertNotIn(field, missing)
        # Attempt accounting is the one thing that still fails closed on any
        # parse error (a pre-existing all-phases rule, not a compaction one):
        # the metrics join is guarded by `if errors`, so http_attempts/retry_count
        # stay null. Usage truth and round/tool metrics above are unaffected.
        self.assertIsNone(trace["http_attempts"])
        self.assertIsNone(trace["retry_count"])
        self.assertEqual(trace["attempt_accounting"], "missing")

    def test_illegal_compaction_leaves_provider_usage_and_rounds_intact(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            compaction_event("compact-1", sequence=6, receipt_hash="not-a-hash"),
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            metrics_event("r1", 1, sequence=101),
            metrics_event("r2", 1, sequence=102),
        ], {
            "modelUsage": {"model": {"modelCalls": 2}},
            "usage": {
                "input_tokens": 30,
                "cache_read_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 30,
            },
        })
        # The compaction accounting fails closed and the run is data_incomplete...
        self.assertIsNone(trace["compaction_request_count"])
        self.assertIsNone(trace["compaction_tokens_estimated"])
        self.assertIsNone(trace["compaction_parent_missing_count"])
        self.assertIsNone(trace["compaction_failure_count"])
        self.assertIsNone(trace["legacy_compaction_shape"])
        self.assertIsNone(trace["compaction_usage_source"])
        self.assertEqual(trace["compaction_round_accounting"], "unavailable")
        self.assertIsNone(trace["task_totals_with_compaction"])
        self.assertIn("cost_events", missing)
        self.assertIn("invalid compaction cost semantics", reasons["cost_events"])
        # ...but the provider usage truth and the round/tool metrics survive.
        self.assert_provider_usage_and_rounds_intact(trace, missing)

    def test_conflicting_compaction_event_id_leaves_provider_usage_intact(self):
        conflicting = compaction_event("compact-1", sequence=7, estimated_tokens=9999)
        conflicting["ctx"]["event_id"] = "compaction:obs-1:6"
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            tool_event("call-1", sequence=2, round_id="round:r1"),
            compaction_event("compact-1", sequence=6),
            conflicting,
            detail_event("r2", sequence=3, usage=usage_for(20), round_id="round:r2"),
            metrics_event("r1", 1, sequence=101),
            metrics_event("r2", 1, sequence=102),
        ], {
            "modelUsage": {"model": {"modelCalls": 2}},
            "usage": {
                "input_tokens": 30,
                "cache_read_input_tokens": 0,
                "output_tokens": 0,
                "total_tokens": 30,
            },
        })
        self.assertIn("cost_events", missing)
        self.assertIn("conflicting compaction cost event_id", reasons["cost_events"])
        self.assertIsNone(trace["compaction_request_count"])
        self.assertIsNone(trace["compaction_tokens_estimated"])
        self.assertIsNone(trace["compaction_parent_missing_count"])
        self.assertIsNone(trace["compaction_failure_count"])
        self.assertIsNone(trace["legacy_compaction_shape"])
        self.assertIsNone(trace["compaction_usage_source"])
        self.assertEqual(trace["compaction_round_accounting"], "unavailable")
        self.assertIsNone(trace["task_totals_with_compaction"])
        self.assert_provider_usage_and_rounds_intact(trace, missing)

    def test_duplicate_compaction_dedupes_and_conflict_is_invalid(self):
        replayed, missing, _, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event("compact-1", sequence=6),
            compaction_event("compact-1", sequence=6),
            metrics_event("r1", 1),
        ])
        self.assertEqual(replayed["compaction_request_count"], 1)
        self.assertEqual(replayed["compaction_tokens_estimated"], 4321)
        self.assertEqual(replayed["compaction_parent_missing_count"], 1)
        self.assertEqual(replayed["compaction_failure_count"], 0)
        self.assertEqual(replayed["legacy_compaction_shape"], False)
        self.assertNotIn("cost_events", missing)
        self.assertNotIn("compaction_request_count", missing)

        # Same event_id with a different payload (sequence and estimate here) is
        # a conflict, not a second compaction: the whole compaction accounting
        # fails closed.
        conflicting = compaction_event("compact-1", sequence=7, estimated_tokens=9999)
        conflicting["ctx"]["event_id"] = "compaction:obs-1:6"
        conflicted, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event("compact-1", sequence=6),
            conflicting,
        ])
        self.assertIn("cost_events", missing)
        self.assertIn("conflicting compaction cost event_id", reasons["cost_events"])
        self.assertIsNone(conflicted["compaction_request_count"])
        self.assertIsNone(conflicted["compaction_tokens_estimated"])
        self.assertIsNone(conflicted["compaction_parent_missing_count"])
        self.assertIsNone(conflicted["compaction_failure_count"])
        self.assertIsNone(conflicted["legacy_compaction_shape"])
        self.assertIsNone(conflicted["task_totals_with_compaction"])
        self.assertIn("compaction_request_count", missing)

    def test_no_sampler_keeps_compaction_null_and_unavailable(self):
        trace, missing, reasons, _ = self.extract([])
        self.assertIsNone(trace["compaction_request_count"])
        self.assertIsNone(trace["compaction_tokens_estimated"])
        self.assertIsNone(trace["compaction_parent_missing_count"])
        self.assertIsNone(trace["compaction_failure_count"])
        self.assertIsNone(trace["legacy_compaction_shape"])
        self.assertIsNone(trace["compaction_usage_source"])
        self.assertEqual(trace["compaction_round_accounting"], "unavailable")
        self.assertIsNone(trace["task_totals_with_compaction"])
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
        ):
            self.assertIn(field, missing)
        self.assertIn(
            "no valid sampler detail observation",
            reasons["compaction_request_count"],
        )

    def test_sampler_without_compaction_is_observed_zero(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            metrics_event("r1", 1),
        ])
        self.assertEqual(trace["compaction_request_count"], 0)
        self.assertEqual(trace["compaction_tokens_estimated"], 0)
        self.assertEqual(trace["compaction_parent_missing_count"], 0)
        self.assertEqual(trace["compaction_failure_count"], 0)
        self.assertIs(trace["legacy_compaction_shape"], False)
        self.assertEqual(trace["compaction_usage_source"], "none")
        self.assertEqual(trace["compaction_round_accounting"], "observed")
        self.assertEqual(trace["task_totals_with_compaction"], {
            "input_tokens": 10,
            "cached_input_tokens": 0,
            "output_tokens": 0,
            "total_tokens": 10,
            "base_source": "request_sum",
        })
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
            "task_totals_with_compaction.input_tokens",
            "task_totals_with_compaction.total_tokens",
        ):
            self.assertNotIn(field, missing)
        self.assertEqual(provenance["compaction_events"], [])
        self.assertEqual(
            provenance["task_totals_with_compaction"][0]["compaction_event_ids"],
            [],
        )
        witness = provenance["compaction_request_count"]
        self.assertEqual(witness["line"], 1)
        self.assertEqual(witness["event_id"], "req:r1:sampler:1")
        self.assertEqual(witness["request_id"], "r1")
        self.assertEqual(witness["compaction_instrumentation"], "complete-v1")

    def test_missing_compaction_gate_keeps_fields_null(self):
        trace, missing, reasons, _ = self.extract(
            [
                detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
                metrics_event("r1", 1),
            ],
            compaction_instrumentation=None,
        )
        self.assertIsNone(trace["compaction_request_count"])
        self.assertIsNone(trace["compaction_tokens_estimated"])
        self.assertIsNone(trace["compaction_parent_missing_count"])
        self.assertIsNone(trace["compaction_failure_count"])
        self.assertIsNone(trace["legacy_compaction_shape"])
        self.assertIsNone(trace["compaction_usage_source"])
        self.assertEqual(trace["compaction_round_accounting"], "unavailable")
        self.assertIsNone(trace["task_totals_with_compaction"])
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
        ):
            self.assertIn(field, missing)
        self.assertIn(
            "compaction_instrumentation must be complete-v1",
            reasons["compaction_request_count"],
        )

    def test_sampler_with_corrupt_jsonl_keeps_compaction_null(self):
        trace, missing, _, _ = self.extract(
            [detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1")],
            unified_suffix="{not-json\n",
        )
        self.assertIsNone(trace["compaction_request_count"])
        self.assertIsNone(trace["compaction_tokens_estimated"])
        self.assertIsNone(trace["compaction_parent_missing_count"])
        self.assertIsNone(trace["compaction_failure_count"])
        self.assertIsNone(trace["legacy_compaction_shape"])
        self.assertIsNone(trace["compaction_usage_source"])
        self.assertEqual(trace["compaction_round_accounting"], "unavailable")
        self.assertIsNone(trace["task_totals_with_compaction"])
        for field in (
            "compaction_request_count",
            "compaction_tokens_estimated",
            "compaction_parent_missing_count",
            "compaction_failure_count",
            "legacy_compaction_shape",
            "compaction_usage_source",
        ):
            self.assertIn(field, missing)

    def test_compaction_inclusive_total_falls_back_to_request_sum(self):
        trace, missing, _, provenance = self.extract([
            detail_event("r1", sequence=1, usage=usage_for(10), round_id="round:r1"),
            compaction_event("compact-1", sequence=6, estimated_tokens=4321),
            metrics_event("r1", 1),
        ])
        # updates.jsonl carries no turn_completed usage, so the sampler request
        # sum is the only honest base and must be named as such.
        self.assertTrue(all(value is None for value in trace["task_totals"].values()))
        self.assertEqual(trace["task_totals_with_compaction"], {
            "input_tokens": 4331,
            "cached_input_tokens": 0,
            "output_tokens": 0,
            "total_tokens": 4331,
            "base_source": "request_sum",
        })
        self.assertNotIn("task_totals_with_compaction.input_tokens", missing)
        self.assertEqual(
            provenance["task_totals_with_compaction"][0]["base_source"], "request_sum"
        )

    def test_compaction_inclusive_total_stays_null_without_a_base(self):
        trace, missing, reasons, _ = self.extract([
            detail_event("r1", sequence=1, usage=None, round_id="round:r1"),
            compaction_event("compact-1", sequence=6, estimated_tokens=4321),
            metrics_event("r1", 1),
        ])
        # The estimate itself stays reported; only the combined total has no base.
        self.assertEqual(trace["compaction_request_count"], 1)
        self.assertEqual(trace["compaction_tokens_estimated"], 4321)
        self.assertIsNone(trace["task_totals_with_compaction"])
        for field in ("task_totals_with_compaction.input_tokens", "task_totals_with_compaction.total_tokens"):
            self.assertIn(field, missing)
        self.assertIn("no base", reasons["task_totals_with_compaction.input_tokens"])


class BinaryFingerprintTests(unittest.TestCase):
    def collect(self, per_run_hash=None, per_run_version=None):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        run_root = root / "runs"
        run_dir = run_root / "E0-BASE-T-TEST-r3"
        evidence_root = root / "evidence"
        evidence_dir = evidence_root / run_dir.name
        run_dir.mkdir(parents=True)
        evidence_dir.mkdir(parents=True)
        (evidence_root / "head.txt").write_text("commit-1\n", encoding="utf-8")
        (evidence_root / "binary.sha256").write_text(
            "a" * 64 + " *arm-binary.exe\n", encoding="utf-8"
        )
        (evidence_root / "binary-version.txt").write_text(
            "qidi old (ac616221) [alpha]\n", encoding="utf-8"
        )
        if per_run_hash is not None:
            (evidence_dir / "binary.sha256").write_text(
                per_run_hash + " *run-binary.exe\n", encoding="utf-8"
            )
        if per_run_version is not None:
            (evidence_dir / "binary-version.txt").write_text(
                per_run_version + "\n", encoding="utf-8"
            )
        row = collect_e0.collect_run(run_dir, run_root, evidence_root)
        return row, evidence_dir, evidence_root

    def test_per_run_hash_and_version_take_precedence_and_mark_drift(self):
        row, evidence_dir, _ = self.collect(
            per_run_hash="b" * 64,
            per_run_version="qidi new (bd985840) [alpha]",
        )
        self.assertEqual(row["binary_sha256"], "b" * 64)
        self.assertEqual(row["binary_version"], "qidi new (bd985840) [alpha]")
        self.assertEqual(row["run_status"], "invalid")
        self.assertEqual(row["block_reason"], "binary_drift")
        self.assertEqual(
            row["provenance"]["binary_sha256"]["file"],
            collect_e0.norm(evidence_dir / "binary.sha256"),
        )
        self.assertEqual(row["provenance"]["binary_sha256"]["source"], "per_run")
        self.assertEqual(
            row["provenance"]["binary_version"]["file"],
            collect_e0.norm(evidence_dir / "binary-version.txt"),
        )
        self.assertEqual(row["provenance"]["binary_drift"]["arm_sha256"], "a" * 64)
        self.assertEqual(row["provenance"]["binary_drift"]["run_sha256"], "b" * 64)

    def test_legacy_run_falls_back_to_arm_fingerprint(self):
        row, _, evidence_root = self.collect()
        fingerprint = collect_e0.read_binary_fingerprint(
            evidence_root / row["run_id"], evidence_root
        )
        self.assertEqual(fingerprint["source"], "arm_legacy")
        self.assertEqual(fingerprint["sha256"], "a" * 64)
        self.assertEqual(fingerprint["version"], "qidi old (ac616221) [alpha]")
        self.assertFalse(fingerprint["drift"])
        self.assertEqual(row["binary_sha256"], "a" * 64)
        self.assertNotEqual(row["block_reason"], "binary_drift")

    def test_matching_per_run_fingerprint_is_not_drift(self):
        row, _, _ = self.collect(
            per_run_hash="a" * 64,
            per_run_version="qidi old (ac616221) [alpha]",
        )
        self.assertEqual(row["binary_sha256"], "a" * 64)
        self.assertNotEqual(row["block_reason"], "binary_drift")
        self.assertNotIn("binary_drift", row["provenance"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
