//! Structured validation for [`LogEvent`].
//!
//! Validation never panics: every contract violation is reported as a
//! [`ValidationIssue`] carrying the JSON path and, when relevant, the offending
//! raw value so callers can decide how to fail.

use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;

use crate::event::{
    CURRENT_SCHEMA_VERSION, KNOWN_EVENT_NAMES, LogEvent, LogPhase, RESERVED_FIELDS,
};

/// How severe a [`ValidationIssue`] is for readers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    /// The event does not satisfy the contract; readers must reject it.
    Error,
    /// The event is readable, but something is worth flagging (unknown fields).
    Warning,
}

/// Category of a validation issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationIssueKind {
    SchemaVersion,
    EmptyField,
    InvalidSequence,
    InvalidTimestamp,
    InvalidPid,
    MissingOutcome,
    CtxNotObject,
    MissingAssociationId,
    InvalidToken,
    UnknownField,
    ReservedField,
    InvalidEventName,
}

/// A single, structured validation finding.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ValidationIssue {
    pub kind: ValidationIssueKind,
    pub severity: IssueSeverity,
    /// JSON path of the offending value, e.g. `ctx.usage.input_tokens`.
    pub path: String,
    pub message: String,
    /// Offending raw value when one exists (never silently discarded).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

impl ValidationIssue {
    fn error(
        kind: ValidationIssueKind,
        path: impl Into<String>,
        message: impl Into<String>,
        value: Option<Value>,
    ) -> Self {
        Self {
            kind,
            severity: IssueSeverity::Error,
            path: path.into(),
            message: message.into(),
            value,
        }
    }

    fn warning(
        kind: ValidationIssueKind,
        path: impl Into<String>,
        message: impl Into<String>,
        value: Option<Value>,
    ) -> Self {
        Self {
            kind,
            severity: IssueSeverity::Warning,
            path: path.into(),
            message: message.into(),
            value,
        }
    }
}

impl LogEvent {
    /// Validates the event against the v1 contract.
    ///
    /// Returns every issue found; an empty vector means the event is valid.
    /// Unknown top-level fields are reported as [`IssueSeverity::Warning`] and
    /// remain available in [`LogEvent::extra`]; names in
    /// [`RESERVED_FIELDS`] colliding with the envelope are
    /// [`IssueSeverity::Error`] instead.
    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();

        if self.schema_version != CURRENT_SCHEMA_VERSION {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::SchemaVersion,
                "schema_version",
                format!(
                    "unsupported schema_version {} (expected {CURRENT_SCHEMA_VERSION})",
                    self.schema_version
                ),
                Some(Value::from(self.schema_version)),
            ));
        }

        let required = [
            ("event_id", self.event_id.as_str()),
            ("session_id", self.session_id.as_str()),
            ("task_id", self.task_id.as_str()),
            ("event", self.event.as_str()),
            ("boot_id", self.boot_id.as_str()),
            ("binary_version", self.binary_version.as_str()),
        ];
        for (path, value) in required {
            if value.trim().is_empty() {
                issues.push(ValidationIssue::error(
                    ValidationIssueKind::EmptyField,
                    path,
                    "must not be empty",
                    Some(Value::String(value.to_owned())),
                ));
            }
        }

        if !is_valid_event_name(&self.event) {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::InvalidEventName,
                "event",
                "event must be a dotted name of at least two segments, each \
                 starting with a lowercase letter followed by lowercase \
                 letters, digits or underscores (e.g. `harness.task.progress`)",
                Some(Value::String(self.event.clone())),
            ));
        } else if !KNOWN_EVENT_NAMES.contains(&self.event.as_str()) {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::InvalidEventName,
                "event",
                format!(
                    "unknown event name `{}`; expected one of {}",
                    self.event,
                    KNOWN_EVENT_NAMES.join(", ")
                ),
                Some(Value::String(self.event.clone())),
            ));
        }

        if self.sequence == 0 {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::InvalidSequence,
                "sequence",
                "sequence must be greater than zero",
                Some(Value::from(self.sequence)),
            ));
        }

        if self.pid == 0 {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::InvalidPid,
                "pid",
                "pid must be greater than zero",
                Some(Value::from(self.pid)),
            ));
        }

        if DateTime::parse_from_rfc3339(&self.ts).is_err() {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::InvalidTimestamp,
                "ts",
                "ts must be a parseable RFC3339 timestamp",
                Some(Value::String(self.ts.clone())),
            ));
        }

        if self.phase != LogPhase::System && self.outcome.is_none() {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::MissingOutcome,
                "outcome",
                format!("phase `{}` requires an outcome", phase_name(self.phase)),
                None,
            ));
        }

        self.validate_optional_ids(&mut issues);
        self.validate_phase_association(&mut issues);
        self.validate_interaction_round(&mut issues);

        if self.ctx.is_object() {
            check_token_values(&self.ctx, "ctx", &mut issues);
        } else {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::CtxNotObject,
                "ctx",
                "ctx must be a JSON object",
                Some(self.ctx.clone()),
            ));
        }

        for (key, value) in &self.extra {
            if RESERVED_FIELDS.contains(&key.as_str()) {
                issues.push(ValidationIssue::error(
                    ValidationIssueKind::ReservedField,
                    key.clone(),
                    "reserved envelope field must not appear in `extra`",
                    Some(value.clone()),
                ));
            } else {
                issues.push(ValidationIssue::warning(
                    ValidationIssueKind::UnknownField,
                    key.clone(),
                    "unknown top-level field preserved in `extra`",
                    Some(value.clone()),
                ));
            }
        }

        issues
    }

    /// Optional association ids must not be present-but-blank.
    fn validate_optional_ids(&self, issues: &mut Vec<ValidationIssue>) {
        let optional = [
            ("request_id", self.request_id.as_deref()),
            ("tool_call_id", self.tool_call_id.as_deref()),
            ("observation_id", self.observation_id.as_deref()),
            ("parent_request_id", self.parent_request_id.as_deref()),
            ("interaction_round_id", self.interaction_round_id.as_deref()),
        ];
        for (path, value) in optional {
            match value {
                Some(id) if id.trim().is_empty() => issues.push(ValidationIssue::error(
                    ValidationIssueKind::EmptyField,
                    path,
                    "must not be blank when present",
                    Some(Value::String(id.to_owned())),
                )),
                _ => {}
            }
        }
    }

    fn validate_interaction_round(&self, issues: &mut Vec<ValidationIssue>) {
        let required = matches!(
            self.phase,
            LogPhase::Sampler
                | LogPhase::Tool
                | LogPhase::Retry
                | LogPhase::Fallback
                | LogPhase::Progress
        );
        if required && self.interaction_round_id.is_none() {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::MissingAssociationId,
                "interaction_round_id",
                format!(
                    "phase `{}` requires `interaction_round_id`",
                    phase_name(self.phase)
                ),
                None,
            ));
        }
    }

    fn validate_phase_association(&self, issues: &mut Vec<ValidationIssue>) {
        let required = match self.phase {
            LogPhase::Sampler | LogPhase::Fallback | LogPhase::Retry => {
                Some(("request_id", self.request_id.as_deref()))
            }
            LogPhase::Tool | LogPhase::Progress => {
                Some(("tool_call_id", self.tool_call_id.as_deref()))
            }
            LogPhase::Compaction => Some(("observation_id", self.observation_id.as_deref())),
            LogPhase::System => None,
        };

        let Some((field, value)) = required else {
            return;
        };
        // Present ids (including blank ones, reported above) need no further
        // phase-level check.
        if value.is_none() {
            issues.push(ValidationIssue::error(
                ValidationIssueKind::MissingAssociationId,
                field,
                format!("phase `{}` requires `{field}`", phase_name(self.phase)),
                None,
            ));
        }
    }
}

fn phase_name(phase: LogPhase) -> &'static str {
    match phase {
        LogPhase::Sampler => "sampler",
        LogPhase::Tool => "tool",
        LogPhase::Retry => "retry",
        LogPhase::Fallback => "fallback",
        LogPhase::Compaction => "compaction",
        LogPhase::System => "system",
        LogPhase::Progress => "progress",
    }
}

/// A dotted event-name shape: two or more dot-separated segments, each starting
/// with a lowercase ASCII letter followed by lowercase letters, digits or
/// underscores (e.g. `harness.task.progress`). Exact vocabulary membership is
/// checked separately against [`KNOWN_EVENT_NAMES`].
///
/// Empty names, uppercase, whitespace, a missing dot (a single segment), an
/// empty segment (`a..b`, `.a`, `a.`) and any other spelling shape are
/// rejected so the on-disk vocabulary stays closed.
fn is_valid_event_name(event: &str) -> bool {
    let mut segments = event.split('.');
    let Some(first) = segments.next() else {
        return false;
    };
    if !is_valid_event_name_segment(first) {
        return false;
    }
    let mut count = 1usize;
    for segment in segments {
        if !is_valid_event_name_segment(segment) {
            return false;
        }
        count += 1;
    }
    count >= 2
}

/// One segment of a dotted event name: a lowercase ASCII letter followed by
/// lowercase letters, digits or underscores. Never empty.
fn is_valid_event_name_segment(segment: &str) -> bool {
    let mut chars = segment.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_token_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key == "tokens" || key.ends_with("_tokens") || key.ends_with("_token")
}

fn is_valid_token_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Number(number) => {
            number.as_u64().is_some() || number.as_i64().is_some_and(|n| n >= 0)
        }
        _ => false,
    }
}

fn check_token_values(value: &Value, path: &str, issues: &mut Vec<ValidationIssue>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_path = format!("{path}.{key}");
                if is_token_key(key) && !is_valid_token_value(child) {
                    issues.push(ValidationIssue::error(
                        ValidationIssueKind::InvalidToken,
                        child_path.clone(),
                        "token values must be a non-negative integer or null",
                        Some(child.clone()),
                    ));
                }
                check_token_values(child, &child_path, issues);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                check_token_values(child, &format!("{path}[{index}]"), issues);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}
