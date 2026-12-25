//! `read_evidence` — expand a summarized tool result from the local evidence
//! archive.
//!
//! Registered lazily: the tool only enters the model-facing schema after the
//! first successful evidence write, so the default tool budget is unchanged
//! for sessions that never truncate a `grep` result.

use crate::types::requirements::{Expr, ToolRequirement};
use crate::types::tool::{ToolKind, ToolNamespace};
use crate::types::tool_metadata::ToolMetadata;
use crate::types::tool_result_reducer::{EvidenceError, EvidenceStore};

/// Client-facing tool name.
pub const READ_EVIDENCE_TOOL_NAME: &str = "read_evidence";

const DESCRIPTION: &str = "Read archived output for a large tool result that was summarized. \
    Use the `evidence_id` (ev_<sha256>) printed in the truncation marker. Returns a byte \
    window of the raw output plus `shown`/`total`/`next_range`; pass `start`/`end` (byte \
    offsets) or `max_bytes` to page through it. Default window is 8192 bytes, hard cap 32768.";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ReadEvidenceInput {
    #[schemars(description = "Evidence id from a summarized tool result, e.g. ev_<64 hex chars>.")]
    pub evidence_id: String,

    #[schemars(description = "Byte offset to start reading from (default 0).")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,

    #[schemars(
        description = "Byte offset to stop at, exclusive (default: end of archived output)."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,

    #[schemars(
        description = "Maximum bytes to return (default 8192, hard cap 32768). A larger \
                       request is capped and reported through `truncated`/`next_range`."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ReadEvidenceOutput {
    pub evidence_id: String,
    /// Raw archived text for the requested window (strict UTF-8, window aligned
    /// to whole characters; `content.len() == shown`).
    pub content: String,
    /// Bytes returned in this call.
    pub shown: usize,
    /// Total size of the archived blob in bytes.
    pub total: usize,
    /// Absolute start offset of this window.
    pub start: usize,
    /// Absolute end offset of this window (exclusive).
    pub end: usize,
    /// `[next_start, next_end]` when the requested range was capped; `None`
    /// when the returned window covers the whole requested range.
    pub next_range: Option<[usize; 2]>,
    /// True when the returned window is smaller than the requested range.
    pub truncated: bool,
}

impl cf_tool_runtime::ToolOutput for ReadEvidenceOutput {}

#[derive(Debug, Default)]
pub struct ReadEvidenceTool;

impl ToolMetadata for ReadEvidenceTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        DESCRIPTION
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }
}

impl cf_tool_runtime::Tool for ReadEvidenceTool {
    type Args = ReadEvidenceInput;
    type Output = ReadEvidenceOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(READ_EVIDENCE_TOOL_NAME).expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(READ_EVIDENCE_TOOL_NAME, DESCRIPTION)
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        _ctx: cf_tool_runtime::ToolCallContext,
        input: ReadEvidenceInput,
    ) -> Result<ReadEvidenceOutput, cf_tool_runtime::ToolError> {
        let store = EvidenceStore::from_env();
        let page = store
            .read(&input.evidence_id, input.start, input.end, input.max_bytes)
            .await
            .map_err(evidence_error_to_tool_error)?;
        Ok(ReadEvidenceOutput {
            evidence_id: page.evidence_id,
            content: page.content,
            shown: page.shown,
            total: page.total,
            start: page.start,
            end: page.end,
            next_range: page.next_range,
            truncated: page.truncated,
        })
    }
}

fn evidence_error_to_tool_error(error: EvidenceError) -> cf_tool_runtime::ToolError {
    match error {
        EvidenceError::InvalidId(message) | EvidenceError::Range(message) => {
            cf_tool_runtime::ToolError::invalid_arguments(message)
        }
        EvidenceError::InvalidUtf8(message) => {
            cf_tool_runtime::ToolError::custom("read_evidence_encoding", message)
        }
        EvidenceError::Io(error) => {
            cf_tool_runtime::ToolError::custom("read_evidence_io", error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::tool_result_reducer::{
        EVIDENCE_ID_PREFIX, READ_EVIDENCE_DEFAULT_BYTES, READ_EVIDENCE_MAX_BYTES,
    };

    fn store() -> (tempfile::TempDir, EvidenceStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = EvidenceStore::new(dir.path());
        (dir, store)
    }

    #[tokio::test]
    async fn read_evidence_round_trip_default_window() {
        let (_dir, store) = store();
        let raw: Vec<u8> = (0..20_000u32)
            .flat_map(|i| format!("line-{i}\n").into_bytes())
            .collect();
        let meta = store
            .write(&raw, "grep", Some("sess-1"), true)
            .await
            .unwrap();

        let page = store
            .read(&meta.evidence_id, None, None, None)
            .await
            .unwrap();
        assert_eq!(page.total, raw.len());
        assert_eq!(page.shown, READ_EVIDENCE_DEFAULT_BYTES);
        assert_eq!(page.start, 0);
        assert_eq!(page.end, READ_EVIDENCE_DEFAULT_BYTES);
        assert!(page.truncated);
        assert_eq!(
            page.next_range,
            Some([READ_EVIDENCE_DEFAULT_BYTES, raw.len()])
        );
        assert!(page.content.starts_with("line-0\n"));
        assert_eq!(
            page.content,
            String::from_utf8_lossy(&raw[..READ_EVIDENCE_DEFAULT_BYTES]).into_owned()
        );
    }

    #[tokio::test]
    async fn read_evidence_hard_cap_and_next_range() {
        let (_dir, store) = store();
        let raw = vec![b'z'; READ_EVIDENCE_MAX_BYTES + 5_000];
        let meta = store.write(&raw, "grep", None, true).await.unwrap();

        let page = store
            .read(&meta.evidence_id, None, None, Some(usize::MAX))
            .await
            .unwrap();
        assert_eq!(page.shown, READ_EVIDENCE_MAX_BYTES, "hard cap is 32KB");
        assert!(page.truncated);
        assert_eq!(page.next_range, Some([READ_EVIDENCE_MAX_BYTES, raw.len()]));

        // Resume from `next_range` and finish the blob exactly.
        let [start, end] = page.next_range.unwrap();
        let tail = store
            .read(&meta.evidence_id, Some(start), Some(end), Some(usize::MAX))
            .await
            .unwrap();
        assert_eq!(tail.shown, end - start);
        assert!(!tail.truncated);
        assert_eq!(tail.next_range, None);
        assert_eq!(tail.end, raw.len());
    }

    #[tokio::test]
    async fn read_evidence_explicit_range_within_cap_is_not_truncated() {
        let (_dir, store) = store();
        let raw: Vec<u8> = (0..=127u8).cycle().take(5_000).collect();
        let meta = store.write(&raw, "grep", None, true).await.unwrap();
        let page = store
            .read(&meta.evidence_id, Some(100), Some(400), Some(1_000))
            .await
            .unwrap();
        assert_eq!(page.shown, 300);
        assert_eq!(page.start, 100);
        assert_eq!(page.end, 400);
        assert!(!page.truncated);
        assert_eq!(page.next_range, None);
        assert_eq!(page.content.as_bytes(), &raw[100..400]);
    }

    #[tokio::test]
    async fn read_evidence_rejects_invalid_id_and_range() {
        let (_dir, store) = store();
        let raw = b"hello evidence".to_vec();
        let meta = store.write(&raw, "grep", None, true).await.unwrap();

        let bad_prefix = store.read("not-an-id", None, None, None).await;
        assert!(matches!(bad_prefix, Err(EvidenceError::InvalidId(_))));

        let traversal = store.read("ev_../../etc/passwd", None, None, None).await;
        assert!(matches!(traversal, Err(EvidenceError::InvalidId(_))));

        let missing_hash = format!("{EVIDENCE_ID_PREFIX}{}", "a".repeat(64));
        let missing = store.read(&missing_hash, None, None, None).await;
        assert!(matches!(missing, Err(EvidenceError::InvalidId(_))));

        let past_end = store
            .read(&meta.evidence_id, Some(raw.len() + 1), None, None)
            .await;
        assert!(matches!(past_end, Err(EvidenceError::Range(_))));

        let inverted = store.read(&meta.evidence_id, Some(5), Some(2), None).await;
        assert!(matches!(inverted, Err(EvidenceError::Range(_))));

        let zero_window = store.read(&meta.evidence_id, None, None, Some(0)).await;
        assert!(matches!(zero_window, Err(EvidenceError::Range(_))));
    }

    #[tokio::test]
    async fn read_evidence_tool_run_round_trips_archive() {
        let dir = tempfile::tempdir().unwrap();
        let raw: Vec<u8> = (0..400u16)
            .flat_map(|i| format!("row-{i}\n").into_bytes())
            .collect();
        let store_dir = dir.path().join("evidence").join("tool-results");
        EvidenceStore::new(&store_dir)
            .write(&raw, "grep", None, true)
            .await
            .unwrap();
        let evidence_id = format!("{EVIDENCE_ID_PREFIX}{}", cf_file_utils::sha256_hex(&raw));

        // The tool resolves its store from $QIDI_HOME; point it at the temp
        // root for the duration of this test.
        let _guard = crate::types::tool_result_reducer::tests::env_lock();
        let previous_home = std::env::var_os("QIDI_HOME");
        unsafe { std::env::set_var("QIDI_HOME", dir.path()) };

        let tool = ReadEvidenceTool;
        let result = cf_tool_runtime::Tool::run(
            &tool,
            cf_tool_runtime::ToolCallContext::new(cf_tool_protocol::ToolCallId::new_v7()),
            ReadEvidenceInput {
                evidence_id: evidence_id.clone(),
                start: Some(0),
                end: Some(40),
                max_bytes: None,
            },
        )
        .await;

        unsafe {
            match previous_home {
                Some(value) => std::env::set_var("QIDI_HOME", value),
                None => std::env::remove_var("QIDI_HOME"),
            }
        }

        let output = result.expect("read_evidence run succeeds");
        assert_eq!(output.evidence_id, evidence_id);
        assert_eq!(output.shown, 40);
        assert_eq!(output.total, raw.len());
        assert!(!output.truncated);
        assert_eq!(output.content.as_bytes(), &raw[..40]);
    }

    /// Multi-byte characters must never be split or replaced by the Unicode
    /// replacement character, even when a window boundary lands inside a
    /// CJK/emoji sequence.
    #[tokio::test]
    async fn read_evidence_utf8_windows_never_split_or_replace_chars() {
        let (_dir, store) = store();
        let full = "中🙂ab中🙂cd".repeat(400);
        let raw = full.as_bytes();
        let meta = store.write(raw, "grep", None, true).await.unwrap();

        let mut cursor = 0usize;
        let mut assembled = String::new();
        let mut pages = 0usize;
        loop {
            let page = store
                .read(&meta.evidence_id, Some(cursor), None, Some(7))
                .await
                .unwrap();
            pages += 1;
            assert!(
                !page.content.contains(char::REPLACEMENT_CHARACTER),
                "lossy replacement on page {pages}"
            );
            assert_eq!(page.shown, page.content.len(), "shown must be byte length");
            assert!(full.is_char_boundary(page.start));
            assert!(full.is_char_boundary(page.end));
            assert_eq!(page.start, cursor);
            assembled.push_str(&page.content);
            match page.next_range {
                Some([next_start, _]) => {
                    assert!(next_start > cursor, "window made no progress");
                    cursor = next_start;
                }
                None => break,
            }
        }
        assert_eq!(assembled, full);
        assert!(pages > 1, "expected multiple UTF-8-safe pages");
    }

    /// A window that lands mid-character reports the snapped boundaries.
    #[tokio::test]
    async fn read_evidence_start_and_end_snap_to_char_boundaries() {
        let (_dir, store) = store();
        let text = "中🙂x";
        let raw = text.as_bytes();
        let meta = store.write(raw, "grep", None, true).await.unwrap();

        // Byte 1 is inside the 3-byte first character: advance to its end.
        let page = store
            .read(&meta.evidence_id, Some(1), None, None)
            .await
            .unwrap();
        assert_eq!(page.start, 3);
        assert_eq!(page.content, "🙂x");
        assert_eq!(page.shown, page.content.len());

        // Byte 5 is inside the 4-byte emoji (bytes 3..7): retreat to 3, and
        // snap the resume end forward so paging cannot loop.
        let page = store
            .read(&meta.evidence_id, Some(0), Some(5), None)
            .await
            .unwrap();
        assert_eq!(page.end, 3);
        assert_eq!(page.content, "中");
        assert!(page.truncated);
        assert_eq!(page.next_range, Some([3, 7]));

        let [resume_start, resume_end] = page.next_range.unwrap();
        let resume = store
            .read(
                &meta.evidence_id,
                Some(resume_start),
                Some(resume_end),
                None,
            )
            .await
            .unwrap();
        assert_eq!(resume.content, "🙂");
        assert!(!resume.truncated);
    }

    /// Invalid UTF-8 is surfaced as an error, never silently lossy-decoded.
    #[tokio::test]
    async fn read_evidence_rejects_invalid_utf8_instead_of_lossy() {
        let (_dir, store) = store();
        let raw = vec![0xFF, 0xFE, b'a'];
        let meta = store.write(&raw, "grep", None, true).await.unwrap();
        let result = store.read(&meta.evidence_id, None, None, None).await;
        assert!(matches!(result, Err(EvidenceError::InvalidUtf8(_))));
    }
}
