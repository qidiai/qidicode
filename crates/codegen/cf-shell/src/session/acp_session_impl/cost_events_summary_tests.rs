use super::*;

use super::super::{
    RawMeasurementSource, ToolResultMeasurement, ToolStageEvidence, denial_code_for_tool_loop,
    emit_sampler_detail,
};
use crate::session::ToolLoop;
use cf_chat_state::usage::{UsageLedger, UsageTotals};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

fn sample_usage(
    prompt_tokens: u32,
    completion_tokens: u32,
    total_tokens: u32,
    cached_prompt_tokens: u32,
) -> TokenUsage {
    TokenUsage {
        prompt_tokens,
        completion_tokens,
        total_tokens,
        reasoning_tokens: 0,
        cached_prompt_tokens,
    }
}

#[test]
fn counts_rates_and_histograms_track_every_recorded_family() {
    let agg = SessionCostAggregator::new();
    let usage = sample_usage(100, 10, 999, 40);

    // One usage-bearing and one usage-less sampler detail share round r1; the
    // interaction-round histogram must de-duplicate the round id rather than
    // count sampler details.
    agg.record_sampler_detail(Some("round:r1"), CostOutcome::Ok, Some(&usage), 1);
    agg.record_sampler_detail(Some("round:r1"), CostOutcome::Ok, None, 2);

    // Attempts and TTFB are independent of tool outcomes, so keep them in the
    // same synthetic session to prove the aggregator families do not collide.
    agg.record_sampler_metrics(2, Some(100), Some(200), 3);

    // A third explicit round arrives from a proposed tool stage, which is what
    // makes interaction_rounds == 2 for this fixture.
    agg.record_tool_stage(ToolStage::Proposed, CostOutcome::Ok, None, None, 4);
    agg.record_tool_stage(
        ToolStage::Proposed,
        CostOutcome::Ok,
        None,
        Some("round:r2"),
        5,
    );
    agg.record_tool_stage(ToolStage::Proposed, CostOutcome::Ok, None, None, 6);
    agg.record_tool_stage(
        ToolStage::Denied,
        CostOutcome::Error,
        Some("permission_denied"),
        None,
        7,
    );

    // Success rate is derived only from completed-stage events: one Ok and one
    // Error completed event must yield 0.5, while proposed/denied do not move
    // the denominator.
    agg.record_tool_stage(ToolStage::Completed, CostOutcome::Ok, None, None, 8);
    agg.record_tool_stage(ToolStage::Completed, CostOutcome::Error, None, None, 9);
    // Phase 0 ledger: one bash dispatch with a raw measurement (9000 raw,
    // 4000 model-visible → 5000 saved), one unmeasured read_file, plus a
    // final (post-bridge) record and two duration samples.
    agg.record_tool_result_measurement(
        &ToolResultMeasurement {
            raw_bytes: Some(9000),
            raw_measurement_source: RawMeasurementSource::ToolOutputTotalBytes,
            model_visible_bytes: 4000,
            model_visible_tokens: 1200,
            terminal_capture: None,
            stage_evidence: ToolStageEvidence::default(),
        },
        16,
    );
    agg.record_tool_result_measurement(
        &ToolResultMeasurement {
            raw_bytes: None,
            raw_measurement_source: RawMeasurementSource::Unavailable,
            model_visible_bytes: 100,
            model_visible_tokens: 30,
            terminal_capture: None,
            stage_evidence: ToolStageEvidence::default(),
        },
        17,
    );
    agg.record_tool_result_final(4200, 1300, 18);
    agg.record_tool_duration(300, 19);
    agg.record_tool_duration(600, 20);
    agg.record_progress(ProgressKind::VerificationPassed, 10);
    agg.record_progress(ProgressKind::ArtifactWrite, 11);

    // Compaction is counted even when the estimate is unavailable, but the
    // estimate itself only exists for the Some(1234) event.
    agg.record_compaction(Some(1234), 12);
    agg.record_compaction(None, 13);
    agg.record_rework(14);
    agg.record_rework(15);

    let summary = agg.summary(0);

    assert_eq!(summary.interaction_rounds, 2);
    assert_eq!(summary.tool_calls_proposed, 3);
    assert_eq!(summary.tool_calls_denied, 1);
    assert_eq!(summary.tool_calls_completed, 2);
    assert_eq!(summary.tool_success_rate, 0.5);

    let mut expected_denials = BTreeMap::new();
    expected_denials.insert("permission_denied".to_string(), 1);
    assert_eq!(summary.denial_codes, expected_denials);

    assert_eq!(summary.token_usage.provider_input_tokens, 100);
    assert_eq!(summary.token_usage.provider_output_tokens, 10);
    assert_eq!(summary.token_usage.provider_cached_input_tokens, 40);
    assert_eq!(summary.token_usage.provider_wire_total_tokens, 999);
    assert_eq!(summary.token_usage.estimated_compaction_tokens, 1234);
    assert_eq!(summary.token_usage.usage_source, "provider");

    assert_eq!(summary.inference.attempts_total, 2);
    assert_eq!(summary.inference.ttfb_ms_max, 100);
    assert_eq!(summary.inference.ttlb_ms_max, 200);

    assert_eq!(summary.tool_result.raw_bytes, 9000);
    assert_eq!(summary.tool_result.raw_measured_count, 1);
    assert_eq!(summary.tool_result.model_visible_bytes, 4100);
    assert_eq!(summary.tool_result.model_visible_tokens, 1230);
    assert_eq!(summary.tool_result.saved_bytes, 5000);
    assert_eq!(summary.tool_result.final_model_visible_bytes, 4200);
    assert_eq!(summary.tool_result.final_model_visible_tokens, 1300);
    assert_eq!(summary.tool_duration.total_ms, 900);
    assert_eq!(summary.tool_duration.max_ms, 600);
    assert_eq!(summary.tool_duration.p50_ms, 300);

    assert_eq!(summary.rework_count, 2);
    assert_eq!(summary.compaction_count, 2);
    assert_eq!(summary.verified_progress.verification_passed, 1);
    assert_eq!(summary.verified_progress.artifact_write, 1);
    assert_eq!(summary.verified_progress.novel_receipt, 0);
    assert!(!summary.includes_subagents);

    // Every record call consumed an explicit sequence, so min/max are the
    // literal first and last values rather than a wall-clock accident.
    assert_eq!(summary.sequence_min, 1);
    assert_eq!(summary.sequence_max, 20);
}

#[test]
fn empty_session_reports_zeroes_and_usage_source_none() {
    let summary = SessionCostAggregator::new().summary(0);

    assert_eq!(summary.interaction_rounds, 0);
    assert_eq!(summary.tool_calls_proposed, 0);
    assert_eq!(summary.tool_calls_denied, 0);
    assert_eq!(summary.tool_calls_completed, 0);
    assert_eq!(summary.tool_success_rate, 0.0);
    assert!(summary.tool_success_rate.is_finite());
    assert!(summary.denial_codes.is_empty());

    assert!(!summary.token_usage.provider_usage_present);
    assert_eq!(summary.token_usage.provider_input_tokens, 0);
    assert_eq!(summary.token_usage.provider_output_tokens, 0);
    assert_eq!(summary.token_usage.provider_cached_input_tokens, 0);
    assert_eq!(summary.token_usage.provider_wire_total_tokens, 0);
    assert_eq!(summary.token_usage.estimated_compaction_tokens, 0);
    assert_eq!(summary.token_usage.usage_source, "none");

    assert_eq!(summary.inference.attempts_total, 0);
    assert_eq!(summary.inference.ttfb_ms_p50, 0);
    assert_eq!(summary.inference.ttfb_ms_max, 0);

    assert_eq!(summary.rework_count, 0);
    assert_eq!(summary.compaction_count, 0);
    assert_eq!(summary.verified_progress.verification_passed, 0);
    assert_eq!(summary.verified_progress.artifact_write, 0);
    assert_eq!(summary.verified_progress.novel_receipt, 0);
    assert_eq!(summary.sequence_min, 0);
    assert_eq!(summary.sequence_max, 0);
    assert!(!summary.includes_subagents);

    chrono::DateTime::parse_from_rfc3339(&summary.generated_at)
        .expect("generated_at must be a valid RFC3339 timestamp");
}

#[test]
fn usage_source_estimate_never_mixes_into_provider_totals() {
    let agg = SessionCostAggregator::new();
    agg.record_compaction(Some(500), 1);

    let estimated = agg.summary(777);
    assert_eq!(estimated.token_usage.usage_source, "estimate");
    assert_eq!(estimated.token_usage.estimated_compaction_tokens, 500);
    assert!(!estimated.token_usage.provider_usage_present);
    assert_eq!(estimated.token_usage.provider_input_tokens, 0);
    assert_eq!(estimated.token_usage.provider_output_tokens, 0);
    assert_eq!(estimated.token_usage.provider_cached_input_tokens, 0);
    assert_eq!(estimated.token_usage.provider_wire_total_tokens, 0);
    assert_eq!(estimated.token_usage.ledger_input_plus_output_tokens, 777);

    let usage = sample_usage(7, 3, 50, 0);
    agg.record_sampler_detail(None, CostOutcome::Ok, Some(&usage), 2);
    let provider = agg.summary(0);

    // The provider caliber is now present, but the earlier estimate remains a
    // separate number; folding it in would double-count compaction as input.
    assert_eq!(provider.token_usage.usage_source, "provider");
    assert_eq!(provider.token_usage.provider_input_tokens, 7);
    assert_eq!(provider.token_usage.provider_output_tokens, 3);
    assert_eq!(provider.token_usage.provider_wire_total_tokens, 50);
    assert_eq!(provider.token_usage.estimated_compaction_tokens, 500);
}

#[test]
fn tool_success_rate_denominator_is_completed_stage_events() {
    let agg = SessionCostAggregator::new();

    for seq in 1..=5 {
        agg.record_tool_stage(ToolStage::Proposed, CostOutcome::Ok, None, None, seq);
    }
    for seq in 6..=9 {
        agg.record_tool_stage(
            ToolStage::Denied,
            CostOutcome::Error,
            Some("policy"),
            None,
            seq,
        );
    }

    // The denominator is stage events that reached Completed, not the sum of
    // proposed/denied/completed calls.
    agg.record_tool_stage(ToolStage::Completed, CostOutcome::Ok, None, None, 10);
    agg.record_tool_stage(ToolStage::Completed, CostOutcome::Error, None, None, 11);
    agg.record_tool_stage(ToolStage::Completed, CostOutcome::Error, None, None, 12);

    let summary = agg.summary(0);
    assert_eq!(summary.tool_calls_completed, 3);
    assert!(
        (summary.tool_success_rate - (1.0 / 3.0)).abs() < 1e-12,
        "success rate should be completed Ok events over completed events, got {}",
        summary.tool_success_rate
    );

    let empty = SessionCostAggregator::new().summary(0);
    assert_eq!(empty.tool_success_rate, 0.0);
    assert!(empty.tool_success_rate.is_finite());
}

#[test]
fn ttfb_p50_is_nearest_rank_and_attempts_sum() {
    let agg = SessionCostAggregator::new();
    agg.record_sampler_metrics(1, Some(300), Some(500), 1);
    agg.record_sampler_metrics(1, Some(100), Some(200), 2);
    agg.record_sampler_metrics(1, Some(200), Some(300), 3);

    let summary = agg.summary(0);
    assert_eq!(summary.inference.attempts_total, 3);
    assert_eq!(summary.inference.ttfb_ms_max, 300);
    assert_eq!(summary.inference.ttfb_ms_p50, 200);
    assert_eq!(summary.inference.ttlb_ms_max, 500);
    assert_eq!(summary.inference.ttlb_ms_p50, 300);

    let no_samples = SessionCostAggregator::new().summary(0);
    assert_eq!(no_samples.inference.ttfb_ms_p50, 0);
}

#[test]
fn poisoned_lock_fails_open_without_panicking() {
    let agg = Arc::new(SessionCostAggregator::new());
    let poisoner = Arc::clone(&agg);

    let handle = std::thread::spawn(move || {
        let _guard = poisoner
            .inner
            .lock()
            .expect("fresh aggregator lock should not be poisoned");
        panic!("poison the aggregator mutex for fail-open coverage");
    });
    assert!(
        handle.join().is_err(),
        "the poisoner must unwind while holding the guard"
    );
    assert!(agg.inner.is_poisoned());

    // Every writer must treat a poisoned lock as a dropped telemetry sample;
    // observability must never take down the session loop.
    agg.record_sampler_detail(None, CostOutcome::Ok, None, 1);
    agg.record_sampler_metrics(1, Some(1), Some(1), 2);
    agg.record_tool_stage(ToolStage::Proposed, CostOutcome::Ok, None, None, 3);
    agg.record_progress(ProgressKind::ArtifactWrite, 4);
    agg.record_compaction(Some(1), 5);
    agg.record_rework(6);

    let summary = agg.summary(0);
    assert_eq!(summary.interaction_rounds, 0);
    assert_eq!(summary.tool_calls_proposed, 0);
    assert_eq!(summary.tool_calls_denied, 0);
    assert_eq!(summary.tool_calls_completed, 0);
    assert_eq!(summary.token_usage.provider_input_tokens, 0);
    assert_eq!(summary.token_usage.provider_output_tokens, 0);
    assert_eq!(summary.token_usage.provider_wire_total_tokens, 0);
    assert_eq!(summary.token_usage.usage_source, "none");
    assert_eq!(summary.inference.attempts_total, 0);
    assert_eq!(summary.rework_count, 0);
    assert_eq!(summary.compaction_count, 0);
    assert_eq!(summary.verified_progress.verification_passed, 0);
    assert_eq!(summary.verified_progress.artifact_write, 0);
    assert_eq!(summary.verified_progress.novel_receipt, 0);
    assert_eq!(summary.sequence_min, 0);
    assert_eq!(summary.sequence_max, 0);
}

#[test]
fn ledger_reconciliation_matches_provider_totals_without_subagents() {
    let mut ledger = UsageLedger::default();
    let agg = SessionCostAggregator::new();
    let usage = sample_usage(100, 10, 999, 40);

    for seq in 1..=3 {
        ledger.record_main_loop_call("model-x", &usage, None, None);
        agg.record_sampler_detail(None, CostOutcome::Ok, Some(&usage), seq);
    }

    let ledger_total = ledger.totals.total_tokens();
    assert_eq!(ledger_total, 330);

    let summary = agg.summary(ledger_total);

    // The ledger and provider summary must agree on the input+output caliber;
    // the wire total is intentionally a different, provider-reported number.
    assert_eq!(
        summary.token_usage.provider_input_tokens + summary.token_usage.provider_output_tokens,
        ledger_total
    );
    assert_eq!(summary.token_usage.provider_wire_total_tokens, 2997);
    assert!(!ledger.incomplete);
}

#[test]
fn ledger_reconciliation_reports_divergence_when_sampler_detail_is_skipped() {
    let mut ledger = UsageLedger::default();
    let agg = SessionCostAggregator::new();
    let usage = sample_usage(100, 10, 999, 40);

    // Production path, driven through the real emitter: `record_response_token_usage`
    // always books the ledger, while `emit_sampler_detail` skips the detail
    // event *and* the aggregator feed when `task_id` is unavailable. Going
    // through `emit_sampler_detail` with `task_id = None` (instead of merely
    // never calling the aggregator) pins the divergence to that production
    // gate: feeding the aggregator before the gate would fail this test.
    ledger.record_main_loop_call("model-x", &usage, None, None);
    emit_sampler_detail(
        "s",
        None,
        "r",
        CostOutcome::Ok,
        Some(&usage),
        None,
        None,
        &agg,
    );
    let ledger_total = ledger.totals.total_tokens();
    assert_eq!(ledger_total, 110);

    let summary = agg.summary(ledger_total);
    assert_eq!(
        summary.token_usage.provider_input_tokens + summary.token_usage.provider_output_tokens,
        0
    );
    assert!(!summary.token_usage.provider_usage_present);
    // The skipped emit must leave no trace at all: no sequence, no round.
    assert_eq!(summary.sequence_min, 0);
    assert_eq!(summary.sequence_max, 0);
    assert_eq!(summary.interaction_rounds, 0);
    assert_eq!(summary.token_usage.ledger_input_plus_output_tokens, 110);
    assert!(
        summary.token_usage.ledger_input_plus_output_tokens
            > summary.token_usage.provider_input_tokens
                + summary.token_usage.provider_output_tokens,
        "a skipped sampler detail must not be hidden by forcing the two calibers equal"
    );
}

#[test]
fn subagent_usage_stays_in_the_ledger_and_summary_excludes_subagents() {
    let agg = SessionCostAggregator::new();
    let mut ledger = UsageLedger::default();

    ledger.record_subagent(
        &[(
            "child-model".to_string(),
            UsageTotals {
                input_tokens: 5,
                output_tokens: 7,
                ..Default::default()
            },
        )],
        false,
    );

    assert_eq!(ledger.totals.total_tokens(), 12);

    let summary = agg.summary(12);
    assert_eq!(summary.token_usage.provider_input_tokens, 0);
    assert!(!summary.includes_subagents);
    assert_eq!(summary.token_usage.usage_source, "none");

    // The caller injects the ledger total; the summary must not silently add
    // subagent usage into its provider-caliber fields.
    assert_eq!(summary.token_usage.ledger_input_plus_output_tokens, 12);
}

#[test]
fn summary_event_ctx_is_the_single_source_for_queries() {
    let agg = SessionCostAggregator::new();
    let usage = sample_usage(100, 10, 999, 40);
    agg.record_sampler_detail(Some("round:r1"), CostOutcome::Ok, Some(&usage), 1);
    agg.record_tool_stage(ToolStage::Completed, CostOutcome::Ok, None, None, 2);

    let summary = agg.summary(110);
    let ctx = summary_event("sess-1", Some("task-9"), &summary, 42)
        .expect("a non-blank session with a positive sequence must produce an event");

    // The event payload is the query response: every serialized summary field
    // must be byte-for-byte the same value in the event context.
    let summary_json = serde_json::to_value(&summary)
        .expect("SessionCostSummary should serialize into a JSON object");
    let summary_obj = summary_json
        .as_object()
        .expect("SessionCostSummary should serialize into a JSON object");
    for (key, value) in summary_obj {
        assert_eq!(
            ctx.get(key.as_str()),
            Some(value),
            "event ctx is missing or changed summary field {key}"
        );
    }

    assert_eq!(ctx["event"], serde_json::json!(SUMMARY_EVENT));
    assert_eq!(ctx["schema_version"], serde_json::json!(1));
    assert_eq!(ctx["event_id"], serde_json::json!("summary:sess-1:42"));
    assert_eq!(ctx["session_id"], serde_json::json!("sess-1"));
    assert_eq!(ctx["task_id"], serde_json::json!("task-9"));
    assert_eq!(ctx["sequence"], serde_json::json!(42));
    assert_eq!(ctx["phase"], serde_json::json!("system"));
    assert_eq!(ctx["outcome"], serde_json::json!("ok"));
    assert!(ctx.get("interaction_round_id").is_none());
    assert_eq!(
        ctx["generated_at"],
        serde_json::Value::String(summary.generated_at.clone())
    );
}

#[test]
fn summary_event_falls_back_to_session_task_placeholder_and_rejects_blank_session() {
    let summary = SessionCostAggregator::new().summary(0);

    assert!(summary_event("", None, &summary, 1).is_none());

    let ctx = summary_event("sess-2", None, &summary, 1)
        .expect("a valid session id should produce an event even without a task id");
    assert_eq!(ctx["task_id"], serde_json::json!("session:sess-2"));

    // Sequence zero is the unset sentinel; emitting it would lose the ordering
    // invariant used by downstream log consumers.
    assert!(summary_event("sess-2", None, &summary, 0).is_none());
}

#[test]
fn summary_event_key_set_is_closed() {
    let summary = SessionCostAggregator::new().summary(0);
    let ctx = summary_event("sess-3", Some("task-3"), &summary, 7)
        .expect("valid session, task, and sequence must produce an event");

    let actual: BTreeSet<String> = ctx
        .as_object()
        .expect("summary event ctx should be a JSON object")
        .keys()
        .cloned()
        .collect();

    let expected: BTreeSet<String> = [
        "event",
        "schema_version",
        "event_id",
        "session_id",
        "task_id",
        "sequence",
        "phase",
        "outcome",
        "interaction_rounds",
        "tool_calls_proposed",
        "tool_calls_denied",
        "tool_calls_completed",
        "tool_success_rate",
        "tool_result",
        "tool_duration",
        "denial_codes",
        "token_usage",
        "inference",
        "rework_count",
        "compaction_count",
        "verified_progress",
        "sequence_min",
        "sequence_max",
        "includes_subagents",
        "generated_at",
    ]
    .into_iter()
    .map(|key| key.to_string())
    .collect();

    assert_eq!(actual, expected);

    // Scan only string leaves: structural names such as `novel_receipt` are
    // schema, while these canaries represent captured content that must never
    // appear in the event payload.
    fn contains_canary(value: &serde_json::Value, canary: &str) -> bool {
        match value {
            serde_json::Value::String(text) => text.contains(canary),
            serde_json::Value::Array(items) => {
                items.iter().any(|item| contains_canary(item, canary))
            }
            serde_json::Value::Object(map) => {
                map.keys()
                    .any(|key| key != "novel_receipt" && key.contains(canary))
                    || map.values().any(|item| contains_canary(item, canary))
            }
            _ => false,
        }
    }

    // Positive controls: the scanner must actually fire on every canary class
    // it is trusted to rule out below — a key that *is* the canary, a value
    // that *is* the canary, and a value that merely *contains* the canary
    // under the exempted schema key. Without these, the negative assertions
    // would also pass against a scanner that always returns `false`.
    assert!(
        contains_canary(&serde_json::json!({"rm -rf": 1}), "rm -rf"),
        "scanner must fire on a canary object key"
    );
    assert!(
        contains_canary(&serde_json::json!({"x": "cargo test"}), "cargo test"),
        "scanner must fire on a canary object value"
    );
    assert!(
        contains_canary(
            &serde_json::json!({"novel_receipt": "receipt text"}),
            "receipt"
        ),
        "the `novel_receipt` key exemption must not skip the value under it"
    );

    for canary in ["rm -rf", "/etc/passwd", "receipt", "cargo test"] {
        assert!(
            !contains_canary(&ctx, canary),
            "summary event leaked canary string {canary}"
        );
    }
    // Provider keys: `sk-` counts only at a token start — a substring match
    // would fire on legitimate ids such as `task-<id>`.
    fn leaks_provider_key(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::String(text) => text.match_indices("sk-").any(|(index, _)| {
                index == 0
                    || !text[..index]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric())
            }),
            serde_json::Value::Array(items) => items.iter().any(leaks_provider_key),
            serde_json::Value::Object(map) => {
                map.keys()
                    .any(|key| leaks_provider_key(&Value::String(key.to_string())))
                    || map.values().any(|item| leaks_provider_key(item))
            }
            _ => false,
        }
    }
    assert!(
        !leaks_provider_key(&ctx),
        "summary event leaked a provider key shape"
    );
}

#[test]
fn denial_codes_reject_free_form_reason_text() {
    let agg = SessionCostAggregator::new();

    // A swapped `&str` argument at the emit site must not be able to widen
    // the summary key set: only the closed denial vocabulary is recorded.
    agg.record_tool_stage(
        ToolStage::Denied,
        CostOutcome::Error,
        Some("rm -rf /"),
        Some("round:canary"),
        1,
    );
    agg.record_tool_stage(
        ToolStage::Denied,
        CostOutcome::Error,
        Some("permission_denied"),
        Some("round:canary"),
        2,
    );

    let summary = agg.summary(0);
    assert_eq!(
        summary.denial_codes.keys().collect::<Vec<_>>(),
        vec!["permission_denied"],
        "free-form denial text must not become a summary key"
    );

    let ctx = summary_event("sess-canary", Some("task-canary"), &summary, 3)
        .expect("valid attribution must produce an event");
    for canary in ["rm -rf /", "/etc/passwd", "sk-live-abcdef"] {
        assert!(
            !format!("{ctx:?}").contains(canary),
            "summary event leaked denial canary {canary}"
        );
    }
}

#[test]
fn denial_code_vocabulary_is_closed_over_every_production_emitter() {
    // Every `ToolLoop` variant the prepare phase can produce, mapped through
    // the production function rather than a hand-copied table.
    let tool_loops = [
        ToolLoop::Continue,
        ToolLoop::NonExistingTool,
        ToolLoop::ToolParsingError,
        ToolLoop::PermissionReject {
            tool_name: "rm -rf".to_string(),
            reason: "user clicked No".to_string(),
        },
        ToolLoop::Cancelled,
        ToolLoop::FollowupMessage("do this instead".to_string()),
        ToolLoop::HookDenied {
            hook_name: "pre_tool_use".to_string(),
        },
    ];

    let mut produced: BTreeSet<&'static str> = BTreeSet::new();
    for tool_loop in &tool_loops {
        let (code, _outcome) = denial_code_for_tool_loop(tool_loop);
        assert!(
            CLOSED_DENIAL_CODES.contains(&code),
            "`denial_code_for_tool_loop({tool_loop:?})` returned {code:?}, \
             which is outside CLOSED_DENIAL_CODES"
        );
        produced.insert(code);
    }

    // The two codes that are not `ToolLoop` variants are passed as literals at
    // their emit sites (`acp_session_impl/tool_calls.rs`: batch skip and
    // prepare failure). Keep these literals identical to the call sites.
    for literal in ["prepare_error", "batch_cancelled"] {
        assert!(
            CLOSED_DENIAL_CODES.contains(&literal),
            "literal emit-site denial code {literal:?} is outside CLOSED_DENIAL_CODES"
        );
        produced.insert(literal);
    }

    // Closed in both directions: no emitter produces a code outside the
    // vocabulary, and no vocabulary entry is unreachable from every emitter
    // (a stale entry would widen the summary key set for nothing).
    let closed: BTreeSet<&str> = CLOSED_DENIAL_CODES.iter().copied().collect();
    assert_eq!(
        produced, closed,
        "CLOSED_DENIAL_CODES must equal the set of codes production actually emits"
    );
}
