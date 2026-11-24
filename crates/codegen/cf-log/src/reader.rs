//! JSONL parsing for cf-log events.
//!
//! Every line produces exactly one result so bad input is never skipped
//! silently; each [`ParseIssue`] carries its 1-based line number.

use std::io::BufRead;

use crate::event::LogEvent;
use crate::validate::{IssueSeverity, ValidationIssue};

/// Why a JSONL line could not be turned into a valid [`LogEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseIssueKind {
    /// The line is not a JSON object (syntax error or empty line).
    InvalidJson,
    /// The line is JSON but does not match the event schema, e.g. an unknown
    /// enum variant or a wrong field type.
    InvalidEvent,
    /// Deserialization succeeded but semantic validation failed.
    Validation,
    /// The underlying reader failed.
    Io,
}

/// A non-fatal description of a failed line.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("line {line_no}: {kind:?}: {message}")]
pub struct ParseIssue {
    /// 1-based line number in the source.
    pub line_no: usize,
    pub kind: ParseIssueKind,
    pub message: String,
    /// Field path reported by the deserializer/validator, when available.
    pub path: Option<String>,
    /// Raw line, retained so evidence is never lost.
    pub line: String,
    /// Structured validation findings for `Validation` failures.
    ///
    /// May be empty for deserialization failures (`InvalidJson`/`InvalidEvent`)
    /// and `Io`.
    pub issues: Vec<ValidationIssue>,
    /// Parsed event when deserialization succeeded but validation failed.
    pub event: Option<Box<LogEvent>>,
}

impl ParseIssue {
    fn new(line_no: usize, kind: ParseIssueKind, message: impl Into<String>, line: &str) -> Self {
        Self {
            line_no,
            kind,
            message: message.into(),
            path: None,
            line: line.to_owned(),
            issues: Vec::new(),
            event: None,
        }
    }
}

/// Parses one JSONL line.
///
/// The line number is supplied by the caller (1-based) and echoed into every
/// [`ParseIssue`].
pub fn parse_line(line: &str, line_no: usize) -> Result<LogEvent, ParseIssue> {
    let payload = line.trim_end_matches(['\r', '\n']);
    if payload.trim().is_empty() {
        return Err(ParseIssue::new(
            line_no,
            ParseIssueKind::InvalidJson,
            "empty line is not a JSON object",
            line,
        ));
    }

    let mut deserializer = serde_json::Deserializer::from_str(payload);
    let event: LogEvent = match serde_path_to_error::deserialize(&mut deserializer) {
        Ok(event) => event,
        Err(error) => {
            let path = error.path().to_string();
            let inner = error.into_inner();
            let kind = match inner.classify() {
                serde_json::error::Category::Syntax | serde_json::error::Category::Eof => {
                    ParseIssueKind::InvalidJson
                }
                serde_json::error::Category::Data => ParseIssueKind::InvalidEvent,
                serde_json::error::Category::Io => ParseIssueKind::Io,
            };
            let mut issue = ParseIssue::new(line_no, kind, inner.to_string(), line);
            issue.path = normalize_path(&path);
            return Err(issue);
        }
    };

    if let Err(error) = deserializer.end() {
        return Err(ParseIssue::new(
            line_no,
            ParseIssueKind::InvalidJson,
            format!("trailing characters after JSON event: {error}"),
            line,
        ));
    }

    let issues = event.validate();
    if let Some(first_error) = issues
        .iter()
        .find(|issue| issue.severity == IssueSeverity::Error)
    {
        return Err(ParseIssue {
            line_no,
            kind: ParseIssueKind::Validation,
            message: format!("validation failed: {}", first_error.message),
            path: Some(first_error.path.clone()),
            line: line.to_owned(),
            issues,
            event: Some(Box::new(event)),
        });
    }

    Ok(event)
}

/// Reads every line of a JSONL source, preserving order and line numbers.
///
/// The returned vector has one entry per consumed line; nothing is skipped.
pub fn read_jsonl<R: BufRead>(mut reader: R) -> Vec<Result<LogEvent, ParseIssue>> {
    let mut results = Vec::new();
    let mut buffer = String::new();
    let mut line_no = 0usize;

    loop {
        buffer.clear();
        match reader.read_line(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {
                line_no += 1;
                results.push(parse_line(&buffer, line_no));
            }
            Err(error) => {
                line_no += 1;
                results.push(Err(ParseIssue::new(
                    line_no,
                    ParseIssueKind::Io,
                    format!("failed to read line: {error}"),
                    &buffer,
                )));
                break;
            }
        }
    }

    results
}

fn normalize_path(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() || path == "." {
        None
    } else {
        Some(path.to_owned())
    }
}
