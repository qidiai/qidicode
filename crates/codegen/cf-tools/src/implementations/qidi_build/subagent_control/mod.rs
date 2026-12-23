//! `send_subagent_message` / `list_subagents` — T4 minimal slice aligning
//! qidicode with dsh's subagent-control live steering (spec
//! `docs/fix-plans/2026-12-22-p1-t4-subagent-context-spec.md`).
//!
//! Both tools ride the existing `SubagentBackend` trait / coordinator
//! channel (no second transport): `send_subagent_message` turns into a
//! `SubagentEvent::SendMessage` that the coordinator resolves against its
//! `active` / `pending` / `completed` maps. Running targets get
//! `SessionCommand::Interject` on their child session handle (steer input
//! at the next safe point of the in-flight turn — no restart, no cancel);
//! finished targets come back as `NotRunning` so the tool can point the
//! model at `spawn_subagent(resume_from=...)`.

use crate::implementations::qidi_build::task::backend::SubagentBackendResource;
use crate::implementations::qidi_build::task::types::{
    SessionIdResource, SubagentInterruptOutcome, SubagentListOutcome, SubagentMessageOutcome,
    SubagentWaitInputOutcome,
};
use crate::types::requirements::{Expr, ToolRequirement};
use crate::types::tool::{ToolKind, ToolNamespace};

pub use crate::types::slash_commands::{
    INTERRUPT_SUBAGENT_TOOL_NAME, LIST_SUBAGENTS_TOOL_NAME, SEND_SUBAGENT_MESSAGE_TOOL_NAME,
    WAIT_AGENT_TOOL_NAME,
};

// ---------------------------------------------------------------------------
// Input schemas
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SendSubagentMessageInput {
    /// Target subagent ID (from spawn_subagent or list_subagents).
    #[schemars(description = "Target subagent ID.")]
    pub subagent_id: String,
    /// Text to inject as steer input on the subagent's next step.
    #[schemars(description = "Message text delivered as steer input.")]
    pub message: String,
}

/// Empty input for `list_subagents` (no parameters).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ListSubagentsInput {}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SendSubagentMessageOutput {
    pub success: bool,
    /// Compact JSON: `{"ok":true,"subagent_id":"...","status":"running","delivery":"steer"}`
    pub summary: String,
}

impl cf_tool_runtime::ToolOutput for SendSubagentMessageOutput {}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ListSubagentsOutput {
    pub success: bool,
    /// Compact JSON: `{"ok":true,"subagents":[{"subagent_id":...,...}]}`
    pub summary: String,
}

impl cf_tool_runtime::ToolOutput for ListSubagentsOutput {}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn err(code: &'static str, detail: impl Into<String>) -> cf_tool_runtime::ToolError {
    cf_tool_runtime::ToolError::custom(code, detail.into())
}

/// Trim + validate a subagent ID before the channel hop.
pub fn validate_subagent_id(subagent_id: &str) -> Result<String, cf_tool_runtime::ToolError> {
    let trimmed = subagent_id.trim();
    if trimmed.is_empty() {
        return Err(err(
            "subagent_id_empty",
            "subagent_id must not be empty — pass an ID from spawn_subagent or list_subagents",
        ));
    }
    Ok(trimmed.to_string())
}

/// Trim + validate message text. Internal whitespace and non-ASCII text are
/// preserved verbatim.
pub fn validate_message(message: &str) -> Result<String, cf_tool_runtime::ToolError> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(err(
            "subagent_message_empty",
            "message must not be empty — pass the steer text to deliver",
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_target_input(target: &str) -> Result<String, cf_tool_runtime::ToolError> {
    let trimmed = validate_subagent_id(target)?;
    // UUID ids are 36 chars hex+hyphen; otherwise enforce the subagent-name rule.
    let is_uuid = trimmed.len() == 36
        && trimmed
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-');
    let is_name = {
        let len = trimmed.len();
        len >= 1
            && len <= 32
            && trimmed != "main" && trimmed != "lead"
            && trimmed
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase())
            && trimmed
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    if !is_uuid && !is_name {
        return Err(err(
            "subagent_name_invalid",
            "subagent_id must be a subagent UUID or a valid name (lowercase a-z0-9-, <=32 chars, not main/lead)",
        ));
    }
    Ok(trimmed)
}

async fn parent_session_id_from_ctx(
    ctx: &cf_tool_runtime::ToolCallContext,
) -> Result<String, cf_tool_runtime::ToolError> {
    use crate::types::tool_metadata::shared_resources;
    let resources = shared_resources(ctx)?;
    let res = resources.lock().await;
    Ok(res
        .get::<SessionIdResource>()
        .map(|s| s.0.clone())
        .unwrap_or_default())
}

async fn backend_from_ctx(
    ctx: &cf_tool_runtime::ToolCallContext,
) -> Result<SubagentBackendResource, cf_tool_runtime::ToolError> {
    use crate::types::tool_metadata::shared_resources;
    let resources = shared_resources(ctx)?;
    let res = resources.lock().await;
    res.get::<SubagentBackendResource>().cloned().ok_or_else(|| {
        err(
            "subagent_control_unavailable",
            "Subagent control is not available in this session (SubagentBackendResource not registered)",
        )
    })
}

/// Map a coordinator outcome to the `send_subagent_message` tool result.
pub fn render_send_outcome(
    outcome: SubagentMessageOutcome,
) -> Result<SendSubagentMessageOutput, cf_tool_runtime::ToolError> {
    match outcome {
        SubagentMessageOutcome::Delivered {
            subagent_id,
            status,
            message_id,
        } => {
            #[derive(serde::Serialize)]
            struct Ordered<'a> {
                ok: bool,
                subagent_id: &'a str,
                status: &'a str,
                delivery: &'static str,
                message_id: &'a str,
            }
            let summary = serde_json::to_string(&Ordered {
                ok: true,
                subagent_id: &subagent_id,
                status: &status,
                delivery: "steer",
                message_id: &message_id,
            })
            .map_err(|e| err("subagent_message_encode_failed", e.to_string()))?;
            Ok(SendSubagentMessageOutput {
                success: true,
                summary,
            })
        }
        SubagentMessageOutcome::NotRunning {
            subagent_id,
            status,
        } => {
            if status == "initializing" {
                Err(err(
                    "subagent_not_running",
                    format!(
                        "subagent {subagent_id} is still initializing (status={status}); \
                         retry shortly or use list_subagents to check status"
                    ),
                ))
            } else {
                Err(err(
                    "subagent_not_running",
                    format!(
                        "subagent {subagent_id} is not running (status={status}); \
                         use spawn_subagent with resume_from: \"{subagent_id}\" to continue this subagent"
                    ),
                ))
            }
        }
        SubagentMessageOutcome::NotFound => Err(err(
            "subagent_not_found",
            "subagent not found in this session; use list_subagents to discover subagent IDs",
        )),
        SubagentMessageOutcome::Unavailable => Err(err(
            "subagent_control_unavailable",
            "Subagent coordinator channel unavailable",
        )),
        SubagentMessageOutcome::RouteToRoot {
            root_session_id,
            message_id,
            ..
        } => {
            #[derive(serde::Serialize)]
            struct Ordered<'a> {
                ok: bool,
                subagent_id: &'a str,
                status: &'static str,
                delivery: &'static str,
                message_id: &'a str,
            }
            let summary = serde_json::to_string(&Ordered {
                ok: true,
                subagent_id: &root_session_id,
                status: "running",
                delivery: "steer",
                message_id: &message_id,
            })
            .map_err(|e| err("subagent_message_encode_failed", e.to_string()))?;
            Ok(SendSubagentMessageOutput {
                success: true,
                summary,
            })
        }
        SubagentMessageOutcome::SelfSendForbidden { subagent_id } => Err(err(
            "subagent_self_send_forbidden",
            format!("a subagent may not send a message to itself ({subagent_id})"),
        )),
    }
}

/// Map the coordinator's list to the `list_subagents` tool result. Rows are
/// sorted by `subagent_id`; includes root row and global capacity scope.
pub fn render_list(listing: SubagentListOutcome) -> Result<ListSubagentsOutput, cf_tool_runtime::ToolError> {
    let mut rows = listing.subagents;
    rows.sort_by(|a, b| a.subagent_id.cmp(&b.subagent_id));
    #[derive(serde::Serialize)]
    struct Row<'a> {
        subagent_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        status: &'a str,
        description: &'a str,
        subagent_type: &'a str,
    }
    #[derive(serde::Serialize)]
    struct Root {
        name: &'static str,
        status: &'static str,
    }
    #[derive(serde::Serialize)]
    struct Capacity {
        running: usize,
        limit: usize,
        scope: &'static str,
    }
    #[derive(serde::Serialize)]
    struct Ordered<'a> {
        ok: bool,
        root: Root,
        capacity: Capacity,
        subagents: Vec<Row<'a>>,
    }
    let rows = rows
        .iter()
        .map(|s| Row {
            subagent_id: &s.subagent_id,
            name: s.name.as_deref(),
            status: &s.status,
            description: &s.description,
            subagent_type: &s.subagent_type,
        })
        .collect();
    let summary = serde_json::to_string(&Ordered {
        ok: true,
        root: Root { name: "main", status: "running" },
        capacity: Capacity {
            running: listing.running,
            limit: listing.limit,
            scope: "global",
        },
        subagents: rows,
    })
    .map_err(|e| err("subagent_list_encode_failed", e.to_string()))?;
    Ok(ListSubagentsOutput {
        success: true,
        summary,
    })
}

// ---------------------------------------------------------------------------
// send_subagent_message
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct SendSubagentMessageTool;

impl crate::types::tool_metadata::ToolMetadata for SendSubagentMessageTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Task
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        "Send a steer message to a running subagent (injected on its next step). Finished targets need spawn_subagent with resume_from."
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

impl cf_tool_runtime::Tool for SendSubagentMessageTool {
    type Args = SendSubagentMessageInput;
    type Output = SendSubagentMessageOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(SEND_SUBAGENT_MESSAGE_TOOL_NAME).expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &::cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            SEND_SUBAGENT_MESSAGE_TOOL_NAME,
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

    #[tracing::instrument(name = "new_tool.send_subagent_message", skip_all)]
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        input: SendSubagentMessageInput,
    ) -> Result<SendSubagentMessageOutput, cf_tool_runtime::ToolError> {
        let subagent_id = validate_target_input(&input.subagent_id)?;
        let message = validate_message(&input.message)?;
        let parent_session_id = parent_session_id_from_ctx(&ctx).await?;
        let backend = backend_from_ctx(&ctx).await?;
        let outcome = backend
            .backend()
            .send_message(&parent_session_id, &subagent_id, &message)
            .await;
        render_send_outcome(outcome)
    }
}

// ---------------------------------------------------------------------------
// list_subagents
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct ListSubagentsTool;

impl crate::types::tool_metadata::ToolMetadata for ListSubagentsTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Task
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        "List subagents and their status (initializing/running/completed/failed/cancelled)."
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

impl cf_tool_runtime::Tool for ListSubagentsTool {
    type Args = ListSubagentsInput;
    type Output = ListSubagentsOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(LIST_SUBAGENTS_TOOL_NAME).expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &::cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            LIST_SUBAGENTS_TOOL_NAME,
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

    #[tracing::instrument(name = "new_tool.list_subagents", skip_all)]
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        _input: ListSubagentsInput,
    ) -> Result<ListSubagentsOutput, cf_tool_runtime::ToolError> {
        let backend = backend_from_ctx(&ctx).await?;
        let parent_session_id = parent_session_id_from_ctx(&ctx).await?;
        let listing = backend
            .backend()
            .list_subagents(&parent_session_id, None)
            .await;
        render_list(listing)
    }
}


// ---------------------------------------------------------------------------
// Stage 2: interrupt_subagent / wait_agent
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct InterruptSubagentInput {
    #[schemars(description = "Subagent id or name.")]
    pub subagent_id: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct InterruptSubagentOutput {
    pub success: bool,
    pub summary: String,
}
impl cf_tool_runtime::ToolOutput for InterruptSubagentOutput {}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct WaitAgentInput {
    /// Timeout in ms, 10000..=3600000 (default 30000).
    #[schemars(description = "Timeout 10000-3600000ms (default 30000).")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct WaitAgentOutput {
    pub success: bool,
    pub summary: String,
}
impl cf_tool_runtime::ToolOutput for WaitAgentOutput {}

pub fn render_interrupt_outcome(
    outcome: SubagentInterruptOutcome,
) -> Result<InterruptSubagentOutput, cf_tool_runtime::ToolError> {
    let (subagent_id, accepted, noop) = match outcome {
        SubagentInterruptOutcome::Accepted { subagent_id } => (subagent_id, true, false),
        SubagentInterruptOutcome::Noop { subagent_id } => (subagent_id, false, true),
        SubagentInterruptOutcome::NotFound => {
            return Err(err(
                "subagent_not_found",
                "subagent not found in this session scope",
            ));
        }
        SubagentInterruptOutcome::Unavailable => {
            return Err(err(
                "subagent_control_unavailable",
                "Subagent coordinator channel unavailable",
            ));
        }
    };
    let summary = serde_json::json!({
        "ok": true,
        "subagent_id": subagent_id,
        "accepted": accepted,
        "noop": noop,
    })
    .to_string();
    Ok(InterruptSubagentOutput {
        success: true,
        summary,
    })
}

pub const WAIT_AGENT_MIN_MS: u64 = 10_000;
pub const WAIT_AGENT_MAX_MS: u64 = 3_600_000;
pub const WAIT_AGENT_DEFAULT_MS: u64 = 30_000;

pub fn validate_wait_timeout(
    timeout_ms: Option<u64>,
) -> Result<u64, cf_tool_runtime::ToolError> {
    let ms = timeout_ms.unwrap_or(WAIT_AGENT_DEFAULT_MS);
    if !(WAIT_AGENT_MIN_MS..=WAIT_AGENT_MAX_MS).contains(&ms) {
        return Err(err(
            "wait_agent_invalid_timeout",
            format!(
                "timeout_ms must be between {WAIT_AGENT_MIN_MS} and {WAIT_AGENT_MAX_MS} (got {ms})"
            ),
        ));
    }
    Ok(ms)
}

pub fn render_wait_outcome(
    outcome: SubagentWaitInputOutcome,
) -> Result<WaitAgentOutput, cf_tool_runtime::ToolError> {
    let (timed_out, waited_ms) = match outcome {
        SubagentWaitInputOutcome::Input { waited_ms } => (false, waited_ms),
        SubagentWaitInputOutcome::TimedOut { waited_ms } => (true, waited_ms),
        SubagentWaitInputOutcome::Unavailable => {
            return Err(err(
                "subagent_control_unavailable",
                "Subagent coordinator channel unavailable",
            ));
        }
    };
    let summary = serde_json::json!({
        "ok": true,
        "timed_out": timed_out,
        "waited_ms": waited_ms,
    })
    .to_string();
    Ok(WaitAgentOutput {
        success: true,
        summary,
    })
}

#[derive(Debug, Default)]
pub struct InterruptSubagentTool;

impl crate::types::tool_metadata::ToolMetadata for InterruptSubagentTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Task
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Interrupt a running subagent's current turn (keeps its pending inbox)."
    }
    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }
    fn is_read_only(&self) -> bool {
        true
    }
}

impl cf_tool_runtime::Tool for InterruptSubagentTool {
    type Args = InterruptSubagentInput;
    type Output = InterruptSubagentOutput;
    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(INTERRUPT_SUBAGENT_TOOL_NAME).expect("valid tool id")
    }
    fn description(
        &self,
        _ctx: &::cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            INTERRUPT_SUBAGENT_TOOL_NAME,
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
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        input: InterruptSubagentInput,
    ) -> Result<InterruptSubagentOutput, cf_tool_runtime::ToolError> {
        let target = validate_target_input(&input.subagent_id)?;
        let parent_session_id = parent_session_id_from_ctx(&ctx).await?;
        let backend = backend_from_ctx(&ctx).await?;
        let outcome = backend
            .backend()
            .interrupt(&parent_session_id, &target)
            .await;
        render_interrupt_outcome(outcome)
    }
}

#[derive(Debug, Default)]
pub struct WaitAgentTool;

impl crate::types::tool_metadata::ToolMetadata for WaitAgentTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Task
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Wait for the next subagent inbox event (completion or agent message) up to timeout_ms (10000-3600000, default 30000)."
    }
    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }
    fn is_read_only(&self) -> bool {
        true
    }
}

impl cf_tool_runtime::Tool for WaitAgentTool {
    type Args = WaitAgentInput;
    type Output = WaitAgentOutput;
    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(WAIT_AGENT_TOOL_NAME).expect("valid tool id")
    }
    fn description(
        &self,
        _ctx: &::cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            WAIT_AGENT_TOOL_NAME,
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
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        input: WaitAgentInput,
    ) -> Result<WaitAgentOutput, cf_tool_runtime::ToolError> {
        let timeout_ms = validate_wait_timeout(input.timeout_ms)?;
        let parent_session_id = parent_session_id_from_ctx(&ctx).await?;
        let backend = backend_from_ctx(&ctx).await?;
        let outcome = backend
            .backend()
            .wait_input(&parent_session_id, timeout_ms)
            .await;
        render_wait_outcome(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::implementations::qidi_build::task::types::SubagentSummary;
    use crate::implementations::qidi_build::task::backend::{ChannelBackend, SubagentBackend};
    use crate::types::resources::Resources;
    use crate::types::tool_metadata::ToolMetadata;
    use cf_tool_runtime::Tool;

    fn error_code(e: &cf_tool_runtime::ToolError) -> String {
        e.details
            .as_ref()
            .and_then(|d| d.get("code"))
            .and_then(|c| c.as_str())
            .unwrap_or_default()
            .to_string()
    }

    fn ctx_with_backend(resource: Option<SubagentBackendResource>, sid: &str) -> cf_tool_runtime::ToolCallContext {
        let mut resources = Resources::new();
        if let Some(resource) = resource {
            resources.insert(resource);
        }
        resources.insert(SessionIdResource(sid.to_string()));
        crate::types::tool_metadata::test_ctx(resources.into_shared())
    }

    #[test]
    fn tool_ids_namespace_kind_and_caps() {
        let send = SendSubagentMessageTool;
        let list = ListSubagentsTool;
        assert_eq!(send.id().as_str(), "send_subagent_message");
        assert_eq!(list.id().as_str(), "list_subagents");
        assert_eq!(send.kind(), ToolKind::Task);
        assert_eq!(list.kind(), ToolKind::Task);
        assert_eq!(send.tool_namespace(), ToolNamespace::QidiBuild);
        assert_eq!(list.tool_namespace(), ToolNamespace::QidiBuild);
        let caps = send.capabilities();
        assert!(caps.is_read_only);
        assert_eq!(caps.tool_scope, Some(cf_tool_protocol::ToolScope::Read));
        let caps = list.capabilities();
        assert!(caps.is_read_only);
        assert_eq!(caps.tool_scope, Some(cf_tool_protocol::ToolScope::Read));
    }

    #[test]
    fn input_validation_rejects_empty_and_preserves_chinese() {
        let e = validate_subagent_id("  ").unwrap_err();
        assert_eq!(error_code(&e), "subagent_id_empty");
        let e = validate_message("\n\t ").unwrap_err();
        assert_eq!(error_code(&e), "subagent_message_empty");
        assert_eq!(validate_subagent_id("  sa-1 ").unwrap(), "sa-1");
        assert_eq!(
            validate_message("  请先修复 A 并补齐测试\n").unwrap(),
            "请先修复 A 并补齐测试"
        );
    }

    #[test]
    fn render_outcomes_contract() {
        let out = render_send_outcome(SubagentMessageOutcome::Delivered {
            subagent_id: "sa-1".into(),
            status: "running".into(),
            message_id: "msg-1".into(),
        })
        .expect("delivered");
        let v: serde_json::Value = serde_json::from_str(&out.summary).expect("json");
        assert_eq!(v["ok"], serde_json::json!(true));
        assert_eq!(v["subagent_id"], "sa-1");
        assert_eq!(v["status"], "running");
        assert_eq!(v["delivery"], "steer");
        assert_eq!(v["message_id"], "msg-1");

        let e = render_send_outcome(SubagentMessageOutcome::NotRunning {
            subagent_id: "sa-2".into(),
            status: "completed".into(),
        })
        .unwrap_err();
        assert_eq!(error_code(&e), "subagent_not_running");
        assert!(e.detail.contains("resume_from"), "detail={}", e.detail);
        assert!(e.detail.contains("sa-2"));

        let e = render_send_outcome(SubagentMessageOutcome::NotRunning {
            subagent_id: "sa-3".into(),
            status: "initializing".into(),
        })
        .unwrap_err();
        assert_eq!(error_code(&e), "subagent_not_running");
        assert!(!e.detail.contains("resume_from"));

        let e = render_send_outcome(SubagentMessageOutcome::NotFound).unwrap_err();
        assert_eq!(error_code(&e), "subagent_not_found");
        let e = render_send_outcome(SubagentMessageOutcome::Unavailable).unwrap_err();
        assert_eq!(error_code(&e), "subagent_control_unavailable");
        let e = render_send_outcome(SubagentMessageOutcome::SelfSendForbidden {
            subagent_id: "sa-1".into(),
        })
        .unwrap_err();
        assert_eq!(error_code(&e), "subagent_self_send_forbidden");
        let out = render_send_outcome(SubagentMessageOutcome::RouteToRoot {
            root_session_id: "root-1".into(),
            sender_name: "alpha".into(),
            text: "hi".into(),
            message_id: "msg-9".into(),
        })
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out.summary).unwrap();
        assert_eq!(v["subagent_id"], "root-1");
        assert_eq!(v["message_id"], "msg-9");
    }

    #[test]
    fn render_list_sorts_and_serializes() {
        let out = render_list(SubagentListOutcome {
            running: 1,
            limit: 10,
            subagents: vec![
                SubagentSummary {
                    subagent_id: "sa-b".into(),
                    name: None,
                    status: "completed".into(),
                    description: "second".into(),
                    subagent_type: "general-purpose".into(),
                },
                SubagentSummary {
                    subagent_id: "sa-a".into(),
                    name: Some("reviewer".into()),
                    status: "running".into(),
                    description: "first".into(),
                    subagent_type: "explore".into(),
                },
            ],
        })
        .expect("list");
        let v: serde_json::Value = serde_json::from_str(&out.summary).expect("json");
        assert_eq!(v["ok"], serde_json::json!(true));
        assert_eq!(v["root"]["name"], "main");
        assert_eq!(v["root"]["status"], "running");
        assert_eq!(v["capacity"]["running"], 1);
        assert_eq!(v["capacity"]["limit"], 10);
        assert_eq!(v["capacity"]["scope"], "global");
        let rows = v["subagents"].as_array().expect("array");
        assert_eq!(rows[0]["subagent_id"], "sa-a");
        assert_eq!(rows[0]["name"], "reviewer");
        assert_eq!(rows[0]["status"], "running");
        assert_eq!(rows[1]["subagent_id"], "sa-b");
        assert_eq!(rows[1]["subagent_type"], "general-purpose");
    }

    /// Spawn a tiny responder that mimics the coordinator drain arm
    /// (Delivered for "sa-live", NotRunning(completed) for "sa-done",
    /// NotFound otherwise; ListSubagents returns one running row).
    fn spawn_fake_coordinator() -> (
        tokio::sync::mpsc::UnboundedSender<crate::implementations::qidi_build::task::types::SubagentEvent>,
        tokio::task::JoinHandle<()>,
    ) {
        use crate::implementations::qidi_build::task::types::SubagentEvent;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SubagentEvent>();
        let handle = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                match event {
                    SubagentEvent::SendMessage(req) => {
                        let outcome = match req.subagent_id.as_str() {
                            "sa-live" => SubagentMessageOutcome::Delivered {
                                subagent_id: "sa-live".into(),
                                status: "running".into(),
                                message_id: "msg-test-1".into(),
                            },
                            "sa-done" => SubagentMessageOutcome::NotRunning {
                                subagent_id: "sa-done".into(),
                                status: "completed".into(),
                            },
                            _ => SubagentMessageOutcome::NotFound,
                        };
                        let _ = req.respond_to.send(outcome);
                    }
                    SubagentEvent::ListSubagents(req) => {
                        let listing = if req.parent_session_id == "sess-1" {
                            SubagentListOutcome {
                                subagents: vec![SubagentSummary {
                                    subagent_id: "sa-live".into(),
                                    name: Some("probe".into()),
                                    status: "running".into(),
                                    description: "probe".into(),
                                    subagent_type: "explore".into(),
                                }],
                                running: 1,
                                limit: 10,
                            }
                        } else {
                            SubagentListOutcome::default()
                        };
                        let _ = req.respond_to.send(listing);
                    }
                    _ => {}
                }
            }
        });
        (tx, handle)
    }

    #[tokio::test]
    async fn send_tool_roundtrips_through_real_channel_backend() {
        let (tx, handle) = spawn_fake_coordinator();
        let backend = SubagentBackendResource(std::sync::Arc::new(ChannelBackend::new(tx)));
        let ctx = ctx_with_backend(Some(backend), "sess-1");
        let out = SendSubagentMessageTool
            .run(
                ctx,
                SendSubagentMessageInput {
                    subagent_id: "sa-live".into(),
                    message: "请先补测试".into(),
                },
            )
            .await
            .expect("send ok");
        let v: serde_json::Value = serde_json::from_str(&out.summary).expect("json");
        assert_eq!(v["subagent_id"], "sa-live");
        assert_eq!(v["delivery"], "steer");
        assert_eq!(v["message_id"], "msg-test-1");
        handle.abort();
    }

    #[tokio::test]
    async fn send_tool_finished_target_points_at_resume_from() {
        let (tx, handle) = spawn_fake_coordinator();
        let backend = SubagentBackendResource(std::sync::Arc::new(ChannelBackend::new(tx)));
        let ctx = ctx_with_backend(Some(backend), "sess-1");
        let err = SendSubagentMessageTool
            .run(
                ctx,
                SendSubagentMessageInput {
                    subagent_id: "sa-done".into(),
                    message: "continue".into(),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error_code(&err), "subagent_not_running");
        assert!(err.detail.contains("resume_from"), "detail={}", err.detail);
        handle.abort();
    }

    #[tokio::test]
    async fn list_tool_roundtrips_through_real_channel_backend() {
        let (tx, handle) = spawn_fake_coordinator();
        let backend = SubagentBackendResource(std::sync::Arc::new(ChannelBackend::new(tx)));
        let ctx = ctx_with_backend(Some(backend), "sess-1");
        let out = ListSubagentsTool.run(ctx, ListSubagentsInput {}).await.expect("list ok");
        let v: serde_json::Value = serde_json::from_str(&out.summary).expect("json");
        assert_eq!(v["subagents"][0]["subagent_id"], "sa-live");
        assert_eq!(v["subagents"][0]["name"], "probe");
        assert_eq!(v["subagents"][0]["status"], "running");
        assert_eq!(v["capacity"]["running"], 1);
        assert_eq!(v["root"]["name"], "main");
        // Different parent session => empty list (parent scoping preserved).
        let (tx2, handle2) = spawn_fake_coordinator();
        let backend2 = SubagentBackendResource(std::sync::Arc::new(ChannelBackend::new(tx2)));
        let ctx2 = ctx_with_backend(Some(backend2), "sess-other");
        let out2 = ListSubagentsTool.run(ctx2, ListSubagentsInput {}).await.expect("list ok");
        let v2: serde_json::Value = serde_json::from_str(&out2.summary).expect("json");
        assert_eq!(v2["subagents"].as_array().expect("array").len(), 0);
        handle.abort();
        handle2.abort();
    }

    #[tokio::test]
    async fn send_tool_rejects_invalid_target_name_with_stable_code() {
        let ctx = ctx_with_backend(None, "sess-1");
        let err = SendSubagentMessageTool
            .run(
                ctx,
                SendSubagentMessageInput {
                    subagent_id: "Bad Name".into(),
                    message: "hi".into(),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error_code(&err), "subagent_name_invalid");
        let err2 = SendSubagentMessageTool
            .run(
                ctx_with_backend(None, "sess-1"),
                SendSubagentMessageInput {
                    subagent_id: "main".into(),
                    message: "hi".into(),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error_code(&err2), "subagent_name_invalid");
    }

    #[tokio::test]
    async fn missing_backend_resource_reports_unavailable() {
        let ctx = ctx_with_backend(None, "sess-1");
        let err = ListSubagentsTool
            .run(ctx, ListSubagentsInput {})
            .await
            .unwrap_err();
        assert_eq!(error_code(&err), "subagent_control_unavailable");
    }

    #[tokio::test]
    async fn backend_trait_methods_work_over_channel() {
        // Directly exercise ChannelBackend::{send_message, list_subagents}
        // (the shipped trait impl) rather than only the tool wrapper.
        let (tx, handle) = spawn_fake_coordinator();
        let backend = ChannelBackend::new(tx);
        let outcome = backend.send_message("sess-1", "sa-live", "hi").await;
        assert_eq!(
            outcome,
            SubagentMessageOutcome::Delivered {
                subagent_id: "sa-live".into(),
                status: "running".into(),
                message_id: "msg-test-1".into(),
            }
        );
        let listing = backend.list_subagents("sess-1", None).await;
        assert_eq!(listing.subagents.len(), 1);
        assert_eq!(listing.subagents[0].subagent_id, "sa-live");
        assert_eq!(listing.running, 1);
        assert_eq!(listing.limit, 10);
        handle.abort();
    }

    #[test]
    fn interrupt_and_wait_contract_and_timeout_bounds() {
        assert_eq!(
            InterruptSubagentTool.id().as_str(),
            "interrupt_subagent"
        );
        assert_eq!(WaitAgentTool.id().as_str(), "wait_agent");
        assert!(validate_wait_timeout(None).is_ok());
        assert!(validate_wait_timeout(Some(10_000)).is_ok());
        assert!(validate_wait_timeout(Some(3_600_000)).is_ok());
        let e = validate_wait_timeout(Some(9_999)).unwrap_err();
        assert_eq!(error_code(&e), "wait_agent_invalid_timeout");
        let e = validate_wait_timeout(Some(3_600_001)).unwrap_err();
        assert_eq!(error_code(&e), "wait_agent_invalid_timeout");
        let out = render_interrupt_outcome(SubagentInterruptOutcome::Accepted {
            subagent_id: "sa-1".into(),
        })
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out.summary).unwrap();
        assert_eq!(v["accepted"], true);
        assert_eq!(v["noop"], false);
        let out = render_interrupt_outcome(SubagentInterruptOutcome::Noop {
            subagent_id: "sa-1".into(),
        })
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out.summary).unwrap();
        assert_eq!(v["noop"], true);
        let out = render_wait_outcome(SubagentWaitInputOutcome::TimedOut { waited_ms: 42 }).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out.summary).unwrap();
        assert_eq!(v["timed_out"], true);
        assert_eq!(v["waited_ms"], 42);
    }

    #[tokio::test]
    async fn interrupt_and_wait_tools_roundtrip_through_channel_backend() {
        use crate::implementations::qidi_build::task::types::SubagentEvent;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SubagentEvent>();
        let handle = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    SubagentEvent::Interrupt(req) => {
                        assert_eq!(req.parent_session_id, "sess-1");
                        let _ = req.respond_to.send(SubagentInterruptOutcome::Accepted {
                            subagent_id: req.subagent_id,
                        });
                    }
                    SubagentEvent::WaitInput(req) => {
                        assert_eq!(req.parent_session_id, "sess-1");
                        assert_eq!(req.timeout_ms, 30_000);
                        let _ = req
                            .respond_to
                            .send(SubagentWaitInputOutcome::Input { waited_ms: 12 });
                    }
                    _ => {}
                }
            }
        });
        let backend = SubagentBackendResource(std::sync::Arc::new(ChannelBackend::new(tx)));
        let out = InterruptSubagentTool
            .run(
                ctx_with_backend(Some(backend.clone()), "sess-1"),
                InterruptSubagentInput {
                    subagent_id: "sa-1".into(),
                },
            )
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out.summary).unwrap();
        assert_eq!(v["accepted"], true);
        let out = WaitAgentTool
            .run(
                ctx_with_backend(Some(backend), "sess-1"),
                WaitAgentInput { timeout_ms: None },
            )
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out.summary).unwrap();
        assert_eq!(v["timed_out"], false);
        assert_eq!(v["waited_ms"], 12);
        let err = WaitAgentTool
            .run(
                ctx_with_backend(None, "sess-1"),
                WaitAgentInput {
                    timeout_ms: Some(1),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error_code(&err), "wait_agent_invalid_timeout");
        handle.abort();
    }

}
