//! `cf-log` — L0 event contract and read-only query model.
//!
//! This crate defines the versioned JSONL evidence contract shared by writers
//! and query tooling:
//!
//! - [`LogEvent`] and its enums ([`LogEvent::validate`]);
//! - JSONL parsing that never skips lines ([`parse_line`], [`read_jsonl`]);
//! - deterministic de-duplication by `(session_id, task_id, event_id)`
//!   ([`deduplicate`]).
//!
//! L0 is contract-only: it performs no file I/O, rotation, redaction or
//! production wiring. Unknown top-level fields are preserved in
//! [`LogEvent::unknown_values`] instead of being dropped.

#![forbid(unsafe_code)]

mod dedup;
mod event;
mod reader;
mod validate;

pub use dedup::{
    DedupConflict, DedupError, DedupErrorCode, DedupResult, EventKey, InvalidEventRecord,
    canonical_payload, deduplicate,
};
pub use event::{
    CURRENT_SCHEMA_VERSION, LogEvent, LogLevel, LogOutcome, LogPhase, LogSource, RESERVED_FIELDS,
};
pub use reader::{ParseIssue, ParseIssueKind, parse_line, read_jsonl};
pub use validate::{IssueSeverity, ValidationIssue, ValidationIssueKind};
