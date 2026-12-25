//! Model-facing blackboard tools.

use cf_tool_runtime::{ListToolsContext, Tool, ToolCallContext, ToolError};
use cf_tool_types::ToolDescription;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::types::tool_metadata::ToolMetadata;
use crate::types::tool::{ToolKind, ToolNamespace};

use super::{
    BLACKBOARD_DIFF_TOOL_NAME, BLACKBOARD_LIST_TOOL_NAME, BLACKBOARD_MERGE_TOOL_NAME,
    BLACKBOARD_READ_TOOL_NAME, BLACKBOARD_ROLLBACK_TOOL_NAME, BLACKBOARD_SEARCH_TOOL_NAME,
    BLACKBOARD_WRITE_TOOL_NAME, BlackboardAccess, BlackboardHandle, BlackboardKind,
    BlackboardStatus, BlackboardStore, BlackboardWriteInput,
};

async fn shared_access(ctx: &ToolCallContext) -> Result<BlackboardAccess, ToolError> {
    let resources = crate::types::tool_metadata::shared_resources(ctx)?;
    let res = resources.lock().await;
    let handle = res.get::<BlackboardHandle>().ok_or_else(|| {
        ToolError::custom(
            "blackboard_not_active",
            "No active goal blackboard (BlackboardHandle not registered)",
        )
    })?;
    handle.get().ok_or_else(|| {
        ToolError::custom(
            "blackboard_not_active",
            "No active goal blackboard (goal mode is not active in this session)",
        )
    })
}

fn require_main(access: &BlackboardAccess, tool: &str) -> Result<(), ToolError> {
    if !access.is_main() {
        return Err(ToolError::custom(
            "blackboard_main_only",
            format!("{tool} is only available to the main agent; subagents can only use their own branch"),
        ));
    }
    Ok(())
}

fn require_writable(access: &BlackboardAccess) -> Result<(), ToolError> {
    if access.read_only {
        return Err(ToolError::custom(
            "blackboard_read_only",
            "The goal blackboard is read-only in the current goal state",
        ));
    }
    Ok(())
}

fn author_name(access: &BlackboardAccess) -> String {
    match &access.role {
        super::BlackboardRole::Main { .. } => "main".to_string(),
        super::BlackboardRole::Subagent { branch_id, .. } => branch_id.clone(),
    }
}

fn map_err(e: super::BlackboardError) -> ToolError {
    let code = match &e {
        super::BlackboardError::InvalidBranch(_) => "blackboard_invalid_branch",
        super::BlackboardError::BranchNotFound(_) => "blackboard_branch_not_found",
        super::BlackboardError::InvalidKey(_) => "blackboard_invalid_key",
        super::BlackboardError::TooLarge(_) => "blackboard_too_large",
        super::BlackboardError::LimitExceeded(_) => "blackboard_limit_exceeded",
        super::BlackboardError::Corrupted(_) => "blackboard_corrupted",
        super::BlackboardError::PermissionDenied(_) => "blackboard_permission_denied",
        super::BlackboardError::NotFound(_) => "blackboard_not_found",
        super::BlackboardError::Io(_) | super::BlackboardError::Json(_) => "blackboard_io_error",
    };
    ToolError::custom(code, e.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlackboardOutput(pub Value);

impl cf_tool_runtime::ToolOutput for BlackboardOutput {}

fn ok_output(value: Value) -> BlackboardOutput {
    BlackboardOutput(value)
}

// ---------------------------------------------------------------------------
// blackboard_write
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BlackboardWriteArgs {
    #[schemars(description = "Unique entry key; writing an existing key updates it.")]
    pub key: String,
    #[schemars(description = "Entry category: finding, decision, todo, evidence, risk, or gap.")]
    #[serde(default = "default_kind")]
    pub kind: BlackboardKind,
    #[schemars(description = "Entry status: open, verified, resolved, or stale.")]
    #[serde(default = "default_status")]
    pub status: BlackboardStatus,
    #[schemars(description = "Short conclusion (max 4096 bytes). Store large artifacts as file paths in refs.")]
    pub body: String,
    #[schemars(description = "Optional references: related keys or file paths.")]
    #[serde(default)]
    pub refs: Vec<String>,
}

fn default_kind() -> BlackboardKind {
    BlackboardKind::Finding
}
fn default_status() -> BlackboardStatus {
    BlackboardStatus::Open
}

#[derive(Debug, Default)]
pub struct BlackboardWriteTool;

impl ToolMetadata for BlackboardWriteTool {
    fn kind(&self) -> ToolKind {
        ToolKind::BlackboardWrite
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Write or update an entry in the goal-scoped shared blackboard. Subagents write to their own branch; the main agent writes to the main branch."
    }
}

impl Tool for BlackboardWriteTool {
    type Args = BlackboardWriteArgs;
    type Output = BlackboardOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(BLACKBOARD_WRITE_TOOL_NAME).expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(BLACKBOARD_WRITE_TOOL_NAME, self.description_template())
    }

    async fn run(&self, ctx: ToolCallContext, args: BlackboardWriteArgs) -> Result<BlackboardOutput, ToolError> {
        let access = shared_access(&ctx).await?;
        require_writable(&access)?;
        let store = BlackboardStore::new(&access.root);
        let input = BlackboardWriteInput {
            key: args.key,
            kind: args.kind,
            status: args.status,
            body: args.body,
            refs: args.refs,
        };
        let entry = store
            .write_entry(access.branch_id(), &author_name(&access), &input)
            .map_err(map_err)?;
        Ok(ok_output(json!({
            "ok": true,
            "branch": access.branch_id(),
            "entry": entry,
        })))
    }
}

// ---------------------------------------------------------------------------
// blackboard_read
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BlackboardReadArgs {
    #[schemars(description = "Entry key to read.")]
    pub key: String,
}

#[derive(Debug, Default)]
pub struct BlackboardReadTool;

impl ToolMetadata for BlackboardReadTool {
    fn kind(&self) -> ToolKind {
        ToolKind::BlackboardRead
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Read one entry from the goal-scoped shared blackboard."
    }
}

impl Tool for BlackboardReadTool {
    type Args = BlackboardReadArgs;
    type Output = BlackboardOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(BLACKBOARD_READ_TOOL_NAME).expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(BLACKBOARD_READ_TOOL_NAME, self.description_template())
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    async fn run(&self, ctx: ToolCallContext, args: BlackboardReadArgs) -> Result<BlackboardOutput, ToolError> {
        let access = shared_access(&ctx).await?;
        let store = BlackboardStore::new(&access.root);
        let state = store.state_for(&access).map_err(map_err)?;
        let entry = state.get(&args.key).ok_or_else(|| {
            ToolError::custom(
                "blackboard_not_found",
                format!("No blackboard entry with key '{}'", args.key),
            )
        })?;
        Ok(ok_output(json!({
            "ok": true,
            "branch": access.branch_id(),
            "entry": entry,
        })))
    }
}

// ---------------------------------------------------------------------------
// blackboard_list
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct BlackboardListArgs {
    #[schemars(description = "Optional kind filter.")]
    #[serde(default)]
    pub kind: Option<BlackboardKind>,
    #[schemars(description = "Optional status filter.")]
    #[serde(default)]
    pub status: Option<BlackboardStatus>,
}

#[derive(Debug, Default)]
pub struct BlackboardListTool;

impl ToolMetadata for BlackboardListTool {
    fn kind(&self) -> ToolKind {
        ToolKind::BlackboardRead
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "List entries in the goal-scoped shared blackboard (index view)."
    }
}

impl Tool for BlackboardListTool {
    type Args = BlackboardListArgs;
    type Output = BlackboardOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(BLACKBOARD_LIST_TOOL_NAME).expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(BLACKBOARD_LIST_TOOL_NAME, self.description_template())
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: true,
            tool_scope: Some(cf_tool_protocol::ToolScope::Read),
            ..Default::default()
        }
    }

    async fn run(&self, ctx: ToolCallContext, args: BlackboardListArgs) -> Result<BlackboardOutput, ToolError> {
        let access = shared_access(&ctx).await?;
        let store = BlackboardStore::new(&access.root);
        let state = store.state_for(&access).map_err(map_err)?;
        let items: Vec<Value> = state
            .values()
            .filter(|e| args.kind.as_ref().is_none_or(|k| &e.kind == k))
            .filter(|e| args.status.as_ref().is_none_or(|s| &e.status == s))
            .map(|e| {
                json!({
                    "key": e.key,
                    "kind": e.kind,
                    "status": e.status,
                    "author": e.author,
                    "rev": e.rev,
                })
            })
            .collect();
        Ok(ok_output(json!({
            "ok": true,
            "branch": access.branch_id(),
            "entries": items,
        })))
    }
}

// ---------------------------------------------------------------------------
// blackboard_search
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BlackboardSearchArgs {
    #[schemars(description = "Case-insensitive substring query matched against key and body.")]
    pub query: String,
}

#[derive(Debug, Default)]
pub struct BlackboardSearchTool;

impl ToolMetadata for BlackboardSearchTool {
    fn kind(&self) -> ToolKind {
        ToolKind::BlackboardRead
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Search entries in the goal-scoped shared blackboard by key or body text."
    }
}

impl Tool for BlackboardSearchTool {
    type Args = BlackboardSearchArgs;
    type Output = BlackboardOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(BLACKBOARD_SEARCH_TOOL_NAME).expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(BLACKBOARD_SEARCH_TOOL_NAME, self.description_template())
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
        ctx: ToolCallContext,
        args: BlackboardSearchArgs,
    ) -> Result<BlackboardOutput, ToolError> {
        let access = shared_access(&ctx).await?;
        let store = BlackboardStore::new(&access.root);
        let state = store.state_for(&access).map_err(map_err)?;
        let q = args.query.to_lowercase();
        let items: Vec<Value> = state
            .values()
            .filter(|e| {
                e.key.to_lowercase().contains(&q) || e.body.to_lowercase().contains(&q)
            })
            .map(|e| json!({"key": e.key, "kind": e.kind, "status": e.status, "body": e.body}))
            .collect();
        Ok(ok_output(json!({
            "ok": true,
            "branch": access.branch_id(),
            "query": args.query,
            "matches": items,
        })))
    }
}

// ---------------------------------------------------------------------------
// blackboard_merge
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BlackboardMergeArgs {
    #[schemars(description = "Subagent branch id to merge into the main branch.")]
    pub branch: String,
}

#[derive(Debug, Default)]
pub struct BlackboardMergeTool;

impl ToolMetadata for BlackboardMergeTool {
    fn kind(&self) -> ToolKind {
        ToolKind::BlackboardWrite
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Merge a subagent blackboard branch into the main branch (main agent only). Non-conflicting changes are applied; conflicting keys are returned without overwriting."
    }
}

impl Tool for BlackboardMergeTool {
    type Args = BlackboardMergeArgs;
    type Output = BlackboardOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(BLACKBOARD_MERGE_TOOL_NAME).expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(BLACKBOARD_MERGE_TOOL_NAME, self.description_template())
    }

    async fn run(
        &self,
        ctx: ToolCallContext,
        args: BlackboardMergeArgs,
    ) -> Result<BlackboardOutput, ToolError> {
        let access = shared_access(&ctx).await?;
        require_main(&access, BLACKBOARD_MERGE_TOOL_NAME)?;
        require_writable(&access)?;
        let store = BlackboardStore::new(&access.root);
        let outcome = store
            .merge_branch(&args.branch, &author_name(&access))
            .map_err(map_err)?;
        Ok(ok_output(json!({
            "ok": true,
            "branch": outcome.branch,
            "merged_keys": outcome.merged_keys,
            "conflicts": outcome.conflicts,
        })))
    }
}

// ---------------------------------------------------------------------------
// blackboard_diff
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BlackboardDiffArgs {
    #[schemars(description = "Subagent branch id to diff against its base snapshot.")]
    pub branch: String,
}

#[derive(Debug, Default)]
pub struct BlackboardDiffTool;

impl ToolMetadata for BlackboardDiffTool {
    fn kind(&self) -> ToolKind {
        ToolKind::BlackboardRead
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Show a subagent blackboard branch's added/modified/deleted entries relative to its base snapshot (main agent only)."
    }
}

impl Tool for BlackboardDiffTool {
    type Args = BlackboardDiffArgs;
    type Output = BlackboardOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(BLACKBOARD_DIFF_TOOL_NAME).expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(BLACKBOARD_DIFF_TOOL_NAME, self.description_template())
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
        ctx: ToolCallContext,
        args: BlackboardDiffArgs,
    ) -> Result<BlackboardOutput, ToolError> {
        let access = shared_access(&ctx).await?;
        require_main(&access, BLACKBOARD_DIFF_TOOL_NAME)?;
        let store = BlackboardStore::new(&access.root);
        let diff = store.diff_branch(&args.branch).map_err(map_err)?;
        Ok(ok_output(json!({
            "ok": true,
            "branch": args.branch,
            "diff": diff,
        })))
    }
}

// ---------------------------------------------------------------------------
// blackboard_rollback
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BlackboardRollbackArgs {
    #[schemars(description = "Main-branch revision to restore the blackboard state to.")]
    pub rev: u64,
}

#[derive(Debug, Default)]
pub struct BlackboardRollbackTool;

impl ToolMetadata for BlackboardRollbackTool {
    fn kind(&self) -> ToolKind {
        ToolKind::BlackboardWrite
    }
    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }
    fn description_template(&self) -> &str {
        "Roll the main blackboard branch back to a previous revision by appending revert events (main agent only). History is preserved."
    }
}

impl Tool for BlackboardRollbackTool {
    type Args = BlackboardRollbackArgs;
    type Output = BlackboardOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(BLACKBOARD_ROLLBACK_TOOL_NAME).expect("valid tool id")
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        ToolDescription::new(BLACKBOARD_ROLLBACK_TOOL_NAME, self.description_template())
    }

    async fn run(
        &self,
        ctx: ToolCallContext,
        args: BlackboardRollbackArgs,
    ) -> Result<BlackboardOutput, ToolError> {
        let access = shared_access(&ctx).await?;
        require_main(&access, BLACKBOARD_ROLLBACK_TOOL_NAME)?;
        require_writable(&access)?;
        let store = BlackboardStore::new(&access.root);
        let changed = store
            .rollback_main(args.rev, &author_name(&access))
            .map_err(map_err)?;
        Ok(ok_output(json!({
            "ok": true,
            "rev": args.rev,
            "restored_keys": changed,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::implementations::qidi_build::blackboard::{
        BLACKBOARD_DIR_NAME, BlackboardHandle, BlackboardKind, BlackboardStatus, BlackboardStore,
        main_access, subagent_access,
    };
    use crate::types::resources::Resources;

    fn ctx_with(handle: BlackboardHandle) -> ToolCallContext {
        let mut resources = Resources::new();
        resources.insert(handle);
        let mut ctx = ToolCallContext::default();
        ctx.extensions.insert(resources.into_shared());
        ctx
    }

    fn err_code(err: &ToolError) -> String {
        err.details
            .as_ref()
            .and_then(|d| d.get("code"))
            .and_then(|c| c.as_str())
            .unwrap_or_default()
            .to_string()
    }

    fn write_args(key: &str, body: &str) -> BlackboardWriteArgs {
        BlackboardWriteArgs {
            key: key.to_string(),
            kind: BlackboardKind::Finding,
            status: BlackboardStatus::Open,
            body: body.to_string(),
            refs: Vec::new(),
        }
    }

    #[tokio::test]
    async fn main_tools_write_read_list_search_merge_diff_rollback() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(BLACKBOARD_DIR_NAME);
        let store = BlackboardStore::new(&root);
        store.init().expect("init");
        let handle = BlackboardHandle::new(Some(main_access(&root, "g1")));
        let ctx = ctx_with(handle.clone());

        let out = BlackboardWriteTool
            .run(ctx.clone(), write_args("a", "main body"))
            .await
            .expect("write");
        assert_eq!(out.0["ok"], json!(true), "write ok");
        assert_eq!(out.0["branch"], json!("main"), "main branch");

        let out = BlackboardReadTool
            .run(ctx.clone(), BlackboardReadArgs { key: "a".into() })
            .await
            .expect("read");
        assert_eq!(out.0["entry"]["body"], json!("main body"), "read body");

        let out = BlackboardListTool
            .run(ctx.clone(), BlackboardListArgs::default())
            .await
            .expect("list");
        assert_eq!(out.0["entries"].as_array().map(|a| a.len()), Some(1), "one entry");

        let out = BlackboardSearchTool
            .run(ctx.clone(), BlackboardSearchArgs { query: "body".into() })
            .await
            .expect("search");
        assert_eq!(out.0["matches"].as_array().map(|a| a.len()), Some(1), "search match");

        // Branch write via a subagent handle, then main merge/diff.
        store.create_branch("sub-a", "sub-a").expect("branch");
        let sub_ctx = ctx_with(BlackboardHandle::new(Some(subagent_access(
            &root, "g1", "sub-a",
        ))));
        let out = BlackboardWriteTool
            .run(sub_ctx.clone(), write_args("b", "branch body"))
            .await
            .expect("branch write");
        assert_eq!(out.0["branch"], json!("sub-a"), "sub branch");

        let out = BlackboardDiffTool
            .run(ctx.clone(), BlackboardDiffArgs { branch: "sub-a".into() })
            .await
            .expect("diff");
        assert_eq!(out.0["diff"].as_array().map(|a| a.len()), Some(1), "diff entry");

        let out = BlackboardMergeTool
            .run(ctx.clone(), BlackboardMergeArgs { branch: "sub-a".into() })
            .await
            .expect("merge");
        assert_eq!(out.0["conflicts"].as_array().map(|a| a.len()), Some(0), "no conflict");
        assert_eq!(out.0["merged_keys"], json!(["b"]), "merged b");

        // rollback to rev 1 restores main without "b"
        let out = BlackboardRollbackTool
            .run(ctx.clone(), BlackboardRollbackArgs { rev: 1 })
            .await
            .expect("rollback");
        assert_eq!(out.0["ok"], json!(true), "rollback ok");
        let state = store.main_state().expect("state");
        assert!(!state.contains_key("b"), "b rolled back");
        assert!(state.contains_key("a"), "a kept");
    }

    #[tokio::test]
    async fn subagent_cannot_call_main_only_tools_or_write_main() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(BLACKBOARD_DIR_NAME);
        let store = BlackboardStore::new(&root);
        store.init().expect("init");
        store.create_branch("sub-a", "sub-a").expect("branch");
        let sub_ctx = ctx_with(BlackboardHandle::new(Some(subagent_access(
            &root, "g1", "sub-a",
        ))));

        for err in [
            BlackboardMergeTool
                .run(sub_ctx.clone(), BlackboardMergeArgs { branch: "sub-a".into() })
                .await
                .expect_err("merge must be denied"),
            BlackboardDiffTool
                .run(sub_ctx.clone(), BlackboardDiffArgs { branch: "sub-a".into() })
                .await
                .expect_err("diff must be denied"),
            BlackboardRollbackTool
                .run(sub_ctx.clone(), BlackboardRollbackArgs { rev: 0 })
                .await
                .expect_err("rollback must be denied"),
        ] {
            assert_eq!(
                err_code(&err),
                "blackboard_main_only",
                "subagent must be main-only denied: {err:?}"
            );
        }
        // Subagent write lands on its own branch, never main.
        let out = BlackboardWriteTool
            .run(sub_ctx, write_args("x", "sub"))
            .await
            .expect("sub write");
        assert_eq!(out.0["branch"], json!("sub-a"), "wrote own branch");
        let main = store.main_state().expect("main");
        assert!(!main.contains_key("x"), "main untouched by subagent");
    }

    #[tokio::test]
    async fn inactive_or_read_only_handle_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(BLACKBOARD_DIR_NAME);
        let store = BlackboardStore::new(&root);
        store.init().expect("init");
        let inactive = ctx_with(BlackboardHandle::default());
        let err = BlackboardWriteTool
            .run(inactive, write_args("a", "x"))
            .await
            .expect_err("inactive handle must fail");
        assert_eq!(err_code(&err), "blackboard_not_active", "inactive code: {err:?}");

        let mut access = main_access(&root, "g1");
        access.read_only = true;
        let ro = ctx_with(BlackboardHandle::new(Some(access)));
        let err = BlackboardWriteTool
            .run(ro, write_args("a", "x"))
            .await
            .expect_err("read-only handle must reject write");
        assert_eq!(err_code(&err), "blackboard_read_only", "read-only code: {err:?}");
    }
}
