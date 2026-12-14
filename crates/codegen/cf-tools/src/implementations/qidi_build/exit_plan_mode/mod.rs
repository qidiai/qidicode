//! `ExitPlanMode` tool — new architecture (`Tool` trait).
//!
//! Signals that the agent has finished planning and is ready for the user to
//! review and approve the plan. The tool reads the plan file from disk (it does
//! NOT accept plan content as input) and surfaces it via:
//!
//! 1. A `PlanModeExited` **notification** sent to the gateway/client, carrying
//!    the plan content so the client can present it for user approval.
//! 2. A structured **`ExitPlanModeOutput`** returned to the model, containing
//!    the plan content (or an empty-plan message).
//!
//! The actual approval flow (yes/no with feedback, context clear, mode
//! transition) happens on the client side — this tool just says "I'm done,
//! here's the plan."
//!
//! ## Plan File
//!
//! The plan file path defaults to `.qidi/plan.md` relative to the session
//! `Cwd`. The tool reads it via the `FileSystem` resource (the same async FS
//! abstraction used by `ReadFile` and `SearchReplace`).

pub mod types;

pub use types::{ExitPlanModeExtRequest, ExitPlanModeExtResponse};

use crate::notification::types::PlanModeExited;
use crate::types::output::ExitPlanModeOutput;
use crate::types::requirements::{Expr, ToolRequirement};
use crate::types::resources::{FileSystem, NotificationHandle, require_plan_file_path};
use crate::types::tool::{ToolKind, ToolNamespace};
use std::path::Path;

/// Input for the `ExitPlanMode` tool.
///
/// Empty object — the plan is read from the plan file on disk, NOT passed as
/// a parameter. This ensures the user sees exactly what was written to disk,
/// preventing divergence between the model's in-context plan and the actual
/// file content.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ExitPlanModeInput {}

/// `ExitPlanMode` tool.
///
/// Reads the plan file from disk and signals to the orchestration layer that
/// the agent is done planning. The client receives a `PlanModeExited`
/// notification with the plan content and is responsible for presenting the
/// approval UI.
///
/// Params: `()` — no per-tool configuration.
#[derive(Debug, Default)]
pub struct ExitPlanModeTool;

impl crate::types::tool_metadata::ToolMetadata for ExitPlanModeTool {
    fn kind(&self) -> ToolKind {
        ToolKind::ExitPlan
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn emitted_notifications(&self) -> &'static [&'static str] {
        &["PlanModeExited"]
    }

    fn description_template(&self) -> &str {
        r#"Exit plan mode and present your plan to the user.

Call this ONLY after you have written your plan to the plan file. Exiting with an empty plan file sends you back to continue planning on the first attempt — it does not hand off to the user."#
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        // ExitPlanMode can only exist if EnterPlanMode is also registered —
        // exiting plan mode without the ability to enter would be nonsensical.
        use crate::implementations::qidi_build::enter_plan_mode::EnterPlanModeTool;
        Expr::Value(ToolRequirement::Tool {
            namespace: crate::types::tool_metadata::ToolMetadata::tool_namespace(
                &EnterPlanModeTool,
            )
            .to_string(),
            id: cf_tool_runtime::Tool::id(&EnterPlanModeTool).to_string(),
            if_params: None,
        })
    }
}

impl cf_tool_runtime::Tool for ExitPlanModeTool {
    type Args = ExitPlanModeInput;
    type Output = ExitPlanModeOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new("exit_plan_mode").expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &::cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            "exit_plan_mode",
            crate::types::tool_metadata::ToolMetadata::description_template(self),
        )
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    #[tracing::instrument(name = "tool.exit_plan_mode", skip_all)]
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        _input: ExitPlanModeInput,
    ) -> Result<ExitPlanModeOutput, cf_tool_runtime::ToolError> {
        use crate::types::tool_metadata::shared_resources;
        let resources = shared_resources(&ctx)?;

        let (plan_file_path, plan_content) = {
            let res = resources.lock().await;

            let (plan_path, plan_file_path_display) = require_plan_file_path(&res)?;

            // Read the plan file from disk via the FileSystem abstraction.
            // Plan files live under the session directory (`~/.qidi/sessions/...`),
            // which is normally outside the tool workspace root. Fall back to
            // local fs only for that narrow out-of-root case; ordinary sandbox
            // errors remain errors.
            let content = if let Some(fs) = res.get::<FileSystem>() {
                match fs.0.read_file(&plan_path).await {
                    Ok(bytes) => non_empty_text(bytes),
                    Err(e) if plan_file_outside_workspace(&e) => {
                        tracing::debug!(
                            path = %plan_path.display(),
                            error = %e,
                            "plan file is outside the tool workspace; using local fs"
                        );
                        read_plan_file_local(&plan_path).await
                    }
                    Err(_) => None,
                }
            } else {
                // Fallback: try tokio::fs if no FileSystem resource is available.
                read_plan_file_local(&plan_path).await
            };

            (plan_file_path_display, content)
        };

        // Notify the gateway / client.
        {
            let res = resources.lock().await;
            if let Some(handle) = res.get::<NotificationHandle>() {
                handle.0.send_plan_mode_exited(PlanModeExited {
                    tool_call_id: ctx.call_id.as_str().to_owned(),
                    plan_content: plan_content.clone(),
                    plan_file_path: plan_file_path.clone(),
                });
            }
        }

        match plan_content {
            Some(content) => {
                tracing::info!(
                    plan_chars = content.len(),
                    "Exiting plan mode with plan content"
                );

                // Neutral wording: this tool only presents the plan for
                // approval; the session layer decides whether it is approved.
                let message =
                    "Plan presented for approval. You can now start coding once approved."
                        .to_owned();

                Ok(ExitPlanModeOutput::PlanReady {
                    message,
                    plan_content: content,
                    plan_file_path,
                })
            }
            None => {
                tracing::info!("Exiting plan mode with empty/missing plan file");

                Ok(ExitPlanModeOutput::EmptyPlan {
                    // Retry semantics: with no plan content the exit did not
                    // actually complete; the caller must write the plan first
                    // and then exit plan mode again.
                    message:
                        "No plan content was found — please write the plan first and then exit plan mode again."
                            .to_string(),
                    plan_file_path,
                })
            }
        }
    }
}

fn non_empty_text(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

/// The sandboxed `AsyncFileSystem` reports an out-of-root path as a
/// `ComputerError::IOError` whose message names the workspace boundary. Match
/// that narrowly so other failures (permissions, injected test errors) keep
/// their existing behavior.
fn plan_file_outside_workspace(error: &crate::computer::types::ComputerError) -> bool {
    use crate::computer::types::ComputerError;
    let ComputerError::IOError(message, _) = error else {
        return false;
    };
    message.contains("outside the workspace root")
        || message.contains("outside workspace root")
        || message.contains("boundary check")
}

async fn read_plan_file_local(path: &Path) -> Option<String> {
    match tokio::fs::read(path).await {
        Ok(bytes) => non_empty_text(bytes),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer::local::LocalFs;
    use crate::types::output::ToolOutput;
    use crate::types::resources::{Cwd, PlanFilePath, Resources};
    use crate::types::tool_metadata::test_ctx_with_call_id;
    use std::sync::Arc;
    use tempfile::TempDir;

    fn resources_with_cwd(cwd: &std::path::Path) -> Resources {
        let mut resources = Resources::new();
        resources.insert(Cwd(cwd.to_path_buf()));
        resources.insert(FileSystem(Arc::new(LocalFs::unconfined())));
        resources
    }

    #[test]
    fn tool_name_and_description() {
        let tool = ExitPlanModeTool;
        assert_eq!(cf_tool_runtime::Tool::id(&tool).as_str(), "exit_plan_mode");
        let desc = crate::types::tool_metadata::ToolMetadata::description_template(&tool);
        assert!(desc.contains("Exit plan mode"));
        assert!(desc.contains("plan file"));
    }

    #[test]
    fn tool_is_read_only() {
        assert!(cf_tool_runtime::Tool::capabilities(&ExitPlanModeTool).is_read_only);
    }

    #[test]
    fn tool_kind_is_exit_plan() {
        assert_eq!(
            crate::types::tool_metadata::ToolMetadata::kind(&ExitPlanModeTool),
            ToolKind::ExitPlan
        );
    }

    #[tokio::test]
    async fn exit_with_plan_content() {
        let tmp = TempDir::new().unwrap();
        let plan_dir = tmp.path().join(".qidi");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("plan.md"),
            "# My Plan\n\n1. Do thing A\n2. Do thing B\n",
        )
        .unwrap();

        let resources = resources_with_cwd(tmp.path());
        let shared = resources.into_shared();
        let tool = ExitPlanModeTool;

        let result = cf_tool_runtime::Tool::run(
            &tool,
            test_ctx_with_call_id(shared, "test-call"),
            ExitPlanModeInput {},
        )
        .await
        .unwrap();

        match result {
            ExitPlanModeOutput::PlanReady {
                ref message,
                ref plan_content,
                ref plan_file_path,
            } => {
                assert!(message.contains("Plan presented for approval"));
                assert!(message.contains("start coding"));
                assert!(plan_content.contains("Do thing A"));
                assert!(plan_content.contains("Do thing B"));
                // Cwd fallback now displays the resolved absolute path (shared resolver).
                assert!(plan_file_path.ends_with(".qidi/plan.md"));
            }
            other => panic!("Expected PlanReady, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn exit_reads_plan_outside_tool_workspace_via_local_fs() {
        let tmp = TempDir::new().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let plan_path = tmp.path().join("session").join("plan.md");
        tokio::fs::create_dir_all(plan_path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&plan_path, "# Outside Plan\n\n1. Step one\n")
            .await
            .unwrap();

        let mut resources = Resources::new();
        resources.insert(Cwd(workspace.clone()));
        resources.insert(FileSystem(Arc::new(LocalFs::new(&workspace))));
        resources.insert(PlanFilePath(plan_path));
        let shared = resources.into_shared();

        let result = cf_tool_runtime::Tool::run(
            &ExitPlanModeTool,
            test_ctx_with_call_id(shared, "outside-workspace"),
            ExitPlanModeInput {},
        )
        .await
        .unwrap();

        match result {
            ExitPlanModeOutput::PlanReady { plan_content, .. } => {
                assert!(plan_content.contains("Outside Plan"));
                assert!(plan_content.contains("Step one"));
            }
            other => panic!("Expected PlanReady, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn exit_with_empty_plan_file() {
        let tmp = TempDir::new().unwrap();
        let plan_dir = tmp.path().join(".qidi");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(plan_dir.join("plan.md"), "   \n  \n").unwrap();

        let resources = resources_with_cwd(tmp.path());
        let shared = resources.into_shared();
        let tool = ExitPlanModeTool;

        let result = cf_tool_runtime::Tool::run(
            &tool,
            test_ctx_with_call_id(shared, "test-call"),
            ExitPlanModeInput {},
        )
        .await
        .unwrap();

        match result {
            ExitPlanModeOutput::EmptyPlan { ref message, .. } => {
                assert!(message.contains("write the plan first"));
                assert!(message.contains("No plan content was found"));
                assert!(message.contains("exit plan mode again"));
            }
            other => panic!("Expected EmptyPlan, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn exit_with_missing_plan_file() {
        let tmp = TempDir::new().unwrap();

        let resources = resources_with_cwd(tmp.path());
        let shared = resources.into_shared();
        let tool = ExitPlanModeTool;

        let result = cf_tool_runtime::Tool::run(
            &tool,
            test_ctx_with_call_id(shared, "test-call"),
            ExitPlanModeInput {},
        )
        .await
        .unwrap();

        match result {
            ExitPlanModeOutput::EmptyPlan { ref message, .. } => {
                assert!(message.contains("write the plan first"));
                assert!(message.contains("No plan content was found"));
                assert!(message.contains("exit plan mode again"));
            }
            other => panic!("Expected EmptyPlan, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn sends_plan_mode_exited_notification_with_content() {
        use crate::notification::types::{ToolNotification, ToolNotificationHandle};

        let tmp = TempDir::new().unwrap();
        let plan_dir = tmp.path().join(".qidi");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(plan_dir.join("plan.md"), "The plan").unwrap();

        let (handle, mut rx) = ToolNotificationHandle::channel();
        let mut resources = resources_with_cwd(tmp.path());
        resources.insert(NotificationHandle(handle));
        let shared = resources.into_shared();
        let tool = ExitPlanModeTool;

        cf_tool_runtime::Tool::run(
            &tool,
            test_ctx_with_call_id(shared, "call-99"),
            ExitPlanModeInput {},
        )
        .await
        .unwrap();

        let notification = rx.try_recv().expect("should have received a notification");
        match notification {
            ToolNotification::PlanModeExited(exited) => {
                assert_eq!(exited.tool_call_id, "call-99");
                assert_eq!(exited.plan_content, Some("The plan".to_string()));
                assert!(exited.plan_file_path.ends_with(".qidi/plan.md"));
            }
            other => panic!("Expected PlanModeExited, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn works_without_notification_handle() {
        let tmp = TempDir::new().unwrap();
        let resources = resources_with_cwd(tmp.path());
        let shared = resources.into_shared();
        let tool = ExitPlanModeTool;

        let result = cf_tool_runtime::Tool::run(
            &tool,
            test_ctx_with_call_id(shared, "test-call"),
            ExitPlanModeInput {},
        )
        .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn prompt_format_includes_plan_content() {
        let tmp = TempDir::new().unwrap();
        let plan_dir = tmp.path().join(".qidi");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(plan_dir.join("plan.md"), "Step 1\nStep 2").unwrap();

        let resources = resources_with_cwd(tmp.path());
        let shared = resources.into_shared();
        let tool = ExitPlanModeTool;

        let result = cf_tool_runtime::Tool::run(
            &tool,
            test_ctx_with_call_id(shared, "test-call"),
            ExitPlanModeInput {},
        )
        .await
        .unwrap();

        let output: ToolOutput = result.into();
        let prompt = output.to_prompt_format();
        assert!(prompt.contains("Plan presented for approval"));
        assert!(prompt.contains("saved at:"));
        assert!(prompt.contains("Step 1"));
        assert!(prompt.contains("Step 2"));
        assert!(prompt.contains(".qidi/plan.md"));
        assert!(prompt.contains("## Plan:"));
    }

    // -- PlanFilePath resource tests --

    #[tokio::test]
    async fn reads_from_plan_file_path_resource() {
        let tmp = TempDir::new().unwrap();
        let plan_file = tmp.path().join("session-plan.md");
        std::fs::write(&plan_file, "# Session Plan\nDo X then Y").unwrap();

        let mut resources = Resources::new();
        resources.insert(Cwd(tmp.path().to_path_buf()));
        resources.insert(FileSystem(Arc::new(LocalFs::unconfined())));
        resources.insert(PlanFilePath(plan_file.clone()));
        let shared = resources.into_shared();

        let result = cf_tool_runtime::Tool::run(
            &ExitPlanModeTool,
            test_ctx_with_call_id(shared, "t1"),
            ExitPlanModeInput {},
        )
        .await
        .unwrap();

        match result {
            ExitPlanModeOutput::PlanReady {
                ref plan_content,
                ref plan_file_path,
                ..
            } => {
                assert!(plan_content.contains("Do X then Y"));
                // The tool normalizes separators to forward slashes in
                // its client-facing display string (see
                // resolve_plan_file_path); mirror that here.
                assert_eq!(
                    plan_file_path,
                    &plan_file.display().to_string().replace('\\', "/")
                );
            }
            other => panic!("Expected PlanReady, got {:?}", other),
        }
    }
}
