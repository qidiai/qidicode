//! Structured validation for [`LogEvent`].
//!
//! Validation never panics: every contract violation is reported as a
//! [`ValidationIssue`] carrying the JSON path and, when relevant, the offending
//! raw value so callers can decide how to fail.

use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;

use crate::event::{CURRENT_SCHEMA_VERSION, LogEvent, LogPhase, RESERVED_FIELDS};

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
            LogPhase::Sampler | LogPhase::Tool | LogPhase::Retry | LogPhase::Fallback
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
            LogPhase::Tool => Some(("tool_call_id", self.tool_call_id.as_deref())),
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
    }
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
