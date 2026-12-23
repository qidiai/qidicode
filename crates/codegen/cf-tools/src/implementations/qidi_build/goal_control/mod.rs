//! `create_goal` / `get_goal` — model-driven goal-mode entry + read-only
//! status peek (spec 2026-12-21 T3).
//!
//! Both tools share ONE channel (`GoalControlHandle`) into the session
//! actor: each call posts a `GoalControlRequest` paired with a
//! `oneshot::Sender<GoalControlAck>` and blocks on the ack, so the
//! model's tool reply reflects the real runtime verdict (created /
//! snapshot / rejection with stable error code), not an optimistic
//! instant success. Future goal-control tools only add a
//! `GoalControlRequest` variant + tool wrapper — no new channel.

use crate::types::requirements::{Expr, ToolRequirement};
use crate::types::tool::{ToolKind, ToolNamespace};

pub use crate::types::slash_commands::{CREATE_GOAL_TOOL_NAME, GET_GOAL_TOOL_NAME};

/// Max accepted objective length (chars, after trim). Matches the
/// session-actor defensive cap.
pub const GOAL_OBJECTIVE_MAX_CHARS: usize = 4000;

// ---------------------------------------------------------------------------
// Input schemas
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CreateGoalInput {
    #[schemars(
        description = "The user's objective, VERBATIM in their own language (do not translate or reword)."
    )]
    pub objective: String,
}

/// Empty input for `get_goal` (no parameters).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct GetGoalInput {}

// ---------------------------------------------------------------------------
// Channel types — inserted into Resources, read by SessionActor
// ---------------------------------------------------------------------------

/// Read-only goal snapshot the actor serializes into acks. Field names
/// are the model-facing compact-JSON contract (spec T3 §1): snake_case
/// status/phase wire strings.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GoalSnapshot {
    pub id: String,
    pub objective: String,
    pub status: String,
    pub phase: String,
    pub total_worker_rounds: u32,
    pub total_verify_rounds: u32,
}

/// Outcome of a goal-control call as delivered by the session actor.
#[derive(Debug)]
pub enum GoalControlAck {
    /// `Create` accepted; a fresh Active goal exists.
    Created(GoalSnapshot),
    /// `Get` resolved: `Some` snapshot, or `None` when no goal exists.
    Snapshot(Option<GoalSnapshot>),
    /// Rejected; `kind` is the stable `ToolError` code, `detail` the
    /// model-facing message.
    Rejected { kind: &'static str, detail: String },
}

/// Item posted across the goal-control channel: the request paired with
/// the oneshot the tool awaits for its reply.
pub type GoalControlEnvelope = (
    GoalControlRequest,
    tokio::sync::oneshot::Sender<GoalControlAck>,
);

/// Request posted to the session actor's goal-control drainer.
#[derive(Debug)]
pub enum GoalControlRequest {
    Create { objective: String },
    Get,
}

/// Handle for the goal-control tools to send requests to the session.
/// Inserted into Resources as an ephemeral (non-serialized) resource.
pub struct GoalControlHandle(pub tokio::sync::mpsc::UnboundedSender<GoalControlEnvelope>);

impl std::fmt::Debug for GoalControlHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoalControlHandle").finish()
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Trim + validate an objective BEFORE the channel hop (mirrors the
/// actor's defensive checks). Returns the trimmed objective on success.
pub fn validate_objective(objective: &str) -> Result<String, cf_tool_runtime::ToolError> {
    let trimmed = objective.trim();
    if trimmed.is_empty() {
        return Err(cf_tool_runtime::ToolError::custom(
            "goal_objective_empty",
            "objective must not be empty — pass the user's objective text verbatim",
        ));
    }
    if trimmed.chars().count() > GOAL_OBJECTIVE_MAX_CHARS {
        return Err(cf_tool_runtime::ToolError::custom(
            "goal_objective_too_long",
            format!(
                "objective exceeds {GOAL_OBJECTIVE_MAX_CHARS} chars (got {})",
                trimmed.chars().count()
            ),
        ));
    }
    Ok(trimmed.to_string())
}

/// Serialize a snapshot as the model-facing compact-JSON fragment
/// `{"id":...,"objective":...,"status":...,"phase":...,"total_worker_rounds":N,"total_verify_rounds":M}`.
/// Field order matches the spec contract (id, objective, status, phase,
/// rounds). Returns the JSON object text; callers wrap it.
pub fn snapshot_to_json(snapshot: &GoalSnapshot) -> Result<String, cf_tool_runtime::ToolError> {
    #[derive(serde::Serialize)]
    struct Ordered<'a> {
        id: &'a str,
        objective: &'a str,
        status: &'a str,
        phase: &'a str,
        total_worker_rounds: u32,
        total_verify_rounds: u32,
    }
    serde_json::to_string(&Ordered {
        id: &snapshot.id,
        objective: &snapshot.objective,
        status: &snapshot.status,
        phase: &snapshot.phase,
        total_worker_rounds: snapshot.total_worker_rounds,
        total_verify_rounds: snapshot.total_verify_rounds,
    })
    .map_err(|e| {
        cf_tool_runtime::ToolError::custom(
            "goal_control_no_ack",
            format!("goal snapshot failed to serialize: {e}"),
        )
    })
}

/// Send a request over the goal-control channel and await the ack.
async fn send_and_await(
    ctx: &cf_tool_runtime::ToolCallContext,
    request: GoalControlRequest,
) -> Result<GoalControlAck, cf_tool_runtime::ToolError> {
    use crate::types::tool_metadata::shared_resources;
    let resources = shared_resources(ctx)?;

    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel::<GoalControlAck>();
    // Clone the sender out so we don't hold the resources mutex across
    // the channel write.
    let sender = {
        let res = resources.lock().await;
        res.get::<GoalControlHandle>()
            .ok_or_else(|| {
                cf_tool_runtime::ToolError::custom(
                    "goal_control_harness_disabled",
                    "Goal control is not available in this session (GoalControlHandle not \
                     registered)",
                )
            })?
            .0
            .clone()
    };
    sender.send((request, ack_tx)).map_err(|_| {
        cf_tool_runtime::ToolError::custom(
            "goal_channel_closed",
            "Goal control channel closed — the session may be shutting down",
        )
    })?;

    // Block the tool reply on the actor's verdict-aware ack. An `Err`
    // means the actor dropped the sender without responding (harness
    // bug) — surface a loud tool error, never a fake success.
    ack_rx.await.map_err(|_| {
        tracing::warn!(
            "goal_control: actor dropped ack oneshot without responding — surfacing as tool \
             error"
        );
        cf_tool_runtime::ToolError::custom(
            "goal_control_no_ack",
            "Goal-control harness dropped the response channel before producing an ack. \
             This is a harness-side bug; the goal was NOT changed by this call.",
        )
    })
}

/// Map a [`GoalControlAck`] rejection to the model-facing tool error.
fn reject_to_error(kind: &'static str, detail: String) -> cf_tool_runtime::ToolError {
    cf_tool_runtime::ToolError::custom(kind, detail)
}

// ---------------------------------------------------------------------------
// Output types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CreateGoalOutput {
    pub success: bool,
    /// Compact JSON: `{"ok":true,"goal":{...},"hint":"..."}`
    pub summary: String,
}

impl cf_tool_runtime::ToolOutput for CreateGoalOutput {}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct GetGoalOutput {
    pub success: bool,
    /// Compact JSON: `{"goal":{...}}` or `{"goal":null}` (no `hint`).
    pub summary: String,
}

impl cf_tool_runtime::ToolOutput for GetGoalOutput {}

// ---------------------------------------------------------------------------
// create_goal
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct CreateGoalTool;

impl crate::types::tool_metadata::ToolMetadata for CreateGoalTool {
    fn kind(&self) -> ToolKind {
        ToolKind::GoalUpdate
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        "Call when the user directly gives a clear multi-step or sustained objective in ANY \
         language (incl. Chinese) and no goal is active; never for simple Q&A. Keep `objective` \
         verbatim in the user's language."
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }
}

impl cf_tool_runtime::Tool for CreateGoalTool {
    type Args = CreateGoalInput;
    type Output = CreateGoalOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(CREATE_GOAL_TOOL_NAME).expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &::cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            CREATE_GOAL_TOOL_NAME,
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

    #[tracing::instrument(name = "new_tool.create_goal", skip_all)]
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        input: CreateGoalInput,
    ) -> Result<CreateGoalOutput, cf_tool_runtime::ToolError> {
        // Validate before the channel hop so empty/oversized objectives
        // never reach the actor.
        let objective = validate_objective(&input.objective)?;
        let ack = send_and_await(&ctx, GoalControlRequest::Create { objective }).await?;
        render_create_ack(ack)
    }
}

/// Create hint — the model-facing guidance carried INSIDE the JSON
/// (the spec's output contract), not as stray prose.
const CREATE_GOAL_HINT: &str = "Goal active. Continue working in this turn; use \
                              update_goal(completed=true) only when verified.";

/// Map a [`GoalControlAck`] to the `create_goal` tool result. The
/// summary is always valid compact JSON on success (no non-JSON text).
pub fn render_create_ack(
    ack: GoalControlAck,
) -> Result<CreateGoalOutput, cf_tool_runtime::ToolError> {
    match ack {
        GoalControlAck::Created(snapshot) => {
            let goal_json = snapshot_to_json(&snapshot)?;
            let summary =
                format!(r#"{{"ok":true,"goal":{goal_json},"hint":"{CREATE_GOAL_HINT}"}}"#);
            Ok(CreateGoalOutput {
                success: true,
                summary,
            })
        }
        GoalControlAck::Snapshot(None) => Err(reject_to_error(
            "goal_control_no_ack",
            "create_goal resolved without a goal snapshot (harness bug)".to_string(),
        )),
        GoalControlAck::Snapshot(Some(_)) => Err(reject_to_error(
            "goal_control_no_ack",
            "create_goal unexpectedly returned a pre-existing goal snapshot".to_string(),
        )),
        GoalControlAck::Rejected { kind, detail } => Err(reject_to_error(kind, detail)),
    }
}

// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct GetGoalTool;

impl crate::types::tool_metadata::ToolMetadata for GetGoalTool {
    fn kind(&self) -> ToolKind {
        ToolKind::GoalUpdate
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        "Read the current goal state. Returns a compact JSON snapshot (status, phase, round \
         counts), or `{\"goal\":null}` when no goal exists."
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }
}

impl cf_tool_runtime::Tool for GetGoalTool {
    type Args = GetGoalInput;
    type Output = GetGoalOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(GET_GOAL_TOOL_NAME).expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &::cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            GET_GOAL_TOOL_NAME,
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

    #[tracing::instrument(name = "new_tool.get_goal", skip_all)]
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        _input: GetGoalInput,
    ) -> Result<GetGoalOutput, cf_tool_runtime::ToolError> {
        let ack = send_and_await(&ctx, GoalControlRequest::Get).await?;
        render_get_ack(ack)
    }
}

/// Map a [`GoalControlAck`] to the `get_goal` tool result. The summary
/// is always valid compact JSON (`{"goal":...}`), never containing a
/// `hint` field (spec contract).
pub fn render_get_ack(ack: GoalControlAck) -> Result<GetGoalOutput, cf_tool_runtime::ToolError> {
    match ack {
        GoalControlAck::Snapshot(Some(snapshot)) => {
            let goal_json = snapshot_to_json(&snapshot)?;
            Ok(GetGoalOutput {
                success: true,
                summary: format!(r#"{{"goal":{goal_json}}}"#),
            })
        }
        GoalControlAck::Snapshot(None) => Ok(GetGoalOutput {
            success: true,
            summary: r#"{"goal":null}"#.to_string(),
        }),
        GoalControlAck::Created(snapshot) => {
            // A `Created` ack on a Get is a harness inconsistency; render
            // it as a snapshot read rather than pretending the read
            // created anything.
            let goal_json = snapshot_to_json(&snapshot)?;
            Ok(GetGoalOutput {
                success: true,
                summary: format!(r#"{{"goal":{goal_json}}}"#),
            })
        }
        GoalControlAck::Rejected { kind, detail } => Err(reject_to_error(kind, detail)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::tool_metadata::ToolMetadata;
    use cf_tool_runtime::Tool;

    #[test]
    fn tool_ids_and_metadata() {
        let create = CreateGoalTool;
        let get = GetGoalTool;
        assert_eq!(create.id().as_str(), "qidi_build:CreateGoal");
        assert_eq!(get.id().as_str(), "qidi_build:GetGoal");
        assert_eq!(create.kind(), ToolKind::GoalUpdate);
        assert_eq!(get.kind(), ToolKind::GoalUpdate);
        assert_eq!(create.tool_namespace(), ToolNamespace::QidiBuild);
        assert_eq!(get.tool_namespace(), ToolNamespace::QidiBuild);
    }

    #[test]
    fn create_caps_are_read_only() {
        use cf_tool_protocol::ToolScope;
        let caps = CreateGoalTool.capabilities();
        assert!(caps.is_read_only);
        assert_eq!(caps.tool_scope, Some(ToolScope::Read));
        let caps = GetGoalTool.capabilities();
        assert!(caps.is_read_only);
        assert_eq!(caps.tool_scope, Some(ToolScope::Read));
    }

    /// Stable code extracted from a `ToolError::custom(code, ..)` error.
    fn error_code(err: &cf_tool_runtime::ToolError) -> String {
        err.details
            .as_ref()
            .and_then(|d| d.get("code"))
            .and_then(|c| c.as_str())
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn objective_empty_rejected() {
        let err = validate_objective("   ").unwrap_err();
        assert_eq!(error_code(&err), "goal_objective_empty");
        let err = validate_objective("").unwrap_err();
        assert_eq!(error_code(&err), "goal_objective_empty");
    }

    #[test]
    fn objective_too_long_rejected() {
        let long = "x".repeat(GOAL_OBJECTIVE_MAX_CHARS + 1);
        let err = validate_objective(&long).unwrap_err();
        assert_eq!(error_code(&err), "goal_objective_too_long");
        // Boundary: exactly 4000 chars passes.
        let ok = validate_objective(&"x".repeat(GOAL_OBJECTIVE_MAX_CHARS)).expect("4000 ok");
        assert_eq!(ok.chars().count(), GOAL_OBJECTIVE_MAX_CHARS);
    }

    #[test]
    fn objective_trim_preserves_verbatim_chinese() {
        let trimmed =
            validate_objective("  帮我把订单模块修复，并补齐测试直到全部通过\n").expect("ok");
        assert_eq!(trimmed, "帮我把订单模块修复，并补齐测试直到全部通过");
        // Internal whitespace / punctuation untouched.
        let trimmed = validate_objective("修复 A 并 补齐 B").expect("ok");
        assert_eq!(trimmed, "修复 A 并 补齐 B");
    }

    fn sample_snapshot() -> GoalSnapshot {
        GoalSnapshot {
            id: "goal-1".to_string(),
            objective: "把订单模块修复并补齐测试".to_string(),
            status: "active".to_string(),
            phase: "idle".to_string(),
            total_worker_rounds: 2,
            total_verify_rounds: 1,
        }
    }

    #[test]
    fn create_ack_summary_is_valid_compact_json() {
        let out = render_create_ack(GoalControlAck::Created(sample_snapshot())).expect("ok");
        let value: serde_json::Value = serde_json::from_str(&out.summary).expect("valid JSON");
        assert_eq!(value["ok"], serde_json::json!(true));
        assert_eq!(value["goal"]["id"], "goal-1");
        assert_eq!(value["goal"]["objective"], "把订单模块修复并补齐测试");
        assert_eq!(value["goal"]["status"], "active");
        assert_eq!(value["goal"]["phase"], "idle");
        assert_eq!(value["goal"]["total_worker_rounds"], 2);
        assert_eq!(value["goal"]["total_verify_rounds"], 1);
        assert_eq!(value["hint"], CREATE_GOAL_HINT);
        assert!(value["hint"].as_str().unwrap().contains("update_goal(completed=true)"));
        // No non-JSON text glued around the object.
        assert!(out.summary.starts_with('{'));
        assert!(out.summary.ends_with('}'));
    }

    #[test]
    fn create_ack_rejected_maps_error_code() {
        let err = render_create_ack(GoalControlAck::Rejected {
            kind: "goal_create_already_exists",
            detail: "active goal exists".to_string(),
        })
        .unwrap_err();
        assert_eq!(error_code(&err), "goal_create_already_exists");
    }

    #[test]
    fn get_ack_with_goal_is_valid_json_without_hint() {
        let out = render_get_ack(GoalControlAck::Snapshot(Some(sample_snapshot()))).expect("ok");
        let value: serde_json::Value = serde_json::from_str(&out.summary).expect("valid JSON");
        assert!(value.get("hint").is_none());
        assert_eq!(value["goal"]["status"], "active");
        assert_eq!(value["goal"]["objective"], "把订单模块修复并补齐测试");
    }

    #[test]
    fn get_ack_no_goal_is_null_json() {
        let out = render_get_ack(GoalControlAck::Snapshot(None)).expect("ok");
        assert_eq!(out.summary, r#"{"goal":null}"#);
        let value: serde_json::Value = serde_json::from_str(&out.summary).expect("valid JSON");
        assert!(value["goal"].is_null());
    }

    #[test]
    fn create_description_mentions_multilanguage_and_no_qa() {
        let desc = CreateGoalTool.description_template();
        assert!(desc.contains("multi-step"));
        assert!(desc.contains("Chinese"));
        assert!(desc.contains("verbatim"));
        assert!(desc.contains("Q&A"));
    }
}
