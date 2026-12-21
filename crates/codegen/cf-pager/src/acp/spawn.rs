//! Agent spawning — creates the agent process and ACP channels.
//!
//! Simplified to only support GrokShell (in-process) mode.
//! Subprocess and remote modes can be added later if needed.

use std::rc::Rc;
use std::thread;

use anyhow::Result;
use tokio_util::sync::CancellationToken;

use cf_acp_lib::{
    AcpAgentChannel, AcpClientChannel, AcpClientTx, AcpGatewayReceiver, AcpGatewaySender,
    acp_channels,
};
use cf_shell::{
    agent::{MvpAgent, config::Config as AgentConfig, models::RefreshStrategy},
    auth::AuthManager,
    util::grok_home::grok_home,
};

/// Result of spawning a child agent.
pub struct SpawnedAgent {
    /// Kept alive so the thread isn't detached. Will be used for graceful shutdown.
    pub _thread_handle: thread::JoinHandle<Result<()>>,
    pub channel: AcpClientChannel,
    pub cancel: CancellationToken,
    /// The agent's `AuthManager`, shared so pager-side consumers (e.g. the voice
    /// channel) resolve the same refreshing bearer as chat traffic.
    pub auth_manager: std::sync::Arc<AuthManager>,
}

/// Spawn a GrokShell agent in a background thread.
///
/// Returns the ACP client channel for communication and a cancellation token.
pub async fn spawn_grok_shell(
    agent_config: AgentConfig,
    cancel: &CancellationToken,
    memory_config: Option<cf_shell::config::MemoryConfig>,
) -> Result<SpawnedAgent> {
    let auth_manager = std::sync::Arc::new(AuthManager::new(
        &grok_home(),
        agent_config.grok_com_config.clone(),
    ));
    auth_manager.configure_refresher(
        agent_config.grok_com_config.auth_provider_command.clone(),
        None,
    );
    // Pause token refreshes across system sleep so an OIDC refresh can't
    // straddle a suspend (which can revoke the refresh token and force
    // re-login). No-op where the OS listener is unavailable.
    auth_manager.start_system_power_listener();

    // Best-effort refresh of managed policy before bootstrap reads it (repairs a wrong-identity/missing
    // cache). Never errors — the OS-protected system/MDM layers still apply.
    cf_shell::managed_config::ensure_managed_policy_present(&auth_manager).await;

    // Run the full bootstrap sequence: config resolution, process-level
    // singletons (including `extract_bundled_files` which writes compiled-in
    // skills to ~/.qidi/skills/), and model catalog construction.
    let (agent_config, models_manager) =
        cf_shell::agent::init::bootstrap(&agent_config, &auth_manager, None)
            .map_err(|e| anyhow::anyhow!(e))?;
    models_manager
        .list_models(RefreshStrategy::OnlineIfUncached)
        .await;

    let agent_cancel = cancel.child_token();
    let (acp_client, acp_agent) = acp_channels();

    // Config hot-reload watcher for the in-process TUI agent. Leader mode and
    // `qidi agent stdio` have their own watchers; the default TUI uses this
    // in-process spawn path, which previously had none — editing
    // `~/.qidi/config.toml` to add a model required reopening the TUI.
    let inject_tx = acp_client.tx.clone();
    let cwd_for_watcher = std::env::current_dir().unwrap_or_default();
    let mut watch_paths = cf_shell::config::find_project_configs(&cwd_for_watcher);
    watch_paths.extend(cf_shell::util::config::mcp_json_candidate_paths(
        &cwd_for_watcher,
    ));
    if let Some(home) = dirs::home_dir() {
        watch_paths.push(home.join(".claude.json"));
    }
    let auth_scope = agent_config.grok_com_config.auth_scope();
    // Auth changes are not hot-applied on the in-process pager path; a zero
    // initial hash simply avoids false auth-change detection. Model/MCP config
    // reloads do not depend on this value.
    let initial_auth_key_hash = 0;
    let initial_config = cf_shell::config::load_effective_config()
        .unwrap_or_else(|_| toml::Value::Table(toml::map::Map::new()));
    let (config_update_tx, mut config_update_rx) =
        tokio::sync::mpsc::unbounded_channel::<cf_shell::config::reloader::ConfigUpdate>();
    if let Some((watcher, events_rx)) = cf_shell::config::watcher::ConfigFileWatcher::start(
        &grok_home(),
        &watch_paths,
        Some(&cwd_for_watcher),
        None,
    ) {
        let reloader = cf_shell::config::reloader::ConfigReloader::new(
            grok_home(),
            initial_auth_key_hash,
            initial_config,
            auth_scope,
            agent_config.remote_settings.clone(),
            config_update_tx,
            agent_config.cli_experimental_memory,
            agent_config.cli_no_memory,
        );
        tokio::spawn(reloader.run(events_rx, agent_cancel.child_token()));
        let config_cancel = agent_cancel.clone();
        tokio::spawn(async move {
            let _watcher = watcher;
            loop {
                tokio::select! {
                    biased;
                    _ = config_cancel.cancelled() => break,
                    update = config_update_rx.recv() => {
                        let Some(update) = update else { break };
                        use cf_shell::config::reloader::ConfigUpdate;
                        let (method, params) = match update {
                            ConfigUpdate::ModelsChanged => (
                                "x.ai/internal/reload_models",
                                serde_json::json!({}),
                            ),
                            ConfigUpdate::ModelsCacheChanged => (
                                "x.ai/internal/reload_models_cache",
                                serde_json::json!({}),
                            ),
                            ConfigUpdate::McpServersChanged => (
                                "x.ai/internal/reload_all_mcp_servers",
                                serde_json::json!({}),
                            ),
                            ConfigUpdate::ProjectMcpServersChanged { cwd } => (
                                "x.ai/internal/reload_project_mcp_servers",
                                serde_json::json!({ "cwd": cwd.to_string_lossy() }),
                            ),
                            _ => continue,
                        };
                        let raw = match serde_json::value::to_raw_value(&params) {
                            Ok(raw) => raw,
                            Err(e) => {
                                tracing::warn!(error = %e, method, "config reload params encode failed");
                                continue;
                            }
                        };
                        let req = agent_client_protocol::ExtRequest::new(method, raw.into());
                        if let Err(e) = cf_acp_lib::acp_send(req, &inject_tx).await {
                            tracing::warn!(error = %e, method, "failed to inject config reload into in-process agent");
                        } else {
                            tracing::info!(method, "injected config reload into in-process agent");
                        }
                    }
                }
            }
        });
    } else {
        tracing::warn!("Config file watcher failed to start; TUI hot-reload disabled");
    }

    // Clone before `auth_manager` is moved into the agent closure below, so the
    // pager (voice channel) can share the same refreshing bearer.
    let auth_manager_for_pager = auth_manager.clone();

    let spawn_fn: Box<dyn FnOnce(AcpClientTx) -> Result<Rc<MvpAgent>> + Send + 'static> = {
        Box::new(move |client_tx| {
            let gateway = AcpGatewaySender::new(client_tx);

            let mut agent =
                MvpAgent::with_models(gateway, &agent_config, auth_manager, models_manager);
            if let Some(mc) = memory_config {
                agent.set_memory_config(mc);
            }
            Ok(Rc::new(agent))
        })
    };

    // Spawn the agent thread with direct dispatch
    let handle = spawn_agent_thread_direct(spawn_fn, acp_agent, agent_cancel.clone())?;

    Ok(SpawnedAgent {
        _thread_handle: handle,
        channel: acp_client,
        cancel: agent_cancel,
        auth_manager: auth_manager_for_pager,
    })
}

/// Spawn an agent in a dedicated thread with direct RPC dispatch.
///
/// The agent runs on a single-threaded tokio LocalSet runtime.
/// RPC requests go directly to the agent via Rc, bypassing simplex pipes.
fn spawn_agent_thread_direct(
    spawn_agent: Box<dyn FnOnce(AcpClientTx) -> Result<Rc<MvpAgent>> + Send + 'static>,
    channel: AcpAgentChannel,
    cancel: CancellationToken,
) -> Result<thread::JoinHandle<Result<()>>> {
    Ok(thread::Builder::new()
        .name("acp-agent-worker".into())
        .spawn(move || -> Result<()> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let local = tokio::task::LocalSet::new();
            local.block_on(&rt, async move {
                let client_tx = channel.tx.clone();
                let agent_rc = spawn_agent(client_tx)?;

                // Direct dispatch: RPC requests go straight to the agent
                let gw_rx = AcpGatewayReceiver::new(channel.rx, agent_rc).with_tracing(true);
                tokio::task::spawn_local(gw_rx.run());
                tokio::task::yield_now().await;

                // Keep running until cancelled
                cancel.cancelled().await;
                anyhow::Result::Ok(())
            })
        })?)
}
