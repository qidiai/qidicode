//! Event envelope for the `cf-log` evidence schema.
//!
//! [`LogEvent`] is the on-disk contract shared by the shell, pager and desktop
//! writers (L1) and by the read-only query/validation layer implemented here.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Schema version understood by this crate.
///
/// Writers must emit this version and readers reject anything else.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// Closed vocabulary of event names projected into the v1 evidence schema.
///
/// Adding a name is a contract change: older readers reject unknown names, so
/// additions must be coordinated with the schema/version rather than silently
/// broadening this list.
pub const KNOWN_EVENT_NAMES: &[&str] = &[
    COST_DETAIL_EVENT,
    SAMPLER_METRICS_EVENT,
    PROGRESS_EVENT,
    COST_SUMMARY_EVENT,
];

/// Sampler/tool/compaction cost-detail projection event.
pub const COST_DETAIL_EVENT: &str = "harness.task.cost.detail";
/// Aggregate sampler-attempt metrics projection event.
pub const SAMPLER_METRICS_EVENT: &str = "harness.task.cost.sampler_metrics";
/// Verified round-progress projection event.
pub const PROGRESS_EVENT: &str = "harness.task.progress";
/// Session-level cost summary projection event (`phase="system"`), emitted
/// only when `/usage session` queries the actor's in-memory aggregator.
pub const COST_SUMMARY_EVENT: &str = "harness.task.cost.summary";

/// Severity of a log event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

/// Process family that produced the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSource {
    Shell,
    Pager,
    Desktop,
    Other,
}

/// Execution phase the event belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogPhase {
    Sampler,
    Tool,
    Retry,
    Fallback,
    Compaction,
    System,
    Progress,
}

/// Terminal outcome of the phase the event belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogOutcome {
    Ok,
    Error,
    Cancelled,
    Timeout,
}

/// A single structured evidence record.
///
/// Unknown top-level fields are preserved verbatim in [`LogEvent::extra`]
/// (exposed through [`LogEvent::unknown_values`]); they are never silently
/// dropped by deserialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEvent {
    /// Must equal [`CURRENT_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Unique id of this event within `(session_id, task_id)`.
    pub event_id: String,
    /// RFC3339 timestamp.
    pub ts: String,
    pub level: LogLevel,
    pub source: LogSource,
    pub pid: u32,
    /// Identifies the OS boot, so events from different boots can be separated.
    pub boot_id: String,
    pub binary_version: String,
    pub session_id: String,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_request_id: Option<String>,
    /// Interaction round this event belongs to.
    ///
    /// Required (non-blank) for `sampler`, `tool`, `retry`, `fallback` and
    /// `progress` phases; optional for `compaction` and `system`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_round_id: Option<String>,
    /// Monotonic per-process sequence number; must be greater than zero.
    pub sequence: u64,
    /// Closed-vocabulary dotted event name; see [`KNOWN_EVENT_NAMES`].
    pub event: String,
    pub phase: LogPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<LogOutcome>,
    /// Structured payload. Must be a JSON object; see [`LogEvent::validate`].
    pub ctx: Value,
    /// Unknown top-level fields, preserved for forward compatibility.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl LogEvent {
    /// Unknown top-level fields captured by `#[serde(flatten)]`.
    ///
    /// These are kept verbatim instead of being discarded so that newer writers
    /// can add fields without losing information.
    pub fn unknown_values(&self) -> &Map<String, Value> {
        &self.extra
    }
}

/// Names owned by the [`LogEvent`] envelope.
///
/// A reserved name must never appear inside [`LogEvent::extra`]; validation
/// reports [`crate::ValidationIssueKind::ReservedField`] as an error for any
/// collision. Unknown non-reserved fields are preserved as warnings.
pub const RESERVED_FIELDS: &[&str] = &[
    "schema_version",
    "event_id",
    "ts",
    "level",
    "source",
    "pid",
    "boot_id",
    "binary_version",
    "session_id",
    "task_id",
    "request_id",
    "tool_call_id",
    "observation_id",
    "parent_request_id",
    "interaction_round_id",
    "sequence",
    "event",
    "phase",
    "outcome",
    "ctx",
];
