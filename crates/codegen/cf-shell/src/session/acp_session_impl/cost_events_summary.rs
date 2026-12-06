//! Per-actor cost aggregation for a single ACP session actor.
//!
//! # Why this lives on the actor and not in a table
//!
//! A subagent runs as its own ACP actor but *shares the `session_id`* of the
//! parent session. A process-global registry keyed by `session_id` would
//! therefore merge child events into the parent bucket — and interleave two
//! actors writing the same mutex, making the numbers neither the parent's nor
//! the child's. So one `SessionCostAggregator` is owned by one `SessionActor`
//! and is fed synchronously by the same `cost_events` emitters that produce the
//! unified-log lines. Nothing here parses logs and nothing is global.
//!
//! # Token calibers are never mixed
//!
//! Provider wire usage (what the API reported) and local estimates (what the
//! compactor guessed) answer different questions and must not be summed into
//! one "total". They are reported in separate fields with an explicit
//! `usage_source`, and the ledger reconciliation figure is injected by the
//! caller at `summary()` time because it comes from a different subsystem.
//!
//! # Fail-open locking
//!
//! Aggregated cost is diagnostic telemetry; it may never block or abort a
//! conversational turn. Every entry point treats a poisoned mutex as "no data".

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard};

use cf_sampling_types::conversation::TokenUsage;
use serde::Serialize;
use serde_json::Value;

use super::CostOutcome;
use super::cost_events_progress::ProgressKind;
use super::cost_events_tool::ToolStage;

/// Closed denial-code vocabulary. The tool layer already maps every denial
/// onto one of these constants; the aggregator re-checks the set so a
/// mistakenly swapped `&str` argument can never turn a free-form reason into
/// a summary key (and from there into the unified log).
const CLOSED_DENIAL_CODES: [&str; 8] = [
    "permission_denied",
    "hook_denied",
    "cancelled",
    "followup",
    "invalid_tool",
    "parse_error",
    "prepare_error",
    "batch_cancelled",
];

/// Unified-log event name for the emitted summary. Kept here (rather than in the
/// parent) because the emit helpers below are its only producers; consumers key
/// off `event` in ctx, so the string and the ctx field must be built together.
pub(crate) const SUMMARY_EVENT: &str = "harness.task.cost.summary";

/// Upper bound on retained time-to-first-token samples.
///
/// TTFB samples arrive once per inference attempt and a long-lived actor can
/// serve hundreds of thousands of attempts; an unbounded buffer would be a slow
/// leak. 8192 samples is far more than the p50/max fields need to stay stable
/// while costing only 64 KiB. At capacity the oldest sample is evicted, i.e. the
/// p50 is a rolling window over recent attempts, not an all-time median. The
/// max is tracked as a monotone running value so eviction never makes a
/// reported peak regress.
pub(super) const TTFB_SAMPLE_CAP: usize = 8192;

/// Provider-vs-estimate token accounting, dual caliber by construction.
///
/// `provider_*` fields are summed only over sampler details that actually
/// carried provider usage; `estimated_compaction_tokens` is summed only over
/// compaction events. They are deliberately not reconciled here — that is the
/// `UsageLedger`'s job, and its answer arrives via
/// `ledger_input_plus_output_tokens`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct TokenUsageSummary {
    /// True once any sampler detail carried provider usage; gates whether the
    /// provider numbers below are measurements or just zero-initialised.
    pub provider_usage_present: bool,
    /// Sum of provider `prompt_tokens` over usage-bearing sampler details.
    pub provider_input_tokens: u64,
    /// Sum of provider `completion_tokens` over usage-bearing sampler details.
    pub provider_output_tokens: u64,
    /// Sum of provider `cached_prompt_tokens`; a subset of the input side, shown
    /// separately because cache hits are billed differently.
    pub provider_cached_input_tokens: u64,
    /// Sum of the provider *wire* `total_tokens` values as reported. Parallel
    /// display caliber only — never a consumption conclusion, since providers
    /// disagree about what they fold into it.
    pub provider_wire_total_tokens: u64,
    /// Caller-supplied `UsageLedger` input+output reconciliation value. This is
    /// injected at `summary()` time because the aggregator never derives it.
    /// A sampler detail skipped for a missing `task_id` is not recorded here,
    /// so this value can legitimately exceed the provider sums; the two
    /// calibers are reported side by side rather than forced equal.
    pub ledger_input_plus_output_tokens: u64,
    /// Sum of compaction-event token estimates. Strictly separate from the
    /// provider fields: mixing them would fabricate a measurement.
    pub estimated_compaction_tokens: u64,
    /// Where the numbers came from: `"provider"`, `"estimate"` or `"none"`.
    pub usage_source: String,
}

/// Inference attempt counters and TTFB/TTLB latency shape.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct InferenceSummary {
    /// Sum of sampler-metrics `attempts_total` (retries included).
    pub attempts_total: u64,
    /// Nearest-rank p50 of retained TTFB samples; 0 when none were seen.
    pub ttfb_ms_p50: u64,
    /// Peak TTFB sample; 0 when none were seen.
    pub ttfb_ms_max: u64,
    /// Nearest-rank p50 of retained TTLB (time-to-last-byte) samples; 0 when
    /// none were seen.
    pub ttlb_ms_p50: u64,
    /// Peak TTLB sample; 0 when none were seen.
    pub ttlb_ms_max: u64,
}

/// Tool dispatch duration shape (completed-stage `duration_ms`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ToolDurationSummary {
    /// Sum of completed-stage durations.
    pub total_ms: u64,
    /// Nearest-rank p50 of retained durations; 0 when none were seen.
    pub p50_ms: u64,
    /// Peak duration; 0 when none were seen.
    pub max_ms: u64,
}

/// Raw-vs-model-visible ledger for tool results (Phase 0).
///
/// `raw_bytes` sums only over dispatches that actually carried a raw
/// measurement; `raw_measured_count` is how many those were, so a reader can
/// tell an honest "no raw data" from a genuine zero. `model_visible_*` is the
/// dispatch-time caliber (the tool's own `prompt_text`); `final_model_visible_*`
/// is the authoritative caliber recorded after the bridge transformations in
/// `handle_bridge_tool_success`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ToolResultSummary {
    /// Sum of measured raw bytes; 0 when nothing was measured.
    pub raw_bytes: u64,
    /// Number of completed dispatches that carried a raw measurement.
    pub raw_measured_count: u64,
    /// Sum of dispatch-time model-visible bytes.
    pub model_visible_bytes: u64,
    /// Sum of dispatch-time model-visible token estimates.
    pub model_visible_tokens: u64,
    /// Sum of `raw.saturating_sub(model_visible)` where raw was known.
    pub saved_bytes: u64,
    /// Sum of final (post-bridge) model-visible bytes; 0 until a final record
    /// lands, which is distinct from "the bridge added nothing".
    pub final_model_visible_bytes: u64,
    /// Sum of final (post-bridge) model-visible token estimates.
    pub final_model_visible_tokens: u64,
}

/// Histogram of progress signals that are evidence of forward motion.
///
/// These are the only "the agent actually accomplished something" signals in
/// the cost report, which is why they are broken out per kind instead of being
/// collapsed into one counter.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct VerifiedProgressSummary {
    /// Verifier passes.
    pub verification_passed: u64,
    /// Artifact writes (files/diffs materialised).
    pub artifact_write: u64,
    /// Novel tool receipts (first-seen effect, not a repeat).
    pub novel_receipt: u64,
}

/// One actor's whole-session cost report.
///
/// Emitted as the ctx payload of [`SUMMARY_EVENT`] and also returned directly
/// to query responders, so it must stay self-describing and stable.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct SessionCostSummary {
    /// Distinct interaction rounds touched by any recorded event.
    pub interaction_rounds: u64,
    /// Tool *stage* events (`proposed`), never deduplicated by `tool_call_id`:
    /// one model response may emit up to three stage events per call.
    pub tool_calls_proposed: u64,
    /// Tool *stage* events (`denied`).
    pub tool_calls_denied: u64,
    /// Tool *stage* events (`completed`).
    pub tool_calls_completed: u64,
    /// `tool_completed_ok / tool_calls_completed`; 0.0 when nothing completed so
    /// the field is never NaN and never panics.
    pub tool_success_rate: f64,
    /// Histogram over denial-code strings of denied-stage events.
    pub denial_codes: BTreeMap<String, u64>,
    /// Dual-caliber token accounting.
    pub token_usage: TokenUsageSummary,
    /// Attempt and latency shape.
    pub inference: InferenceSummary,
    /// `phase="fallback"` rework records only.
    pub rework_count: u64,
    /// Compaction records.
    pub compaction_count: u64,
    /// Evidence-of-progress histogram.
    pub verified_progress: VerifiedProgressSummary,
    /// Raw-vs-model-visible tool-result ledger (Phase 0).
    pub tool_result: ToolResultSummary,
    /// Tool dispatch duration shape.
    pub tool_duration: ToolDurationSummary,
    /// Lowest sequence observed across all recorded events; 0 when none.
    pub sequence_min: u64,
    /// Highest sequence observed across all recorded events; 0 when none.
    pub sequence_max: u64,
    /// Always false: subagents own their own aggregator, so this summary covers
    /// exactly one actor and never rolls children up.
    pub includes_subagents: bool,
    /// RFC3339 UTC generation time. The unified-log envelope supplies `ts`;
    /// neither ever overwrites the other.
    pub generated_at: String,
}

/// Mutable counters behind the actor's mutex.
///
/// Everything is a monotone counter or a bounded buffer: `summary()` only reads,
/// so reading a report can never perturb subsequent reporting.
#[derive(Debug, Default)]
struct AggregateState {
    /// Distinct interaction round ids; a set because the same round is named by
    /// every event it contains.
    rounds: BTreeSet<String>,
    tool_calls_proposed: u64,
    tool_calls_denied: u64,
    tool_calls_completed: u64,
    /// Completed-stage events whose outcome was `Ok`; the success numerator.
    tool_completed_ok: u64,
    denial_codes: BTreeMap<String, u64>,
    provider_usage_present: bool,
    provider_input_tokens: u64,
    provider_output_tokens: u64,
    provider_cached_input_tokens: u64,
    provider_wire_total_tokens: u64,
    /// True once a compaction event carried an estimate (even `Some(0)`), so
    /// `usage_source` reflects that an estimate was *made*, not its magnitude.
    estimate_present: bool,
    estimated_compaction_tokens: u64,
    attempts_total: u64,
    /// Bounded rolling window; see [`TTFB_SAMPLE_CAP`].
    ttfb_samples: VecDeque<u64>,
    /// Monotone peak, tracked outside the window so eviction cannot lower it.
    ttfb_ms_max: u64,
    /// Bounded rolling window for TTLB (time-to-last-byte) samples.
    ttlb_samples: VecDeque<u64>,
    /// Monotone TTLB peak.
    ttlb_ms_max: u64,
    /// Raw-vs-model-visible ledger counters.
    tool_result_raw_bytes: u64,
    tool_result_raw_measured_count: u64,
    tool_result_model_visible_bytes: u64,
    tool_result_model_visible_tokens: u64,
    tool_result_saved_bytes: u64,
    tool_result_final_model_visible_bytes: u64,
    tool_result_final_model_visible_tokens: u64,
    /// Tool duration shape.
    tool_duration_total_ms: u64,
    tool_duration_samples: VecDeque<u64>,
    tool_duration_max_ms: u64,
    rework_count: u64,
    compaction_count: u64,
    verification_passed: u64,
    artifact_write: u64,
    novel_receipt: u64,
    /// `None` until the first record, which is how "nothing recorded" is
    /// distinguished from a genuine sequence value of 0.
    sequence_min: Option<u64>,
    sequence_max: Option<u64>,
}

/// Nearest-rank p50 over a bounded sample window (shared by TTFB / TTLB /
/// tool-duration shape). Empty window reads as 0.
fn nearest_rank_p50(samples: &VecDeque<u64>) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    let mut sorted: Vec<u64> = samples.iter().copied().collect();
    sorted.sort_unstable();
    let rank = (sorted.len() + 1) / 2;
    sorted[rank - 1]
}

impl AggregateState {
    /// Fold one emitted event's sequence into the observed range.
    fn observe_sequence(&mut self, sequence: u64) {
        self.sequence_min = Some(match self.sequence_min {
            Some(current) => current.min(sequence),
            None => sequence,
        });
        self.sequence_max = Some(match self.sequence_max {
            Some(current) => current.max(sequence),
            None => sequence,
        });
    }

    /// Nearest-rank p50 over the retained window.
    ///
    /// rank = ceil(50/100 * n) = ceil(n/2), computed with integer arithmetic so
    /// no float rounding can index outside the slice. For even `n` this picks
    /// the lower median, which is the documented nearest-rank behaviour.
    fn ttfb_p50(&self) -> u64 {
        nearest_rank_p50(&self.ttfb_samples)
    }

    fn ttlb_p50(&self) -> u64 {
        nearest_rank_p50(&self.ttlb_samples)
    }

    fn tool_duration_p50(&self) -> u64 {
        nearest_rank_p50(&self.tool_duration_samples)
    }

    /// Freeze the counters into the wire struct. `&self`: reports never mutate.
    fn to_summary(&self, ledger_input_plus_output_tokens: u64) -> SessionCostSummary {
        let tool_success_rate = if self.tool_calls_completed == 0 {
            // Explicit zero instead of 0/0 so the field can never be NaN.
            0.0
        } else {
            self.tool_completed_ok as f64 / self.tool_calls_completed as f64
        };

        let usage_source = if self.provider_usage_present {
            "provider"
        } else if self.estimate_present {
            "estimate"
        } else {
            "none"
        };

        SessionCostSummary {
            interaction_rounds: self.rounds.len() as u64,
            tool_calls_proposed: self.tool_calls_proposed,
            tool_calls_denied: self.tool_calls_denied,
            tool_calls_completed: self.tool_calls_completed,
            tool_success_rate,
            denial_codes: self.denial_codes.clone(),
            token_usage: TokenUsageSummary {
                provider_usage_present: self.provider_usage_present,
                provider_input_tokens: self.provider_input_tokens,
                provider_output_tokens: self.provider_output_tokens,
                provider_cached_input_tokens: self.provider_cached_input_tokens,
                provider_wire_total_tokens: self.provider_wire_total_tokens,
                ledger_input_plus_output_tokens,
                estimated_compaction_tokens: self.estimated_compaction_tokens,
                usage_source: usage_source.to_owned(),
            },
            inference: InferenceSummary {
                attempts_total: self.attempts_total,
                ttfb_ms_p50: self.ttfb_p50(),
                ttfb_ms_max: self.ttfb_ms_max,
                ttlb_ms_p50: self.ttlb_p50(),
                ttlb_ms_max: self.ttlb_ms_max,
            },
            rework_count: self.rework_count,
            compaction_count: self.compaction_count,
            verified_progress: VerifiedProgressSummary {
                verification_passed: self.verification_passed,
                artifact_write: self.artifact_write,
                novel_receipt: self.novel_receipt,
            },
            tool_result: ToolResultSummary {
                raw_bytes: self.tool_result_raw_bytes,
                raw_measured_count: self.tool_result_raw_measured_count,
                model_visible_bytes: self.tool_result_model_visible_bytes,
                model_visible_tokens: self.tool_result_model_visible_tokens,
                saved_bytes: self.tool_result_saved_bytes,
                final_model_visible_bytes: self.tool_result_final_model_visible_bytes,
                final_model_visible_tokens: self.tool_result_final_model_visible_tokens,
            },
            tool_duration: ToolDurationSummary {
                total_ms: self.tool_duration_total_ms,
                p50_ms: self.tool_duration_p50(),
                max_ms: self.tool_duration_max_ms,
            },
            sequence_min: self.sequence_min.unwrap_or(0),
            sequence_max: self.sequence_max.unwrap_or(0),
            includes_subagents: false,
            generated_at: chrono::Utc::now().to_rfc3339(),
        }
    }
}

/// Per-actor cost accumulator.
///
/// Owned by exactly one `SessionActor`; see the module docs for why there is no
/// global lookup table. All record methods take `&self` and lock briefly, so the
/// emitters can call them inline without restructuring their flow.
#[derive(Debug)]
pub(crate) struct SessionCostAggregator {
    inner: Mutex<AggregateState>,
}

impl SessionCostAggregator {
    /// Create an empty accumulator for one actor. Nothing is registered anywhere.
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(AggregateState::default()),
        }
    }

    /// Lock the counters, or `None` if the mutex is poisoned.
    ///
    /// Fail-open by design: a panic that poisoned the lock happened in some
    /// other task, and cost telemetry is not worth propagating that into the
    /// caller's turn. Callers treat `None` as "no data" and carry on.
    fn state(&self) -> Option<MutexGuard<'_, AggregateState>> {
        self.inner.lock().ok()
    }

    /// Record one sampler `detail` event (provider usage + round membership).
    ///
    /// `outcome` is accepted for signature symmetry with the other recorders
    /// and because the emitters already hold it, but the summary has no
    /// per-attempt failure field, so it contributes no counter here.
    pub(crate) fn record_sampler_detail(
        &self,
        interaction_round_id: Option<&str>,
        outcome: CostOutcome,
        usage: Option<&TokenUsage>,
        sequence: u64,
    ) {
        let _ = outcome;
        let Some(mut state) = self.state() else {
            return;
        };
        if let Some(round) = interaction_round_id {
            state.rounds.insert(round.to_owned());
        }
        if let Some(usage) = usage {
            // Only usage-bearing details move the provider caliber, so
            // `provider_usage_present` is an honest "these are measurements".
            state.provider_usage_present = true;
            state.provider_input_tokens += u64::from(usage.prompt_tokens);
            state.provider_output_tokens += u64::from(usage.completion_tokens);
            state.provider_cached_input_tokens += u64::from(usage.cached_prompt_tokens);
            state.provider_wire_total_tokens += u64::from(usage.total_tokens);
        }
        state.observe_sequence(sequence);
    }

    /// Record one sampler `metrics` event (attempt count + optional TTFB and
    /// TTLB). TTLB (time-to-last-byte) rides the same bounded window as TTFB so
    /// the `/usage session` p50/max pair stays a rolling recent shape.
    pub(crate) fn record_sampler_metrics(
        &self,
        attempts_total: u32,
        time_to_first_token_ms: Option<u64>,
        time_to_last_byte_ms: Option<u64>,
        sequence: u64,
    ) {
        let Some(mut state) = self.state() else {
            return;
        };
        state.attempts_total += u64::from(attempts_total);
        if let Some(ttfb_ms) = time_to_first_token_ms {
            // Bounded rolling window: evict oldest before pushing so a runaway
            // attempt count cannot grow this buffer without limit.
            if state.ttfb_samples.len() >= TTFB_SAMPLE_CAP {
                state.ttfb_samples.pop_front();
            }
            state.ttfb_samples.push_back(ttfb_ms);
            state.ttfb_ms_max = state.ttfb_ms_max.max(ttfb_ms);
        }
        if let Some(ttlb_ms) = time_to_last_byte_ms {
            if state.ttlb_samples.len() >= TTFB_SAMPLE_CAP {
                state.ttlb_samples.pop_front();
            }
            state.ttlb_samples.push_back(ttlb_ms);
            state.ttlb_ms_max = state.ttlb_ms_max.max(ttlb_ms);
        }
        state.observe_sequence(sequence);
    }

    /// Record one tool-call stage event.
    ///
    /// Stages are counted, not deduplicated: a single tool call legitimately
    /// produces `proposed`, then `denied` or `completed`, so the three counts
    /// are event counts and intentionally do not sum to a call count.
    pub(crate) fn record_tool_stage(
        &self,
        stage: ToolStage,
        outcome: CostOutcome,
        denial_code: Option<&str>,
        interaction_round_id: Option<&str>,
        sequence: u64,
    ) {
        let Some(mut state) = self.state() else {
            return;
        };
        if let Some(round) = interaction_round_id {
            state.rounds.insert(round.to_owned());
        }
        match stage {
            ToolStage::Proposed => state.tool_calls_proposed += 1,
            ToolStage::Denied => {
                state.tool_calls_denied += 1;
                if let Some(code) = denial_code {
                    if CLOSED_DENIAL_CODES.contains(&code) {
                        *state.denial_codes.entry(code.to_owned()).or_insert(0) += 1;
                    } else {
                        // Off-vocabulary code. By construction it is not one of
                        // the constants above, so it may be free-form reason
                        // text: the value is never logged — only its length,
                        // which is enough to see the defect and correlate
                        // repeats without carrying content into the log.
                        tracing::warn!(
                            code_len = code.len(),
                            "dropping denied-stage denial code: not in the closed vocabulary"
                        );
                    }
                }
            }
            ToolStage::Completed => {
                state.tool_calls_completed += 1;
                if matches!(outcome, CostOutcome::Ok) {
                    state.tool_completed_ok += 1;
                }
            }
        }
        state.observe_sequence(sequence);
    }

    /// Record one completed dispatch's duration into the duration shape.
    ///
    /// Only completed-stage durations are counted; proposed/denied stages have
    /// no duration by construction.
    pub(crate) fn record_tool_duration(&self, duration_ms: u64, sequence: u64) {
        let Some(mut state) = self.state() else {
            return;
        };
        state.tool_duration_total_ms += duration_ms;
        if state.tool_duration_samples.len() >= TTFB_SAMPLE_CAP {
            state.tool_duration_samples.pop_front();
        }
        state.tool_duration_samples.push_back(duration_ms);
        state.tool_duration_max_ms = state.tool_duration_max_ms.max(duration_ms);
        state.observe_sequence(sequence);
    }

    /// Record one completed dispatch's raw-vs-model-visible ledger entry
    /// (dispatch-time caliber). `raw_bytes == None` means the tool class cannot
    /// produce a raw measurement; it is counted in `raw_measured_count = 0`
    /// contribution and never fabricates a raw total.
    pub(crate) fn record_tool_result_measurement(
        &self,
        measurement: &super::ToolResultMeasurement,
        sequence: u64,
    ) {
        let Some(mut state) = self.state() else {
            return;
        };
        if let Some(raw) = measurement.raw_bytes {
            state.tool_result_raw_bytes += raw;
            state.tool_result_raw_measured_count += 1;
            state.tool_result_saved_bytes += raw.saturating_sub(measurement.model_visible_bytes);
        }
        state.tool_result_model_visible_bytes += measurement.model_visible_bytes;
        state.tool_result_model_visible_tokens += measurement.model_visible_tokens;
        state.observe_sequence(sequence);
    }

    /// Record the **final** model-visible measurement after the bridge
    /// transformations in `handle_bridge_tool_success`. This is the
    /// authoritative model-visible caliber; it is recorded separately from the
    /// dispatch-time caliber so the two never double-count.
    pub(crate) fn record_tool_result_final(
        &self,
        model_visible_bytes: u64,
        model_visible_tokens: u64,
        sequence: u64,
    ) {
        let Some(mut state) = self.state() else {
            return;
        };
        state.tool_result_final_model_visible_bytes += model_visible_bytes;
        state.tool_result_final_model_visible_tokens += model_visible_tokens;
        state.observe_sequence(sequence);
    }

    /// Record one verified-progress signal.
    pub(crate) fn record_progress(&self, kind: ProgressKind, sequence: u64) {
        let Some(mut state) = self.state() else {
            return;
        };
        match kind {
            ProgressKind::VerificationPassed => state.verification_passed += 1,
            ProgressKind::ArtifactWrite => state.artifact_write += 1,
            ProgressKind::NovelReceipt => state.novel_receipt += 1,
        }
        state.observe_sequence(sequence);
    }

    /// Record one compaction event.
    ///
    /// The estimate is summed into its own field and never folded into the
    /// provider calibers: a locally guessed token count is not a measurement.
    /// `estimate_present` tracks that an estimate was offered (even a zero one)
    /// so `usage_source` can say so.
    pub(crate) fn record_compaction(&self, estimated_tokens: Option<u64>, sequence: u64) {
        let Some(mut state) = self.state() else {
            return;
        };
        state.compaction_count += 1;
        if let Some(tokens) = estimated_tokens {
            state.estimate_present = true;
            state.estimated_compaction_tokens += tokens;
        }
        state.observe_sequence(sequence);
    }

    /// Record one rework event. Only `phase="fallback"` records are fed here by
    /// the emitters; the phase filter lives at the emit site, not here.
    pub(crate) fn record_rework(&self, sequence: u64) {
        let Some(mut state) = self.state() else {
            return;
        };
        state.rework_count += 1;
        state.observe_sequence(sequence);
    }

    /// Freeze the current counters. Never mutates aggregation state.
    ///
    /// `ledger_input_plus_output_tokens` is the `UsageLedger` reconciliation
    /// value; it is passed through untouched because the aggregator deliberately
    /// does not derive or reconcile token totals itself.
    ///
    /// A poisoned lock yields an all-zero summary: reporting a real ledger
    /// figure alongside zeroed provider counters would look like a measured
    /// result, and a fail-open path must never manufacture a plausible-looking
    /// measurement.
    pub(crate) fn summary(&self, ledger_input_plus_output_tokens: u64) -> SessionCostSummary {
        match self.state() {
            Some(state) => state.to_summary(ledger_input_plus_output_tokens),
            None => AggregateState::default().to_summary(0),
        }
    }
}

impl Default for SessionCostAggregator {
    /// Same as [`SessionCostAggregator::new`]; provided so the actor struct can
    /// derive `Default` without special-casing this field.
    fn default() -> Self {
        Self::new()
    }
}

/// Build the `harness.task.cost.summary` ctx payload.
///
/// Returns `None` when `session_id` is blank or `sequence == 0`: neither can be
/// joined by a log consumer, and `next_sequence` never hands out 0, so a zero
/// sequence means the caller had nothing to report.
///
/// The ctx key set is *closed* — envelope keys plus exactly the flattened
/// `SessionCostSummary` fields, nothing else. No `interaction_round_id`: the
/// cf-log v1 contract does not require it for `phase="system"` events. Start
/// from the serialised summary so the payload can never drift from the struct.
pub(super) fn summary_event(
    session_id: &str,
    task_id: Option<&str>,
    summary: &SessionCostSummary,
    sequence: u64,
) -> Option<Value> {
    let session_id = session_id.trim();
    if session_id.is_empty() || sequence == 0 {
        return None;
    }

    let mut ctx = serde_json::to_value(summary).ok()?;
    {
        let Some(obj) = ctx.as_object_mut() else {
            // Serialising a struct always yields an object; bail rather than
            // emit a payload that violates the closed key set.
            return None;
        };

        // Keep `session:<id>` as the fallback so downstream joins always have a
        // stable task identity, even for events emitted before a task exists.
        let task_id = match task_id {
            Some(task_id) => task_id.to_owned(),
            None => format!("session:{session_id}"),
        };

        obj.insert("event".to_owned(), Value::String(SUMMARY_EVENT.to_owned()));
        obj.insert("schema_version".to_owned(), Value::from(1u32));
        obj.insert(
            "event_id".to_owned(),
            Value::String(format!("summary:{session_id}:{sequence}")),
        );
        obj.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        obj.insert("task_id".to_owned(), Value::String(task_id));
        obj.insert("sequence".to_owned(), Value::from(sequence));
        obj.insert("phase".to_owned(), Value::String("system".to_owned()));
        obj.insert("outcome".to_owned(), Value::String("ok".to_owned()));
    }

    Some(ctx)
}

/// Emit the summary once and return the exact ctx object that was emitted.
///
/// Query responders return this value verbatim, so "what the log saw" and "what
/// the API answered" are the same object. Returns `None` without emitting when
/// the event cannot be built (blank session id) or the sequence comes back 0.
pub(crate) fn emit_summary(
    session_id: &str,
    task_id: Option<&str>,
    summary: &SessionCostSummary,
) -> Option<Value> {
    let session_id = session_id.trim();
    let sequence = super::next_sequence();
    let event = summary_event(session_id, task_id, summary, sequence)?;
    // The unified-log envelope supplies `ts`; ctx keeps `generated_at`. Neither
    // overwrites the other.
    cf_telemetry::unified_log::info(SUMMARY_EVENT, Some(session_id), Some(event.clone()));
    Some(event)
}

#[cfg(test)]
#[path = "cost_events_summary_tests.rs"]
mod tests;
