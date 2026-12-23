//! Vault tools: `vault_list_accounts` (metadata only) and `vault_run`
//! (run a command with account credentials injected via environment variables,
//! with output redaction).

use crate::types::requirements::{Expr, ToolRequirement};
use crate::types::tool::{ToolKind, ToolNamespace};
use cf_vault::Vault;
use std::sync::Arc;

pub use crate::types::slash_commands::{
    VAULT_LIST_ACCOUNTS_TOOL_NAME, VAULT_RUN_TOOL_NAME,
};

/// Session-scoped vault handle stored in `Resources`.
#[derive(Clone)]
pub struct VaultResource(pub Arc<Vault>);

impl std::fmt::Debug for VaultResource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultResource").finish()
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct VaultListAccountsInput {}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct VaultRunInput {
    #[schemars(description = "Account name or id from vault_list_accounts.")]
    pub account: String,
    #[schemars(description = "Shell command to run with VAULT_* environment variables.")]
    pub command: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct VaultListAccountsOutput {
    pub success: bool,
    /// Compact JSON metadata list (never includes passwords or TOTP secrets).
    pub summary: String,
}

impl cf_tool_runtime::ToolOutput for VaultListAccountsOutput {}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct VaultRunOutput {
    pub success: bool,
    /// Compact JSON: exit code plus redacted stdout/stderr.
    pub summary: String,
}

impl cf_tool_runtime::ToolOutput for VaultRunOutput {}

fn err(code: &str, detail: impl Into<String>) -> cf_tool_runtime::ToolError {
    cf_tool_runtime::ToolError::custom(code, detail.into())
}

fn vault_error(e: cf_vault::VaultError) -> cf_tool_runtime::ToolError {
    err(e.code(), e.to_string())
}

async fn vault_from_ctx(
    ctx: &cf_tool_runtime::ToolCallContext,
) -> Result<VaultResource, cf_tool_runtime::ToolError> {
    use crate::types::tool_metadata::shared_resources;
    let resources = shared_resources(ctx)?;
    let res = resources.lock().await;
    res.get::<VaultResource>().cloned().ok_or_else(|| {
        err(
            "vault_unavailable",
            "vault is not enabled in this session ([features] vault = true)",
        )
    })
}

// ---------------------------------------------------------------------------
// vault_list_accounts
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct VaultListAccountsTool;

impl crate::types::tool_metadata::ToolMetadata for VaultListAccountsTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        "List credential vault accounts (metadata only: id, name, platform, url, username, \
         notes, has_totp). Passwords and TOTP secrets are never returned."
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }
}

impl cf_tool_runtime::Tool for VaultListAccountsTool {
    type Args = VaultListAccountsInput;
    type Output = VaultListAccountsOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(VAULT_LIST_ACCOUNTS_TOOL_NAME).expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            VAULT_LIST_ACCOUNTS_TOOL_NAME,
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

    #[tracing::instrument(name = "new_tool.vault_list_accounts", skip_all)]
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        _input: VaultListAccountsInput,
    ) -> Result<VaultListAccountsOutput, cf_tool_runtime::ToolError> {
        let resource = vault_from_ctx(&ctx).await?;
        let accounts = resource.0.list_accounts().map_err(vault_error)?;
        let summary = serde_json::json!({ "ok": true, "accounts": accounts }).to_string();
        Ok(VaultListAccountsOutput {
            success: true,
            summary,
        })
    }
}

// ---------------------------------------------------------------------------
// vault_run
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct VaultRunTool;

impl crate::types::tool_metadata::ToolMetadata for VaultRunTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Execute
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::QidiBuild
    }

    fn description_template(&self) -> &str {
        "Run a shell command with credentials of a vault account injected as environment \
         variables VAULT_USERNAME / VAULT_PASSWORD / VAULT_TOTP / VAULT_URL / VAULT_PLATFORM / \
         VAULT_ACCOUNT_NAME. Output has secret values redacted."
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::True
    }
}

impl cf_tool_runtime::Tool for VaultRunTool {
    type Args = VaultRunInput;
    type Output = VaultRunOutput;

    fn id(&self) -> cf_tool_protocol::ToolId {
        cf_tool_protocol::ToolId::new(VAULT_RUN_TOOL_NAME).expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &cf_tool_runtime::ListToolsContext,
    ) -> cf_tool_types::ToolDescription {
        cf_tool_types::ToolDescription::new(
            VAULT_RUN_TOOL_NAME,
            crate::types::tool_metadata::ToolMetadata::description_template(self),
        )
    }

    fn capabilities(&self) -> cf_tool_protocol::ToolCapabilities {
        cf_tool_protocol::ToolCapabilities {
            is_read_only: false,
            tool_scope: Some(cf_tool_protocol::ToolScope::Write),
            ..Default::default()
        }
    }

    #[tracing::instrument(name = "new_tool.vault_run", skip_all)]
    async fn run(
        &self,
        ctx: cf_tool_runtime::ToolCallContext,
        input: VaultRunInput,
    ) -> Result<VaultRunOutput, cf_tool_runtime::ToolError> {
        let account = input.account.trim();
        let command = input.command.trim();
        if account.is_empty() {
            return Err(err("vault_account_empty", "account must not be empty"));
        }
        if command.is_empty() {
            return Err(err("vault_command_empty", "command must not be empty"));
        }
        let resource = vault_from_ctx(&ctx).await?;
        let vault = &resource.0;
        let creds = vault
            .resolve_for_run(account)
            .map_err(vault_error)?;
        let record = vault.resolve_record(account).map_err(vault_error)?;
        let variants = cf_vault::sanitize::collect_variants(&record, creds.totp.as_deref());

        let cwd = {
            use crate::types::tool_metadata::shared_resources;
            let resources = shared_resources(&ctx)?;
            crate::types::tool_metadata::resolve_cwd(&ctx, &resources)
                .await
                .ok()
        };
        let mut cmd = if cfg!(windows) {
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/C").arg(command);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(command);
            c
        };
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        cmd.env("VAULT_USERNAME", &creds.username);
        cmd.env("VAULT_PASSWORD", &creds.password);
        if let Some(totp) = creds.totp.as_deref() {
            cmd.env("VAULT_TOTP", totp);
        }
        if let Some(url) = creds.url.as_deref() {
            cmd.env("VAULT_URL", url);
        }
        if let Some(platform) = creds.platform.as_deref() {
            cmd.env("VAULT_PLATFORM", platform);
        }
        cmd.env("VAULT_ACCOUNT_NAME", &creds.account_name);
        cmd.kill_on_drop(true);
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            cmd.output(),
        )
        .await
        .map_err(|_| err("vault_run_timeout", "vault_run command timed out after 120s"))?
        .map_err(|e| err("vault_run_spawn_failed", e.to_string()))?;

        let exit_code = output.status.code().unwrap_or(-1);
        let stdout = cf_vault::sanitize::redact(
            &String::from_utf8_lossy(&output.stdout),
            &variants,
        );
        let stderr = cf_vault::sanitize::redact(
            &String::from_utf8_lossy(&output.stderr),
            &variants,
        );
        let stdout = truncate_output(&stdout, 32 * 1024);
        let stderr = truncate_output(&stderr, 32 * 1024);
        let ok = output.status.success();
        let summary = serde_json::json!({
            "ok": ok,
            "exit_code": exit_code,
            "stdout": stdout,
            "stderr": stderr,
        })
        .to_string();
        let detail = format!("exit_code={exit_code}");
        let entry = cf_vault::AuditEntry::new("run", ok)
            .account(&creds.account_name)
            .tool("vault_run")
            .detail(&detail);
        cf_vault::append_audit(&vault.paths().audit_file, &entry);
        Ok(VaultRunOutput {
            success: ok,
            summary,
        })
    }
}

fn truncate_output(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let omitted = text.len().saturating_sub(end);
    format!("{}\n[truncated {omitted} bytes]", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::resources::Resources;
    use cf_tool_runtime::Tool as _;
    use cf_vault::{AccountInput, MemoryKeyringStore, Vault};

    fn test_vault_resource() -> (tempfile::TempDir, VaultResource) {
        let dir = tempfile::tempdir().unwrap();
        let keyring = Arc::new(MemoryKeyringStore::new());
        let mut vault = Vault::new(
            dir.path(),
            keyring,
            std::time::Duration::from_secs(0),
        );
        vault.set_audit_enabled(false);
        vault
            .add_account(AccountInput {
                name: "demo".to_string(),
                username: "alice".to_string(),
                password: "s3cret-pw".to_string(),
                totp_secret: Some("GEZDGNBVGY3TQOJQ".to_string()),
                ..Default::default()
            })
            .unwrap();
        (dir, VaultResource(Arc::new(vault)))
    }

    fn ctx_with_vault(resource: VaultResource) -> cf_tool_runtime::ToolCallContext {
        let mut res = Resources::new();
        res.insert(resource);
        res.insert(crate::types::resources::Cwd(
            std::env::temp_dir(),
        ));
        crate::types::tool_metadata::test_ctx(res.into_shared())
    }

    #[tokio::test]
    async fn list_accounts_returns_metadata_without_secrets() {
        let (_dir, resource) = test_vault_resource();
        let ctx = ctx_with_vault(resource);
        let output = VaultListAccountsTool
            .run(ctx, VaultListAccountsInput {})
            .await
            .unwrap();
        assert!(output.success);
        assert!(output.summary.contains("\"name\":\"demo\""));
        assert!(!output.summary.contains("s3cret-pw"));
        assert!(!output.summary.contains("GEZDGNBVGY3TQOJQ"));
    }

    #[tokio::test]
    async fn run_injects_env_and_redacts_output() {
        let (_dir, resource) = test_vault_resource();
        let ctx = ctx_with_vault(resource);
        let cmd = if cfg!(windows) {
            "echo %VAULT_USERNAME%-%VAULT_PASSWORD%"
        } else {
            "echo $VAULT_USERNAME-$VAULT_PASSWORD"
        };
        let output = VaultRunTool
            .run(
                ctx,
                VaultRunInput {
                    account: "demo".to_string(),
                    command: cmd.to_string(),
                },
            )
            .await
            .unwrap();
        assert!(output.success, "summary: {}", output.summary);
        assert!(output.summary.contains("alice"));
        assert!(output.summary.contains(cf_vault::sanitize::REDACTED));
        assert!(!output.summary.contains("s3cret-pw"));
    }

    #[tokio::test]
    async fn locked_vault_returns_locked_error() {
        let (_dir, resource) = test_vault_resource();
        resource.0.lock();
        let ctx = ctx_with_vault(resource);
        let err = VaultListAccountsTool
            .run(ctx, VaultListAccountsInput {})
            .await
            .unwrap_err();
        assert_eq!(err.to_string().contains("locked"), true, "{err}");
    }
}
