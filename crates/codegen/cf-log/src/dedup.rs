//! Deterministic de-duplication of event streams.
//!
//! Identity is `(session_id, task_id, event_id)`; two events with the same
//! identity are duplicates only when their canonical payloads are byte-equal.
//!
//! [`deduplicate`] performs semantic validation itself via
//! [`LogEvent::validate`] before canonicalization and de-duplication: it does
//! not rely on callers having gone through [`crate::parse_line`]. Events with
//! [`IssueSeverity::Error`] findings are rejected into
//! [`DedupResult::invalid_events`] and make the run invalid; warning-only
//! findings (unknown fields) are accepted. Conflicting payloads are retained
//! as errors and make the run invalid.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;

use crate::event::LogEvent;
use crate::validate::{IssueSeverity, ValidationIssue};

/// Identity of an event inside one run.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct EventKey {
    pub session_id: String,
    pub task_id: String,
    pub event_id: String,
}

impl EventKey {
    fn from_event(event: &LogEvent) -> Self {
        Self {
            session_id: event.session_id.clone(),
            task_id: event.task_id.clone(),
            event_id: event.event_id.clone(),
        }
    }
}

/// Two events sharing an identity but not a payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DedupConflict {
    pub key: EventKey,
    /// The event that was kept in [`DedupResult::events`].
    pub kept: LogEvent,
    /// The event that conflicted with it.
    pub conflicting: LogEvent,
}

/// An event rejected by semantic validation before de-duplication.
///
/// The original event is preserved together with every validation finding so
/// evidence is never discarded; at least one issue has [`IssueSeverity::Error`].
#[derive(Debug, Clone, PartialEq)]
pub struct InvalidEventRecord {
    /// The rejected event, verbatim.
    pub event: LogEvent,
    /// Structured validation findings.
    pub issues: Vec<ValidationIssue>,
}

/// Category of a de-duplication error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DedupErrorCode {
    /// The event failed semantic validation (`validate()` reported an error).
    InvalidEvent,
    /// Same identity, different canonical payload.
    ConflictingPayload,
    /// The event could not be canonicalized.
    UnserializableEvent,
}

/// A structured de-duplication error.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DedupError {
    pub code: DedupErrorCode,
    pub key: EventKey,
    pub message: String,
}

/// Outcome of [`deduplicate`].
#[derive(Debug, Clone, PartialEq)]
pub struct DedupResult {
    /// First occurrence of every unique, valid event, in input order.
    pub events: Vec<LogEvent>,
    /// Later copies whose canonical payload matched the kept event.
    pub duplicates: Vec<LogEvent>,
    /// Same identity but a different payload.
    pub conflicts: Vec<DedupConflict>,
    /// Events rejected by semantic validation, with their findings.
    pub invalid_events: Vec<InvalidEventRecord>,
    /// Validation, conflict and serialization errors; non-empty means the run
    /// is invalid.
    pub errors: Vec<DedupError>,
}

impl DedupResult {
    /// A run is valid only when no error (validation, conflict or
    /// serialization) was observed.
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// Inverse of [`DedupResult::is_valid`].
    pub fn invalid(&self) -> bool {
        !self.is_valid()
    }
}

/// De-duplicates `events` by `(session_id, task_id, event_id)`.
///
/// Semantic validation ([`LogEvent::validate`]) runs first: events with any
/// [`IssueSeverity::Error`] finding are recorded in
/// [`DedupResult::invalid_events`] and never enter the valid stream, so callers
/// cannot bypass fail-closed checks by skipping [`crate::parse_line`].
/// Warning-only findings (unknown top-level fields) do not invalidate a run.
///
/// Order of first occurrences is preserved. Duplicate detection compares
/// canonical JSON, so object key order does not affect the result.
pub fn deduplicate(events: Vec<LogEvent>) -> DedupResult {
    let mut result = DedupResult {
        events: Vec::new(),
        duplicates: Vec::new(),
        conflicts: Vec::new(),
        invalid_events: Vec::new(),
        errors: Vec::new(),
    };
    let mut seen: HashMap<EventKey, (String, usize)> = HashMap::new();

    for event in events {
        let issues = event.validate();
        if let Some(first_error) = issues
            .iter()
            .find(|issue| issue.severity == IssueSeverity::Error)
        {
            let key = EventKey::from_event(&event);
            result.errors.push(DedupError {
                code: DedupErrorCode::InvalidEvent,
                key,
                message: format!(
                    "event failed validation at `{}`: {}",
                    first_error.path, first_error.message
                ),
            });
            result
                .invalid_events
                .push(InvalidEventRecord { event, issues });
            continue;
        }

        let key = EventKey::from_event(&event);
        let payload = match canonical_payload(&event) {
            Ok(payload) => payload,
            Err(error) => {
                result.errors.push(DedupError {
                    code: DedupErrorCode::UnserializableEvent,
                    key,
                    message: format!("event could not be canonicalized: {error}"),
                });
                continue;
            }
        };

        match seen.get(&key) {
            Some((seen_payload, kept_index)) if seen_payload == &payload => {
                result.duplicates.push(event);
            }
            Some((_, kept_index)) => {
                let kept = result.events[*kept_index].clone();
                result.conflicts.push(DedupConflict {
                    key: key.clone(),
                    kept,
                    conflicting: event,
                });
                result.errors.push(DedupError {
                    code: DedupErrorCode::ConflictingPayload,
                    key,
                    message: "same (session_id, task_id, event_id) with a different payload"
                        .to_owned(),
                });
            }
            None => {
                seen.insert(key, (payload, result.events.len()));
                result.events.push(event);
            }
        }
    }

    result
}

/// Serializes an event with recursively sorted object keys.
///
/// This is the canonical form used for duplicate detection.
pub fn canonical_payload(event: &LogEvent) -> serde_json::Result<String> {
    let value = serde_json::to_value(event)?;
    serde_json::to_string(&canonicalize(&value))
}

fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for key in keys {
                sorted.insert(key.clone(), canonicalize(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
    }
}
