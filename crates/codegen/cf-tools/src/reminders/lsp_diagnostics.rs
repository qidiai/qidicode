//! Cross-cutting reminder: notifies LSP of file changes and drains diagnostics.

use std::sync::Arc;

use crate::implementations::lsp::LspBackend;
use crate::types::output::ToolOutput;
use crate::types::resources::SharedResources;
use crate::types::tool::Reminder;

/// How long to wait for diagnostics published in response to this call.
///
/// Edit-family outputs (`search_replace`/`edit`/`write`/hashline and
/// `apply_patch`) block on the answer to the edit they just made, so they get
/// a longer budget — a real analyzer needs more than half a second for
/// anything non-trivial. Read-only calls have nothing of their own to wait
/// for; they only flush diagnostics already pending from earlier edits, so
/// they keep the short budget and never tax unrelated tool calls.
fn drain_timeout(tool_output: &ToolOutput) -> std::time::Duration {
    if tool_output.touched_paths().is_some() {
        std::time::Duration::from_millis(2000)
    } else {
        std::time::Duration::from_millis(500)
    }
}

pub struct LspDiagnosticsReminder;

#[async_trait::async_trait]
impl Reminder for LspDiagnosticsReminder {
    async fn collect_reminders(
        &self,
        resources: SharedResources,
        tool_output: &ToolOutput,
    ) -> Vec<String> {
        let lsp = {
            let res = resources.lock().await;
            match res.get::<Arc<dyn LspBackend>>() {
                Some(h) => h.clone(),
                None => return vec![],
            }
        };

        lsp.ensure_started_background();

        // After any file-editing call, notify LSP so diagnostics refresh.
        // The adapter routes immediately when ready and buffers pre-ready
        // edits otherwise. Deleted files fail the read and are skipped.
        if let Some(paths) = tool_output.touched_paths() {
            for path in paths {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    lsp.notify_file_changed(&path, &content).await;
                }
            }
        }

        // Drain any pending diagnostics (from this or previous edits).
        if let Some(summary) = lsp.drain_diagnostics(drain_timeout(tool_output)).await {
            return vec![summary.text];
        }

        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::output::{
        ApplyPatchFileResult, ApplyPatchOutput, ListDirContent, ListDirOutput,
        SearchReplaceEditContextInformation, SearchReplaceEditsApplied, SearchReplaceOutput,
    };
    use async_trait::async_trait;
    use std::path::PathBuf;
    use std::sync::Mutex;

    fn edits_applied(path: &str) -> SearchReplaceEditsApplied {
        SearchReplaceEditsApplied {
            old_string: "a".into(),
            new_string: "b".into(),
            tool_output_for_prompt: String::new(),
            tool_output_for_prompt_concise: None,
            absolute_path: PathBuf::from(path),
            edits: SearchReplaceEditContextInformation::default(),
            patch: None,
            unicode_normalized: false,
        }
    }

    fn apply_patch_success(paths: &[(&str, Option<&str>)]) -> ApplyPatchOutput {
        ApplyPatchOutput::Success {
            files: paths
                .iter()
                .map(|(path, move_to)| ApplyPatchFileResult {
                    path: PathBuf::from(path),
                    action: "modified".into(),
                    old_text: None,
                    new_text: String::new(),
                    move_to: move_to.map(PathBuf::from),
                })
                .collect(),
            tool_output_for_prompt: String::new(),
        }
    }

    fn list_dir(root: &str) -> ToolOutput {
        ToolOutput::ListDir(ListDirOutput::Content(ListDirContent {
            content: String::new(),
            absolute_root_path: PathBuf::from(root),
        }))
    }

    #[test]
    fn touched_paths_identifies_edit_families_only() {
        let sr = ToolOutput::SearchReplace(SearchReplaceOutput::EditsApplied(edits_applied(
            "/r/a.rs",
        )));
        assert_eq!(sr.touched_paths(), Some(vec![PathBuf::from("/r/a.rs")]));

        let patch = ToolOutput::ApplyPatch(apply_patch_success(&[
            ("/r/b.rs", None),
            ("/r/old.rs", Some("/r/new.rs")),
        ]));
        assert_eq!(
            patch.touched_paths(),
            Some(vec![
                PathBuf::from("/r/b.rs"),
                PathBuf::from("/r/old.rs"),
                PathBuf::from("/r/new.rs"),
            ])
        );

        assert!(list_dir("/r").touched_paths().is_none());

        let failed_patch = ToolOutput::ApplyPatch(ApplyPatchOutput::ParseError("x".into()));
        assert!(failed_patch.touched_paths().is_none());
    }

    #[test]
    fn edit_family_gets_longer_drain_budget() {
        let sr = ToolOutput::SearchReplace(SearchReplaceOutput::EditsApplied(edits_applied(
            "/r/a.rs",
        )));
        assert_eq!(drain_timeout(&sr), std::time::Duration::from_millis(2000));

        let patch = ToolOutput::ApplyPatch(apply_patch_success(&[("/r/b.rs", None)]));
        assert_eq!(drain_timeout(&patch), std::time::Duration::from_millis(2000));

        let failed_patch = ToolOutput::ApplyPatch(ApplyPatchOutput::ParseError("x".into()));
        assert_eq!(
            drain_timeout(&failed_patch),
            std::time::Duration::from_millis(500)
        );
    }

    /// Records the paths the reminder reports to the LSP backend.
    #[derive(Default)]
    struct RecordingBackend {
        notified: Mutex<Vec<PathBuf>>,
        drain_timeouts: Mutex<Vec<std::time::Duration>>,
    }

    #[async_trait]
    impl LspBackend for RecordingBackend {
        fn ensure_started_background(&self) {}

        async fn ensure_ready(&self) -> Result<(), String> {
            Ok(())
        }

        fn is_ready(&self) -> bool {
            true
        }

        async fn dispatch(
            &self,
            _input: &crate::implementations::lsp::LspToolInput,
        ) -> crate::implementations::lsp::LspToolResult {
            crate::implementations::lsp::LspToolResult {
                text: String::new(),
                is_error: false,
            }
        }

        async fn drain_diagnostics(
            &self,
            timeout: std::time::Duration,
        ) -> Option<crate::implementations::lsp::DiagnosticsSummary> {
            self.drain_timeouts.lock().unwrap().push(timeout);
            None
        }

        async fn notify_file_changed(&self, path: &std::path::Path, _content: &str) {
            self.notified.lock().unwrap().push(path.to_path_buf());
        }

        async fn read_diagnostics(
            &self,
            _paths: &[PathBuf],
        ) -> Vec<crate::implementations::lsp::FileDiagnosticEntry> {
            vec![]
        }
    }

    async fn collect_with(backend: Arc<RecordingBackend>, output: &ToolOutput) -> Vec<String> {
        let resources: SharedResources = Arc::new(tokio::sync::Mutex::new(
            crate::types::resources::Resources::new(),
        ));
        let handle: Arc<dyn LspBackend> = backend.clone();
        resources.lock().await.insert(handle);
        LspDiagnosticsReminder.collect_reminders(resources, output).await
    }

    #[tokio::test]
    async fn apply_patch_success_notifies_lsp_for_every_file() {
        let dir = tempfile::tempdir().unwrap();
        let edited = dir.path().join("edited.rs");
        let moved_to = dir.path().join("moved.rs");
        std::fs::write(&edited, "fn main() {}\n").unwrap();
        std::fs::write(&moved_to, "fn main() {}\n").unwrap();

        let backend = Arc::new(RecordingBackend::default());
        let output = ToolOutput::ApplyPatch(apply_patch_success(&[
            (edited.to_str().unwrap(), None),
            (moved_to.to_str().unwrap(), None),
        ]));
        let reminders = collect_with(backend.clone(), &output).await;

        assert!(reminders.is_empty());
        let notified = backend.notified.lock().unwrap().clone();
        assert_eq!(notified, vec![edited, moved_to]);
        assert_eq!(
            backend.drain_timeouts.lock().unwrap().as_slice(),
            &[std::time::Duration::from_millis(2000)]
        );
    }

    #[tokio::test]
    async fn search_replace_notifies_lsp_for_edited_file() {
        let dir = tempfile::tempdir().unwrap();
        let edited = dir.path().join("edited.rs");
        std::fs::write(&edited, "fn main() {}\n").unwrap();

        let backend = Arc::new(RecordingBackend::default());
        let output = ToolOutput::SearchReplace(SearchReplaceOutput::EditsApplied(
            edits_applied(edited.to_str().unwrap()),
        ));
        collect_with(backend.clone(), &output).await;

        assert_eq!(backend.notified.lock().unwrap().clone(), vec![edited]);
        assert_eq!(
            backend.drain_timeouts.lock().unwrap().as_slice(),
            &[std::time::Duration::from_millis(2000)]
        );
    }

    #[tokio::test]
    async fn read_output_does_not_notify_and_keeps_short_budget() {
        let backend = Arc::new(RecordingBackend::default());
        collect_with(backend.clone(), &list_dir("/r")).await;

        assert!(backend.notified.lock().unwrap().is_empty());
        assert_eq!(
            backend.drain_timeouts.lock().unwrap().as_slice(),
            &[std::time::Duration::from_millis(500)]
        );
    }
}