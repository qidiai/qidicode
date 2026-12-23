//! CLI argument parsing for the pager.
pub use crate::headless::OutputFormat;
use cf_shell::agent::{
    DEFAULT_CHANNEL_CAPACITY, DEFAULT_PONG_TIMEOUT_SECS, DEFAULT_WRITE_TIMEOUT_SECS,
};
use clap::{ArgAction, Parser, Subcommand, ValueHint};
use clap_complete::Shell;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
/// Top-level commands for the pager binary.
#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Run QIDI Code without the interactive UI
    Agent(Box<AgentArgs>),
    /// Show the configuration QIDI Code discovers for this directory
    Inspect {
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Diagnose local setup and print a redacted diagnostic snapshot
    Doctor {
        /// Emit stable machine-readable JSON output.
        #[arg(long)]
        json: bool,
        /// Do not make any network requests.
        #[arg(long)]
        offline: bool,
        /// Send one minimal connectivity probe (no tokens consumed).
        #[arg(long)]
        check_network: bool,
    },
    /// Show or change the telemetry (usage analytics) setting
    Telemetry(crate::telemetry_cmd::TelemetryArgs),
    /// Sign out and clear cached credentials
    Logout,
    /// Sign in to QIDI Code
    Login {
        /// Ignored (kept for backwards compatibility). OAuth2 is now the only auth method.
        #[arg(long, hide = true)]
        legacy: bool,
        /// Use QIDI Code OAuth via auth.x.ai.
        #[arg(long = "oauth", alias = "oidc", conflicts_with_all = ["device_auth"])]
        oauth: bool,
        /// Use device-code authentication for headless/remote environments.
        #[arg(
            long = "device-auth",
            visible_alias = "device-code",
            conflicts_with_all = ["oauth"]
        )]
        device_auth: bool,
        /// Authenticate for remote development environments (hidden).
        ///
        /// Field is always present so match arms stay feature-unification-safe
        /// across Bazel/cargo graphs; clap only registers `--devbox` when
        /// `devbox-login` is enabled (`arg(skip)` otherwise → always false).
        #[arg(skip)]
        devbox: bool,
    },
    /// Manage MCP server configurations
    Mcp(crate::mcp_cmd::McpArgs),
    /// Manage plugins and marketplace sources
    Plugin(crate::plugin_cmd::PluginArgs),
    /// Manage cross-session memory
    Memory(crate::memory_cmd::MemoryArgs),
    /// List available models and exit
    Models,
    /// List, search, or restore sessions
    Sessions(crate::sessions_cmd::SessionsArgs),
    /// Fetch and install managed configuration
    Setup {
        /// Print the fetched configuration as JSON instead of installing it;
        /// writes nothing to ~/.qidi.
        #[arg(long)]
        json: bool,
    },
    /// Share a session and print the share URL
    #[command(hide = true)]
    Share(crate::share_cmd::ShareArgs),
    /// Run any command with local clipboard support (OSC 52 → system clipboard).
    #[cfg_attr(not(any(unix, windows)), command(hide = true))]
    #[command(long_about = "\
Run any command inside a local PTY that forwards its clipboard to yours.

Wraps an arbitrary command (for example `docker exec`, `kubectl exec`, or a
remote shell) in a local pseudo-terminal, intercepts OSC 52 clipboard escape
sequences from its output, and writes them to your local system clipboard. This
makes copy work when the program runs somewhere that cannot reach your
clipboard (containers, SSH) and your terminal does not handle OSC 52 itself
(for example Apple Terminal). The wrapped command's terminal is also kept in
sync with your window size.

Examples:
  qidi wrap docker exec -it my-container bash
  qidi wrap kubectl exec -it my-pod -- bash

See ~/.qidi/README.md for more information.
")]
    Wrap(WrapArgs),
    /// Export a session transcript as Markdown
    Export(crate::export_cmd::ExportArgs),
    /// Export or upload session trace data
    Trace(crate::trace_cmd::TraceArgs),
    /// Check for updates or install a specific version
    Update {
        /// Check for updates without installing.
        #[arg(long)]
        check: bool,
        /// Emit machine-readable JSON output (for --check).
        #[arg(long)]
        json: bool,
        /// Force re-download and install even if already up to date.
        #[arg(long)]
        force_reinstall: bool,
        /// Install a specific version (e.g. 0.1.150 or 0.1.151-alpha.2).
        #[arg(long)]
        version: Option<String>,
        /// Switch to the alpha release channel (faster updates, may have bugs).
        #[arg(long, conflicts_with_all = ["stable", "enterprise"])]
        alpha: bool,
        /// Switch to the stable release channel (default, weekly releases).
        #[arg(long, conflicts_with_all = ["alpha", "enterprise"])]
        stable: bool,
        /// Switch to the enterprise release channel.
        #[arg(long, conflicts_with_all = ["alpha", "stable"], hide = true)]
        enterprise: bool,
    },
    /// Print version information
    #[command(visible_alias = "v")]
    Version {
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Generate shell completion scripts (bash, zsh, fish, powershell, ...)
    Completions {
        /// Target shell
        #[arg(value_enum)]
        shell: Shell,
    },
    /// Manage git worktrees
    Worktree(crate::worktree_cmd::WorktreeArgs),
    /// Expose this workspace to the Computer Hub (via the leader).
    ///
    /// Disabled by default and enabled server-side per account; set
    /// `QIDI_WORKSPACE_COMMAND=1` to enable it locally for testing.
    #[command(hide = true)]
    Workspace(WorkspaceMgmtArgs),
    /// Manage the local encrypted credential vault
    Vault(VaultArgs),
    /// Open the Agent Dashboard view at startup.
    ///
    /// Centralised, agent-native overview of every session (top-level and
    /// subagents). Disabled when `[dashboard].enabled = false` in
    /// `~/.qidi/config.toml` or when the `QIDI_AGENT_DASHBOARD=0` env
    /// var is set.
    Dashboard,
}
/// Arguments for the `wrap` subcommand: the command to run, then its args.
#[derive(Debug, clap::Args, Clone)]
pub struct WrapArgs {
    /// Command to run, followed by its arguments
    /// (e.g. `docker exec -it my-container bash`).
    /// On Unix a single quoted string or an aliased command runs via `$SHELL -i -c`.
    #[arg(
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "CMD"
    )]
    pub command: Vec<String>,
}
/// Targets a running leader process by PID (used by `qidi workspace`).
#[derive(Debug, clap::Args, Clone, Default)]
pub struct LeaderTargetArgs {
    /// Leader process ID.
    #[arg(long)]
    pub pid: Option<u32>,
}
#[derive(Debug, clap::Args, Clone)]
pub struct WorkspaceMgmtArgs {
    #[command(subcommand)]
    pub command: WorkspaceMgmtCommand,
}
#[derive(Debug, Subcommand, Clone)]
pub enum WorkspaceMgmtCommand {
    /// Start (or update) the workspace→hub exposure.
    Start(WorkspaceStartArgs),
    /// Drain and disconnect from the hub, keeping the exposure warm.
    Pause {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Reconnect a paused exposure to the hub.
    Resume {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Stop exposing the workspace (the leader keeps running).
    Stop {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Restart the exposure (stop, then start with the given options).
    Restart(WorkspaceStartArgs),
    /// Show the current workspace-exposure status.
    #[command(visible_alias = "list")]
    Status {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
}
#[derive(Debug, clap::Args, Clone)]
pub struct WorkspaceStartArgs {
    /// Computer Hub WebSocket URL (default: `[hub].url`, then the prod hub).
    #[arg(long, value_name = "URL")]
    pub hub_url: Option<String>,
    /// Workspace root directory to expose. Defaults to the current directory.
    #[arg(long, value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub cwd: Option<PathBuf>,
    /// Force leader mode for this command, overriding config.
    #[arg(long, conflicts_with = "no_leader")]
    pub leader: bool,
    /// Refuse to start even when config enables leader mode.
    #[arg(long, conflicts_with = "leader")]
    pub no_leader: bool,
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}
/// Arguments for the `agent` subcommand.
#[derive(Debug, clap::Args, Clone)]
pub struct AgentArgs {
    /// Run authentication before starting the agent
    #[arg(
        long = "reauth",
        visible_alias = "--reauthenticate",
        default_value = "false"
    )]
    pub reauthenticate: bool,
    /// Model ID to use
    #[arg(short = 'm', long = "model", value_name = "MODEL")]
    pub model: Option<String>,
    /// Reasoning effort for reasoning models
    #[clap(
        long = "reasoning-effort",
        visible_alias = "effort",
        value_name = "EFFORT",
        overrides_with = "reasoning_effort"
    )]
    pub reasoning_effort: Option<String>,
    /// Auto-approve all tool executions
    #[arg(long = "always-approve", alias = "yolo")]
    pub yolo: bool,
    /// B5: Confine `--yolo` auto-approval to a comma-separated tool allowlist
    /// (e.g. `--yolo-tools read_file,grep`). Has no effect without `--yolo`;
    /// with it, only the listed tools auto-approve and every other tool still
    /// prompts. Parsed into `cf_workspace::permission::YoloMode`.
    #[arg(long = "yolo-tools", value_name = "TOOLS", value_delimiter = ',')]
    pub yolo_tools: Vec<String>,
    /// B5: Explicitly accept unrestricted `--yolo` without an active OS sandbox.
    /// Without this, unrestricted YOLO + no sandbox refuses to start
    /// (see `cf_workspace::permission::yolo_startup_check`).
    #[arg(long = "ack-no-sandbox")]
    pub ack_no_sandbox: bool,
    /// Path to an agent profile file.
    #[arg(long = "agent-profile", value_name = "PATH")]
    pub agent_profile: Option<PathBuf>,
    /// Load a plugin from this directory for this process only (repeatable).
    /// Highest-priority plugin scope; always trusted — hooks and MCP servers
    /// activate without a prompt. Used by the Agent SDKs to inject
    /// per-connection plugins.
    #[arg(long = "plugin-dir", value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub plugin_dirs: Vec<PathBuf>,
    /// Connect to a shared leader process instead of starting a new agent.
    /// Allows multiple clients to share one backend.
    /// Defaults to [cli] use_leader in config.toml.
    #[arg(long, conflicts_with = "no_leader")]
    pub leader: bool,
    /// Start a new agent even when config enables leader mode.
    #[arg(long, conflicts_with = "leader")]
    pub no_leader: bool,
    #[command(flatten)]
    pub headless: HeadlessArgs,
    /// Override the CLI chat proxy base URL.
    #[arg(long = "cli-chat-proxy-base-url")]
    pub cli_chat_proxy_base_url: Option<String>,
    /// Override the public xAI API base URL.
    #[arg(long = "xai-api-base-url")]
    pub cf_api_base_url: Option<String>,
    /// Agent runtime mode
    #[command(subcommand)]
    pub mode: Option<AgentCmd>,
}
impl AgentArgs {
    /// Canonicalized `--plugin-dir` paths, warning to stderr and skipping
    /// anything that isn't an existing directory (stderr is safe: JSON-RPC
    /// rides stdout).
    pub fn canonical_plugin_dirs(&self) -> Vec<PathBuf> {
        self.plugin_dirs
            .iter()
            .filter_map(|p| match dunce::canonicalize(p) {
                Ok(canonical) if canonical.is_dir() => Some(canonical),
                Ok(_) => {
                    eprintln!(
                        "qidi: --plugin-dir {}: not a directory; skipping",
                        p.display()
                    );
                    None
                }
                Err(e) => {
                    eprintln!("qidi: --plugin-dir {}: {e}; skipping", p.display());
                    None
                }
            })
            .collect()
    }
}
/// Agent sub-subcommands.
#[derive(Debug, Subcommand, Clone)]
pub enum AgentCmd {
    /// Run the agent over stdio
    Stdio,
    /// Run the agent headlessly over the QIDI WebSocket relay
    Headless(HeadlessArgs),
    /// Run the agent as a WebSocket server
    Serve(ServeArgs),
    /// Run as the shared leader process for other clients
    Leader(LeaderArgs),
    /// Manage per-device tokens for `agent serve`
    Devices(DevicesArgs),
    /// Mint one-time pairing codes for `agent serve`
    Pairing(PairingArgs),
}

/// Arguments for `qidi agent devices`.
#[derive(Debug, clap::Args, Clone)]
pub struct DevicesArgs {
    /// Device token table to operate on.
    ///
    /// Defaults to `<QIDI_HOME>/agent_devices.json`, the same file
    /// `agent serve` reads. Never prints token material.
    #[arg(long = "device-store", value_name = "PATH", global = true)]
    pub device_store: Option<PathBuf>,
    /// What to do with the device table.
    #[command(subcommand)]
    pub action: DevicesCmd,
}

/// `qidi agent devices` subcommands.
#[derive(Debug, Subcommand, Clone)]
pub enum DevicesCmd {
    /// List enrolled devices (never prints tokens)
    List,
    /// Enroll a device and print its token exactly once
    Create {
        /// Human-readable device name, e.g. "Pixel 8".
        #[arg(long, value_name = "NAME")]
        name: String,
        /// Emit machine-readable JSON (still contains the plaintext token once).
        #[arg(long)]
        json: bool,
    },
    /// Revoke a device token (idempotent); new connections are rejected at once
    Revoke {
        /// Device id from `qidi agent devices list`.
        #[arg(value_name = "DEVICE-ID")]
        device_id: String,
    },
}
/// Arguments for `qidi agent pairing`.
#[derive(Debug, clap::Args, Clone)]
pub struct PairingArgs {
    /// Pairing code table to operate on.
    ///
    /// Defaults to `<QIDI_HOME>/agent_pairing.json`, the same file `agent
    /// serve` reads. A running server re-reads it whenever it changes, so a
    /// code minted here works without a restart.
    #[arg(long = "pairing-store", value_name = "PATH", global = true)]
    pub pairing_store: Option<PathBuf>,
    /// What to do with the pairing table.
    #[command(subcommand)]
    pub action: PairingCmd,
}
/// `qidi agent pairing` subcommands.
#[derive(Debug, Subcommand, Clone)]
pub enum PairingCmd {
    /// Mint a one-time code and print it exactly once
    Create {
        /// Lifetime of the code in seconds (60–3600).
        #[arg(
            long,
            value_name = "SECONDS",
            default_value_t = 300,
            value_parser = clap::value_parser!(u64).range(60..=3600)
        )]
        ttl: u64,
        /// Device label to suggest to the phone (e.g. "Pixel 8").
        #[arg(long = "device-name", value_name = "NAME")]
        device_name: Option<String>,
        /// Emit machine-readable JSON (still contains the plaintext code once).
        #[arg(long)]
        json: bool,
    },
}
/// WebSocket URL override arguments, used by headless / leader / serve modes.
#[derive(Debug, clap::Args, Clone, Default)]
pub struct HeadlessArgs {
    /// WebSocket origin override (auth/build links). `--grok-ws-origin` is
    /// kept as a visible alias so existing scripts keep working.
    #[arg(long = "qidi-ws-origin", visible_alias = "grok-ws-origin")]
    pub grok_ws_origin: Option<String>,
    /// WebSocket relay URL override. `--grok-ws-url` is kept as a visible
    /// alias so existing scripts keep working.
    #[arg(long = "qidi-ws-url", visible_alias = "grok-ws-url")]
    pub grok_ws_url: Option<String>,
}
/// Arguments for the `agent serve` subcommand.
#[derive(Debug, clap::Args, Clone)]
pub struct ServeArgs {
    /// Attach to an existing session-hub leader instead of starting an agent.
    ///
    /// The leader must already be running and advertise `session_hub_v1`.
    /// Attach mode never spawns a leader or takes the leader lock.
    #[arg(long)]
    pub attach: bool,
    /// Address for the server to listen on
    #[arg(long, default_value = "127.0.0.1:2419")]
    pub bind: SocketAddr,
    /// Secret token for client authentication (required, min 32 bytes).
    ///
    /// Can also be supplied via the `QIDI_AGENT_SECRET` environment variable.
    /// Never generated automatically and never echoed back. With per-device
    /// tokens enrolled this is only the escape hatch — see `--no-legacy-secret`.
    #[arg(long, env = "QIDI_AGENT_SECRET")]
    pub secret: Option<String>,
    /// Path of the per-device token table.
    ///
    /// Defaults to `<QIDI_HOME>/agent_devices.json`. The table is re-read when
    /// it changes on disk, so `qidi agent devices revoke` takes effect on the
    /// next connection without restarting the server.
    #[arg(long = "device-store", value_name = "PATH")]
    pub device_store: Option<PathBuf>,
    /// Path of the one-time pairing code table.
    ///
    /// Defaults to `<QIDI_HOME>/agent_pairing.json`, the file
    /// `qidi agent pairing create` writes. Re-read whenever it changes on disk.
    #[arg(long = "pairing-store", value_name = "PATH")]
    pub pairing_store: Option<PathBuf>,
    /// Disable the legacy shared-secret fallback: only device tokens may
    /// authenticate.
    ///
    /// Without this flag an unmatched device token falls back to `--secret`, so
    /// existing deployments keep working. `--secret` stays mandatory either way
    /// (it is the recovery credential).
    #[arg(long = "no-legacy-secret")]
    pub no_legacy_secret: bool,
    /// Additional browser origin allowed to open the WebSocket (repeatable).
    ///
    /// Non-browser clients (no `Origin` header) and the Android WebView origin
    /// `https://appassets.androidplatform.net` are always allowed.
    #[arg(long = "allowed-origin", value_name = "ORIGIN")]
    pub allowed_origin: Vec<String>,
    /// Maximum number of concurrent WebSocket connections.
    #[arg(long = "max-connections", default_value_t = 32)]
    pub max_connections: usize,
    /// Capacity of the bounded queues between each WebSocket and the agent.
    ///
    /// A full queue makes the server drop the connection instead of buffering
    /// without limit. `0` is invalid and falls back to `DEFAULT_CHANNEL_CAPACITY`.
    #[arg(long = "channel-capacity", default_value_t = DEFAULT_CHANNEL_CAPACITY)]
    pub channel_capacity: usize,
    /// Timeout in seconds for a single queue send or WebSocket write.
    ///
    /// `0` is invalid and falls back to `DEFAULT_WRITE_TIMEOUT_SECS`.
    #[arg(long = "write-timeout-secs", default_value_t = DEFAULT_WRITE_TIMEOUT_SECS)]
    pub write_timeout_secs: u64,
    /// Close a connection that has not answered a keepalive ping with a pong
    /// within this many seconds (dead-peer detection).
    ///
    /// Defaults to `DEFAULT_PONG_TIMEOUT_SECS` seconds, i.e. three 15-second
    /// keepalive periods. `0` is invalid and falls back to that default.
    #[arg(long = "pong-timeout-secs", default_value_t = DEFAULT_PONG_TIMEOUT_SECS)]
    pub pong_timeout_secs: u64,
    /// Remote agent URL for proxy mode
    #[arg(long)]
    pub remote: Option<String>,
    /// Authentication and WebSocket URL overrides
    #[command(flatten)]
    pub headless: HeadlessArgs,
}

/// Arguments for the `agent leader` subcommand.
#[derive(Debug, clap::Args, Clone)]
pub struct LeaderArgs {
    /// Keep the leader running after the last client disconnects.
    #[arg(long)]
    pub no_exit_on_disconnect: bool,
    /// Defer the relay WebSocket until the first headless IPC client
    /// registers. Without this flag the leader connects the relay eagerly at
    /// startup — required for bare leaders (headless remote env / systemd) that
    /// receive remote prompts *through* the relay. Passed by leaders auto-spawned
    /// from interactive clients (TUI/IDE), which only need the relay if a
    /// headless client appears.
    #[arg(long)]
    pub relay_on_demand: bool,
    /// Disable periodic auto-update checks for the leader.
    #[arg(long)]
    pub no_auto_update: bool,
    /// All environment URL overrides (passed from follower process)
    #[command(flatten)]
    pub headless: HeadlessArgs,
}
/// Return the version string with channel label for `--version` / `-v` output.
///
/// Uses a `OnceLock` so the formatting happens once and the result lives
/// for `'static` (required by clap's `ArgAction::Version`).
fn version_with_channel() -> &'static str {
    use std::sync::OnceLock;
    static V: OnceLock<String> = OnceLock::new();
    V.get_or_init(|| {
        let label = cf_update::channel_label();
        cf_version::display_version_with_commit(env!("VERSION_WITH_COMMIT"), label)
    })
}
#[derive(Debug, Clone, Parser)]
#[command(
    name = "qidi",
    version = version_with_channel(),
    about = "QIDI Code — AI coding assistant",
    disable_version_flag = true,
    next_display_order = None,
    help_template = "\
{before-help}{about-with-newline}
{usage-heading} {usage}

Arguments:
{positionals}

Options:
{options}

Commands:
{subcommands}{after-help}\
"
)]
pub struct PagerArgs {
    /// Print version
    #[arg(short = 'v', short_alias = 'V', long = "version", action = ArgAction::Version)]
    pub version: (),
    /// Working directory.
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Use a custom leader socket path instead of the default `~/.qidi/leader.sock`.
    #[arg(
        long = "leader-socket",
        value_name = "PATH",
        global = true,
        value_hint = ValueHint::FilePath
    )]
    pub leader_socket: Option<PathBuf>,
    /// Enable debug logging.
    #[arg(long = "debug", global = true)]
    pub debug: bool,
    /// Write debug logs to FILE.
    #[arg(
        long = "debug-file",
        value_name = "FILE",
        global = true,
        value_hint = ValueHint::FilePath
    )]
    pub debug_file: Option<PathBuf>,
    /// Auto-approve all tool executions.
    #[clap(
        long = "always-approve",
        alias = "yolo",
        alias = "dangerously-skip-permissions"
    )]
    pub yolo: bool,
    /// B5: Confine `--yolo` auto-approval to a comma-separated tool allowlist
    /// (e.g. `--yolo-tools read_file,grep`). Has no effect without `--yolo`;
    /// with it, only the listed tools auto-approve and every other tool still
    /// prompts. Parsed into `cf_workspace::permission::YoloMode`.
    #[arg(long = "yolo-tools", value_name = "TOOLS", value_delimiter = ',')]
    pub yolo_tools: Vec<String>,
    /// B5: Explicitly accept unrestricted `--yolo` without an active OS sandbox.
    /// Without this, unrestricted YOLO + no sandbox refuses to start
    /// (see `cf_workspace::permission::yolo_startup_check`).
    #[arg(long = "ack-no-sandbox")]
    pub ack_no_sandbox: bool,
    /// 无人值守模式：禁止提问与 plan 等待，记录自主决策（配合目标模式）
    /// (spec 2026-12-21 T1 §5). Stamped into `QIDI_UNATTENDED=1` at startup
    /// (see [`stamp_unattended_env`]) so every shell-side resolver sees it.
    #[arg(long = "unattended")]
    pub unattended: bool,
    /// Trust this folder and persist the decision to the trust store.
    #[arg(long = "trust", alias = "trust-folder", hide = true)]
    pub trust: bool,
    /// Permission allow rule (compat alias: --allowedTools).
    #[arg(
        long = "allow",
        alias = "allowedTools",
        value_name = "RULE",
        value_delimiter = ','
    )]
    pub allow_rules: Vec<String>,
    /// Permission deny rule (compat alias: --disallowedTools).
    #[arg(
        long = "deny",
        alias = "disallowedTools",
        value_name = "RULE",
        value_delimiter = ','
    )]
    pub deny_rules: Vec<String>,
    /// Single-turn prompt. Prints the response to stdout and exits.
    #[clap(
        short = 'p',
        long = "single",
        alias = "print",
        value_name = "PROMPT",
        conflicts_with_all = &["prompt_json",
        "prompt_file"]
    )]
    pub single: Option<String>,
    /// Single-turn prompt as JSON content blocks.
    #[clap(
        long = "prompt-json",
        value_name = "JSON",
        conflicts_with_all = &["single",
        "prompt_file"]
    )]
    pub prompt_json: Option<String>,
    /// Single-turn prompt from a file.
    #[clap(
        long = "prompt-file",
        value_name = "PATH",
        conflicts_with_all = &["single",
        "prompt_json"],
        value_hint = ValueHint::FilePath
    )]
    pub prompt_file: Option<PathBuf>,
    /// Send the prompt exactly as given.
    #[clap(long)]
    pub verbatim: bool,
    /// Output format for headless mode.
    #[clap(long = "output-format", value_enum, default_value = "plain")]
    pub output_format: OutputFormat,
    /// JSON Schema for structured output. When set, the model is constrained to
    /// produce JSON matching this schema. Implies --output-format json.
    /// Example: --json-schema '{"type":"object","properties":{"name":{"type":"string"}}}'
    #[clap(long = "json-schema", value_name = "SCHEMA")]
    pub json_schema: Option<String>,
    /// Model ID to use.
    #[clap(short = 'm', long = "model", value_name = "MODEL")]
    pub model: Option<String>,
    /// Session kind stamped into `summary.json` for a **new** session
    /// (headless runs). Headless one-shot runs default to `subagent_headless`
    /// so dispatched tasks stay out of history browsing while remaining
    /// searchable. Pass `user` (or `normal`/`none`) to keep the session in
    /// the normal history list.
    #[clap(long = "session-kind", value_name = "KIND", env = "QIDI_SESSION_KIND")]
    pub session_kind: Option<String>,
    /// Reasoning effort for reasoning models
    #[clap(
        long = "reasoning-effort",
        visible_alias = "effort",
        value_name = "EFFORT",
        overrides_with = "reasoning_effort"
    )]
    pub reasoning_effort: Option<String>,
    /// Extra rules to append to the system prompt.
    #[clap(long = "rules", alias = "append-system-prompt")]
    pub rules: Option<String>,
    /// Compaction mode [summary|transcript|segments]: `summary` (default) adds
    /// no pointer; `transcript` points at the raw transcript; `segments`
    /// persists per-segment markdown to grep. Sets `QIDI_COMPACTION_MODE`.
    #[clap(long = "compaction-mode", value_name = "MODE", hide = true)]
    pub compaction_mode: Option<String>,
    /// Segments verbatim detail [none|minimal|balanced|verbose] (default
    /// `verbose`). Only affects `--compaction-mode segments`. Sets
    /// `QIDI_COMPACTION_DETAIL`.
    #[clap(long = "compaction-detail", value_name = "DETAIL", hide = true)]
    pub compaction_detail: Option<String>,
    /// Override the agent's system prompt (compat alias: --system-prompt).
    #[clap(
        long = "system-prompt-override",
        alias = "system-prompt",
        value_name = "PROMPT"
    )]
    pub system_prompt_override: Option<String>,
    /// Resume a session by ID, or the most recent if omitted. The session's
    /// persisted agent type is restored — `--agent` must match it or be
    /// omitted.
    #[arg(
        long = "resume",
        short = 'r',
        value_name = "SESSION_ID",
        num_args = 0..= 1,
        default_missing_value = "",
        conflicts_with_all = ["continue_last_session"]
    )]
    pub resume_session: Option<String>,
    /// Resume a previous session by session ID (alias for --resume).
    #[arg(
        long = "load",
        value_name = "SESSION_ID",
        hide = true,
        conflicts_with_all = ["continue_last_session"]
    )]
    pub load_session: Option<String>,
    /// Continue the most recent session for the current working directory.
    #[arg(
        short = 'c',
        long = "continue",
        conflicts_with_all = ["resume_session",
        "load_session"]
    )]
    pub continue_last_session: bool,
    /// Use a specific session UUID for a **new** conversation (must be a valid
    /// UUID and must not already exist under the target session directory).
    /// With `--resume`/`--continue`, only valid together with `--fork-session`
    /// (names the forked session). Does not resume existing sessions — use
    /// `--resume` / `--continue` instead.
    #[arg(short = 's', long = "session-id", value_name = "SESSION_ID")]
    pub session_id: Option<String>,
    /// When resuming (`--resume` / `--continue`), create a new session ID
    /// instead of reusing the original (optionally set via `--session-id`).
    #[arg(long = "fork-session")]
    pub fork_session: bool,
    /// Start the session in a new git worktree, optionally named.
    #[arg(short = 'w', long = "worktree", num_args = 0..= 1, default_missing_value = "")]
    pub worktree: Option<String>,
    /// Branch, tag, or commit to base the worktree on (with `--worktree`).
    /// Defaults to the current HEAD of the source checkout when omitted.
    #[arg(long = "worktree-ref", visible_alias = "ref", requires = "worktree")]
    pub worktree_ref: Option<String>,
    /// Check out the original session's commit when resuming.
    #[arg(long = "restore-code", requires = "resume_session")]
    pub restore_code: bool,
    /// Disable plan mode.
    #[arg(long = "no-plan")]
    pub no_plan: bool,
    /// Disable subagent spawning.
    #[arg(long = "no-subagents")]
    pub no_subagents: bool,
    /// Disable structured question prompts from the agent.
    #[arg(long = "no-ask-user", hide = true)]
    pub no_ask_user: bool,
    /// Enable cross-session memory.
    #[arg(long = "experimental-memory", conflicts_with = "no_memory")]
    pub experimental_memory: bool,
    /// Disable cross-session memory for this session.
    #[arg(long = "no-memory", conflicts_with = "experimental_memory")]
    pub no_memory: bool,
    /// Agent name or definition file path. With `--resume`, it must match the
    /// session's persisted agent type.
    #[arg(long = "agent", value_name = "NAME")]
    pub agent: Option<String>,
    /// Inline subagent definitions as JSON.
    #[arg(long = "agents", value_name = "JSON")]
    pub agents_json: Option<String>,
    /// Built-in tools to allow (comma-separated).
    #[arg(long = "tools", value_name = "TOOLS")]
    pub cli_tools: Option<String>,
    /// Built-in tools to remove (comma-separated).
    #[arg(long = "disallowed-tools", value_name = "TOOLS")]
    pub cli_disallowed_tools: Option<String>,
    /// Maximum number of agent turns.
    #[arg(
        long = "max-turns",
        value_name = "N",
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub max_turns: Option<u32>,
    /// Permission mode.
    #[arg(
        long = "permission-mode",
        value_name = "MODE",
        value_parser = clap::builder::PossibleValuesParser::new(
            cf_shell::agent::config::PermissionMode::VALID_VALUES
        )
    )]
    pub permission_mode_flag: Option<String>,
    /// Disable web search and web fetch tools.
    #[arg(long = "disable-web-search")]
    pub disable_web_search: bool,
    /// Append a self-verification loop to the prompt (headless only).
    #[arg(long = "check", alias = "self-verify", conflicts_with = "no_subagents")]
    pub self_verify: bool,
    /// Exit as soon as the first agent turn ends, without waiting for pending
    /// background bash/monitor tasks or background subagents (headless only).
    /// Default for all `qidi -p` runs is to wait (up to `--background-wait-timeout`)
    /// so eval harnesses see full task completion. Use this for fast scripts that
    /// only need the first turn's text. Does not wait for server-side auto-wake
    /// output or persistent monitors (those hit the timeout).
    #[arg(long = "no-wait-for-background", hide = true)]
    pub no_wait_for_background: bool,
    /// Max seconds to wait for background work after the first turn ends
    /// (headless only). Applies to bash/monitor `task_completed`, background
    /// subagents (`SubagentFinished`), and any still-running non-persistent
    /// work. Persistent `monitor(persistent:true)` never completes and always
    /// waits the full timeout — use `--no-wait-for-background` or a lower
    /// timeout for throughput. Conflicts with `--no-wait-for-background`.
    #[arg(
        long = "background-wait-timeout",
        value_name = "SECS",
        default_value = "600",
        conflicts_with = "no_wait_for_background",
        hide = true,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub background_wait_timeout_secs: u64,
    /// Overall wall-clock budget for a headless run in seconds (default 1800;
    /// 0 disables). On expiry, pending background work/subagents are cancelled
    /// and an error object is emitted (headless only).
    #[arg(
        long = "timeout",
        value_name = "SECS",
        default_value = "1800",
        value_parser = clap::value_parser!(u64)
    )]
    pub timeout_secs: u64,
    /// Run the task N ways in parallel and pick the best (headless only).
    #[arg(long = "best-of-n", value_name = "N", conflicts_with = "no_subagents")]
    pub best_of_n: Option<u32>,
    /// Sandbox profile for filesystem and network access.
    #[arg(long, env = "QIDI_SANDBOX", value_name = "PROFILE")]
    pub sandbox: Option<String>,
    /// Session storage mode: local or writeback.
    #[arg(long = "storage-mode", value_name = "MODE", hide = true)]
    pub storage_mode: Option<String>,
    /// Override the client identifier sent to the agent.
    #[arg(long = "client-identifier", value_name = "ID", hide = true)]
    pub client_identifier: Option<String>,
    /// Hunk tracker mode: agent_only, all_dirty, or off ("disabled" is an
    /// alias for off, which turns the hunk tracker off entirely).
    #[arg(long = "hunk-tracker-mode", value_name = "MODE", hide = true)]
    pub hunk_tracker_mode: Option<String>,
    /// Enable terminal support for the agent.
    #[arg(long = "terminal", hide = true)]
    pub terminal: bool,
    /// Enable client-side file reads.
    #[arg(long = "fs-read", hide = true)]
    pub fs_read: bool,
    /// Enable client-side file writes.
    #[arg(long = "fs-write", hide = true)]
    pub fs_write: bool,
    /// Disable automatic updates for this session.
    #[arg(long = "no-auto-update", hide = true)]
    pub no_auto_update: bool,
    /// Enable the runtime turn-end TodoGate for this session.
    ///
    /// Session-scoped (not persisted). Highest precedence —
    /// overrides remote `todo_gate_enabled` and the built-in
    /// default (which is `false`).
    #[arg(long = "todo-gate", hide = true)]
    pub todo_gate: bool,
    /// Set the installer field in config.toml.
    #[arg(long = "installer", value_name = "VALUE", hide = true)]
    pub installer: Option<String>,
    /// Run inline instead of using the terminal alternate screen.
    #[arg(long = "no-alt-screen")]
    pub no_alt_screen: bool,
    /// Experimental: scrollback-native rendering. Finalized blocks are printed
    /// into the terminal's native scrollback (use the terminal's own scroll /
    /// selection); a small pinned region holds the prompt + running turn.
    /// Sticky: records `[ui] screen_mode = "minimal"` in ~/.qidi/config.toml
    /// so future plain `qidi` invocations open in minimal mode too.
    #[arg(long = "minimal")]
    pub minimal: bool,
    /// Open in the standard fullscreen TUI, overriding a sticky minimal
    /// preference. Sticky counterpart of --minimal: records
    /// `[ui] screen_mode = "fullscreen"` in ~/.qidi/config.toml so future
    /// plain `qidi` invocations open fullscreen again. Fullscreen-vs-inline
    /// still follows the alt-screen policy (--no-alt-screen, [terminal]
    /// alt_screen, terminal auto-detection).
    #[arg(long = "fullscreen", conflicts_with = "minimal")]
    pub fullscreen: bool,
    /// Write sampling events to ~/.qidi/logs/sampling.jsonl.
    #[arg(long = "log-sampling", env = "QIDI_LOG_SAMPLING", hide = true)]
    pub log_sampling: bool,
    /// Show the login screen even when credentials are already available.
    #[arg(long = "force-login", hide = true)]
    pub force_login: bool,
    /// Use OAuth when the welcome screen starts authentication.
    #[arg(long = "oauth")]
    pub oauth: bool,
    /// Connect to a shared leader process.
    #[arg(long, conflicts_with = "no_leader", hide = true)]
    pub leader: bool,
    /// Run standalone even when leader mode is configured.
    #[arg(long, conflicts_with = "leader", hide = true)]
    pub no_leader: bool,
    /// Skip the first-run onboarding wizard (marks it as seen for this QIDI_HOME).
    #[arg(long = "no-onboarding")]
    pub no_onboarding: bool,
    /// Initial prompt for the interactive session, e.g. `qidi "fix the bug"` or `qidi --worktree=feat "create this feature"`.
    #[arg(
        value_name = "PROMPT",
        conflicts_with_all = &["single",
        "prompt_json",
        "prompt_file"]
    )]
    pub prompt: Option<String>,
    /// Subcommand (e.g., `agent`).
    #[command(subcommand, next_display_order = 0)]
    pub command: Option<Command>,
}
/// Outcome of resolving the startup sandbox profile for a (possibly resumed)
/// session. See [`PagerArgs::startup_sandbox_profile`].
#[derive(Debug, PartialEq, Eq)]
pub enum SandboxStartup {
    /// Apply this profile. `None` means fall through to config/`off`.
    Apply(Option<String>),
    /// Resume requested a profile that differs from the one the session was
    /// created with. Refused so resuming can't silently change the sandbox.
    Conflict { requested: String, saved: String },
}
/// How resume-selection flags resolve for sandbox profile lookup.
/// Derived from [`PagerArgs::session_startup_intent`]; new-with-id is not a resume.
#[derive(Debug, PartialEq, Eq)]
pub enum ResumeTarget {
    /// Resume (or fork-from) a specific session id.
    SessionId(String),
    /// Resume (or fork-from) the most recent session for the current directory.
    MostRecentForCwd,
    /// Not resuming an existing session (new auto or new-with-id).
    None,
}
/// The argv[0] token fed to clap so usage/help lines name the real binary.
///
/// `grok` (the pre-rebrand name) and `agent` stay accepted for compatibility;
/// anything else - an unrecognised binary, a missing argv[0] - falls back to
/// the canonical `qidi`. Windows ships `qidi.exe`, so the file name is taken
/// and a trailing `.exe` is stripped before matching; matching is exact
/// (case-sensitive) on that stem.
fn resolve_bin_name(argv0: Option<&str>) -> &'static str {
    let Some(raw) = argv0 else {
        return "qidi";
    };
    let file = std::path::Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(raw);
    let stem = file.strip_suffix(".exe").unwrap_or(file);
    match stem {
        "grok" => "grok",
        "agent" => "agent",
        _ => "qidi",
    }
}

/// Resolve a `--cwd` value to an absolute path before it is applied.
///
/// Relative paths are joined onto the explicit `base` — the process working
/// directory captured *before* the chdir — and lexically normalized via
/// [`std::path::absolute`]. Absolute paths are returned unchanged. Errors
/// (e.g. a drive-relative path on Windows) propagate with `?`; there is
/// deliberately no silent fallback: a cwd that cannot be made absolute must
/// fail the invocation.
fn resolve_cwd(cwd: Option<PathBuf>, base: &Path) -> anyhow::Result<Option<PathBuf>> {
    let Some(cwd) = cwd else {
        return Ok(None);
    };
    if cwd.is_absolute() {
        return Ok(Some(cwd));
    }
    Ok(Some(std::path::absolute(base.join(cwd))?))
}

/// CLI `--unattended` 写入进程 env，供 shell 侧 resolver 统一读取（仅在 true
/// 时设置）。spec 2026-12-21 T1 §5：CLI > env > config —— `--unattended` 会把
/// `QIDI_UNATTENDED` 置 1，即使外部 env 原为 0。
pub fn stamp_unattended_env(unattended: bool) {
    if unattended {
        // SAFETY: 启动早期、单线程 CLI 解析阶段（headless/TUI 入口调用一次）;
        // 与现有 QIDI_* 环境变量覆盖机制一致（见 cf-pager-bin main.rs 既有
        // QIDI_COMPACTION_MODE/QIDI_DEBUG_LOG stamping 段）。
        unsafe { std::env::set_var("QIDI_UNATTENDED", "1") };
    }
}

impl PagerArgs {
    /// Parse CLI arguments and apply `--cwd` if provided.
    pub fn parse_and_apply_cwd() -> anyhow::Result<Self> {
        let bin_name = resolve_bin_name(std::env::args().next().as_deref()).to_owned();
        let mut args = Self::parse_from(std::iter::once(bin_name).chain(std::env::args().skip(1)));
        if let Some(socket) = args.leader_socket.take() {
            args.leader_socket = Some(std::path::absolute(&socket).unwrap_or(socket));
        }
        if let Some(file) = args.debug_file.take() {
            args.debug_file = Some(std::path::absolute(&file).unwrap_or(file));
        }
        // Resolve `--cwd` against the *original* working directory and write the
        // absolute form back into `args.cwd` before changing into it. Headless
        // later canonicalizes `args.cwd`; handing it a relative path here would
        // re-apply it after the chdir and fail with `os error 3`.
        if args.cwd.is_some() {
            let base = std::env::current_dir().map_err(|e| {
                anyhow::anyhow!("Failed to determine current working directory: {}", e)
            })?;
            let resolved = resolve_cwd(args.cwd.take(), &base)?;
            if let Some(cwd) = resolved.as_deref() {
                std::env::set_current_dir(cwd).map_err(|e| {
                    anyhow::anyhow!("Failed to set working directory to {:?}: {}", cwd, e)
                })?;
            }
            args.cwd = resolved;
        }
        Ok(args)
    }

    /// Leader-owned policy flags that are invalid with `agent serve --attach`.
    ///
    /// Attach is a transport, not a second agent launcher. Rejecting these
    /// flags is safer than silently ignoring them while the leader continues
    /// to run with its own model, approval, plugin and endpoint policy.
    pub fn attach_policy_conflicts(&self) -> Vec<&'static str> {
        let Some(Command::Agent(agent_args)) = &self.command else {
            return Vec::new();
        };
        let Some(AgentCmd::Serve(serve_args)) = &agent_args.mode else {
            return Vec::new();
        };
        if !serve_args.attach {
            return Vec::new();
        }

        let mut conflicts = Vec::new();
        if self.model.is_some() {
            conflicts.push("--model");
        }
        if self.reasoning_effort.is_some() {
            conflicts.push("--reasoning-effort");
        }
        if self.yolo {
            conflicts.push("--yolo");
        }
        if !self.yolo_tools.is_empty() {
            conflicts.push("--yolo-tools");
        }
        if !self.allow_rules.is_empty() {
            conflicts.push("--allow");
        }
        if !self.deny_rules.is_empty() {
            conflicts.push("--deny");
        }
        if self.rules.is_some() {
            conflicts.push("--rules");
        }
        if self.system_prompt_override.is_some() {
            conflicts.push("--system-prompt-override");
        }
        if self.agent.is_some() {
            conflicts.push("--agent");
        }
        if self.agents_json.is_some() {
            conflicts.push("--agents");
        }
        if self.cli_tools.is_some() {
            conflicts.push("--tools");
        }
        if self.cli_disallowed_tools.is_some() {
            conflicts.push("--disallowed-tools");
        }
        if self.permission_mode_flag.is_some() {
            conflicts.push("--permission-mode");
        }
        if self.disable_web_search {
            conflicts.push("--disable-web-search");
        }
        if self.terminal || self.fs_read || self.fs_write {
            conflicts.push("--terminal/--fs-read/--fs-write");
        }

        if agent_args.model.is_some() {
            conflicts.push("--model");
        }
        if agent_args.reasoning_effort.is_some() {
            conflicts.push("--reasoning-effort");
        }
        if agent_args.yolo {
            conflicts.push("--yolo");
        }
        if !agent_args.yolo_tools.is_empty() {
            conflicts.push("--yolo-tools");
        }
        if agent_args.reauthenticate {
            conflicts.push("--reauth");
        }
        if agent_args.agent_profile.is_some() {
            conflicts.push("--agent-profile");
        }
        if !agent_args.plugin_dirs.is_empty() {
            conflicts.push("--plugin-dir");
        }
        if agent_args.cli_chat_proxy_base_url.is_some() {
            conflicts.push("--cli-chat-proxy-base-url");
        }
        if agent_args.cf_api_base_url.is_some() {
            conflicts.push("--xai-api-base-url");
        }
        if agent_args.headless.grok_ws_url.is_some() {
            conflicts.push("--grok-ws-url");
        }
        if agent_args.headless.grok_ws_origin.is_some() {
            conflicts.push("--grok-ws-origin");
        }
        if serve_args.headless.grok_ws_url.is_some() {
            conflicts.push("--grok-ws-url");
        }
        if serve_args.headless.grok_ws_origin.is_some() {
            conflicts.push("--grok-ws-origin");
        }
        conflicts.sort_unstable();
        conflicts.dedup();
        conflicts
    }

    /// Optional-flag accessor; always `false` in builds without the optional
    /// feature, so call sites need no `cfg` of their own.
    pub fn chat(&self) -> bool {
        false
    }
    /// Get the session ID to resume, from either --resume or --load (hidden alias).
    ///
    /// Returns `None` when `--resume` was used without a value (the empty-string
    /// sentinel). Use [`resume_most_recent`] to detect that case.
    pub fn session_to_resume(&self) -> Option<&str> {
        self.resume_session
            .as_deref()
            .or(self.load_session.as_deref())
            .filter(|s| !s.is_empty())
    }
    /// Whether `--resume` was used without a session ID (meaning "resume most recent").
    pub fn resume_most_recent(&self) -> bool {
        self.resume_session.as_deref() == Some("")
    }
    /// Classify flags for sandbox profile lookup on an existing session.
    ///
    /// Uses [`Self::session_startup_intent`]; invalid combos fall through to
    /// `None` (caller should have rejected intent errors earlier at startup).
    pub fn resume_target(&self) -> ResumeTarget {
        use crate::app::session_startup::SessionStartupIntent;
        match self.session_startup_intent() {
            Ok(SessionStartupIntent::Resume {
                session_id: Some(id),
                ..
            })
            | Ok(SessionStartupIntent::ForkFrom {
                source_session_id: Some(id),
                ..
            }) => ResumeTarget::SessionId(id),
            Ok(SessionStartupIntent::Resume {
                most_recent_for_cwd: true,
                ..
            })
            | Ok(SessionStartupIntent::ForkFrom {
                most_recent_for_cwd: true,
                ..
            }) => ResumeTarget::MostRecentForCwd,
            _ => ResumeTarget::None,
        }
    }
    /// Resolve the sandbox profile to apply at startup, accounting for the
    /// profile the resumed session was created with. `saved` is the resumed
    /// session's persisted profile (read once via [`Self::saved_resume_profile`]).
    ///
    /// A session's profile is fixed at creation. Resuming restores it; passing an
    /// explicit `--sandbox`/`QIDI_SANDBOX` that differs from the saved profile is
    /// refused (changing a session's sandbox on resume is a safety footgun). A
    /// matching flag, or no flag, resumes with the saved profile.
    pub fn startup_sandbox_profile(&self, saved: Option<&str>) -> SandboxStartup {
        let explicit = self.sandbox.as_deref().filter(|s| !s.is_empty());
        Self::resolve_startup_sandbox(explicit, saved.map(String::from))
    }
    /// The sandbox profile persisted with the session being resumed, if any.
    /// Local, best-effort; `None` when not resuming or nothing is found. Read once
    /// for the profile resume resolution.
    pub fn saved_resume_profile(&self) -> Option<String> {
        let cwd_buf = std::env::current_dir().ok();
        let cwd_str = cwd_buf.as_deref().map(|p| p.to_string_lossy());
        let cwd = cwd_str.as_deref();
        match self.resume_target() {
            ResumeTarget::SessionId(id) => {
                cf_shell::session::persistence::resumed_session_sandbox_profile(Some(&id), cwd)
            }
            ResumeTarget::MostRecentForCwd => {
                cf_shell::session::persistence::resumed_session_sandbox_profile(None, cwd)
            }
            ResumeTarget::None => None,
        }
    }
    /// Pure resolution of the explicit flag against the resumed session's saved
    /// profile. Separated from disk access so it can be unit-tested.
    fn resolve_startup_sandbox(explicit: Option<&str>, saved: Option<String>) -> SandboxStartup {
        match (explicit, saved) {
            (Some(x), Some(s))
                if x.parse::<cf_sandbox::ProfileName>().ok()
                    != s.parse::<cf_sandbox::ProfileName>().ok() =>
            {
                SandboxStartup::Conflict {
                    requested: x.to_owned(),
                    saved: s,
                }
            }
            (Some(x), _) => SandboxStartup::Apply(Some(x.to_owned())),
            (None, saved) => SandboxStartup::Apply(saved),
        }
    }
    /// The initial interactive prompt from the positional argument, trimmed.
    ///
    /// Returns `None` when no positional prompt was given or it is only
    /// whitespace. This is the `qidi "<prompt>"` launch form; the headless
    /// `-p`/`--single` path is handled separately.
    pub fn initial_prompt(&self) -> Option<&str> {
        self.prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// `resolve_bin_name` decides the program name clap renders in usage and
    /// help. Windows argv[0] is `qidi.exe`: the pre-T-0105 filter matched only
    /// the bare legacy names and fell back to a hard-coded `"grok"`, so every
    /// real invocation printed `Usage: grok` (T-0104 census).
    #[test]
    fn resolve_bin_name_accepts_known_names_and_falls_back_to_qidi() {
        assert_eq!(resolve_bin_name(Some("qidi.exe")), "qidi");
        assert_eq!(resolve_bin_name(Some("./qidi")), "qidi");
        assert_eq!(resolve_bin_name(Some("C:\\Users\\me\\qidi.exe")), "qidi");
        // Legacy names remain honest: they are still shipped/aliased binaries.
        assert_eq!(resolve_bin_name(Some("grok")), "grok");
        // `grok.exe` only resolves to the compat name if the extension is
        // stripped before matching: a bare "grok" input passes with and
        // without the strip, so it cannot pin that arm (review-seat ask).
        assert_eq!(resolve_bin_name(Some("grok.exe")), "grok");
        assert_eq!(resolve_bin_name(Some("agent")), "agent");
        // Unrecognised or absent argv[0] resolves to the canonical name.
        assert_eq!(resolve_bin_name(Some("weird")), "qidi");
        assert_eq!(resolve_bin_name(None), "qidi");
    }

    /// The rendered `--help` text must advertise the rebranded binary name.
    #[test]
    fn help_output_usage_line_says_qidi_not_grok() {
        let err = PagerArgs::try_parse_from(["qidi", "--help"]).unwrap_err();
        let rendered = err.render().to_string();
        // clap may style the usage heading; strip CSI escape sequences so the
        // assertions check the program name, not the color codes.
        let mut help = String::with_capacity(rendered.len());
        let mut chars = rendered.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\u{1b}' {
                help.push(c);
                continue;
            }
            if chars.peek() == Some(&'[') {
                chars.next();
                for v in chars.by_ref() {
                    if v.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        }
        assert!(
            help.contains("Usage: qidi"),
            "`--help` must render `Usage: qidi`; got:\n{help}"
        );
        assert!(
            !help.contains("Usage: grok"),
            "`--help` must not render `Usage: grok`; got:\n{help}"
        );
    }
    #[test]
    fn unattended_flag_parses() {
        let args = PagerArgs::try_parse_from(["qidi", "--unattended"]).unwrap();
        assert!(args.unattended);
        let args = PagerArgs::try_parse_from(["qidi"]).unwrap();
        assert!(!args.unattended, "--unattended must default to false");
    }

    /// `stamp_unattended_env(false)` must not set the env var; `true` sets it
    /// to "1" and overwrites a prior "0" (spec 2026-12-21 T1 §5: CLI wins over
    /// a pre-set `QIDI_UNATTENDED=0`). Serial + cleanup per spec 约束.
    #[test]
    #[serial_test::serial]
    fn stamp_unattended_env_sets_only_when_true() {
        unsafe {
            std::env::remove_var("QIDI_UNATTENDED");
        }
        stamp_unattended_env(false);
        assert!(
            std::env::var_os("QIDI_UNATTENDED").is_none(),
            "stamp_unattended_env(false) must not set QIDI_UNATTENDED"
        );
        stamp_unattended_env(true);
        assert_eq!(
            std::env::var("QIDI_UNATTENDED").ok().as_deref(),
            Some("1"),
            "stamp_unattended_env(true) must set QIDI_UNATTENDED=1"
        );
        // Overwrite semantics: a prior "0" is replaced by "1" (CLI > env).
        unsafe { std::env::set_var("QIDI_UNATTENDED", "0") };
        stamp_unattended_env(true);
        assert_eq!(std::env::var("QIDI_UNATTENDED").ok().as_deref(), Some("1"));
        unsafe { std::env::remove_var("QIDI_UNATTENDED") };
    }

    #[test]
    fn version_flag_exits_zero() {
        let err = PagerArgs::try_parse_from(["qidi", "--version"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
        assert!(
            err.exit_code() == 0,
            "--version must exit 0; got {}",
            err.exit_code()
        );
    }
    #[test]
    fn version_short_flag_exits_zero() {
        let err = PagerArgs::try_parse_from(["qidi", "-v"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
        assert!(
            err.exit_code() == 0,
            "-v must exit 0; got {}",
            err.exit_code()
        );
    }
    #[test]
    fn resume_target_classifies_flags() {
        assert_eq!(
            PagerArgs::try_parse_from(["qidi"]).unwrap().resume_target(),
            ResumeTarget::None
        );
        assert_eq!(
            PagerArgs::try_parse_from(["qidi", "-c"])
                .unwrap()
                .resume_target(),
            ResumeTarget::MostRecentForCwd
        );
        assert_eq!(
            PagerArgs::try_parse_from(["qidi", "--resume"])
                .unwrap()
                .resume_target(),
            ResumeTarget::MostRecentForCwd
        );
        assert_eq!(
            PagerArgs::try_parse_from(["qidi", "--resume", "sess-1"])
                .unwrap()
                .resume_target(),
            ResumeTarget::SessionId("sess-1".to_string())
        );
        assert_eq!(
            PagerArgs::try_parse_from(["qidi", "-s", "sess-2"])
                .unwrap()
                .resume_target(),
            ResumeTarget::None
        );
        assert_eq!(
            PagerArgs::try_parse_from(["qidi", "-r", "old", "--fork-session"])
                .unwrap()
                .resume_target(),
            ResumeTarget::SessionId("old".to_string())
        );
    }
    /// The screen-mode flags are mutually exclusive: the pair exists so one
    /// can override the other's sticky config value, so accepting both in one
    /// invocation would be ambiguous.
    #[test]
    fn minimal_and_fullscreen_flags_conflict() {
        let args = PagerArgs::try_parse_from(["qidi", "--minimal"]).unwrap();
        assert!(args.minimal && !args.fullscreen);
        let args = PagerArgs::try_parse_from(["qidi", "--fullscreen"]).unwrap();
        assert!(args.fullscreen && !args.minimal);
        let err = PagerArgs::try_parse_from(["qidi", "--minimal", "--fullscreen"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }
    #[test]
    fn agent_plugin_dir_repeatable_and_canonicalized() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plugin");
        std::fs::create_dir(&dir).unwrap();
        let file = tmp.path().join("file.txt");
        std::fs::write(&file, "x").unwrap();
        let missing = tmp.path().join("missing");
        let args = PagerArgs::try_parse_from([
            "qidi".as_ref(),
            "agent".as_ref(),
            "--no-leader".as_ref(),
            "--plugin-dir".as_ref(),
            dir.as_os_str(),
            "--plugin-dir".as_ref(),
            file.as_os_str(),
            "--plugin-dir".as_ref(),
            missing.as_os_str(),
            "stdio".as_ref(),
        ])
        .unwrap();
        let Some(Command::Agent(agent)) = args.command else {
            panic!("expected agent subcommand");
        };
        assert_eq!(agent.plugin_dirs, vec![dir.clone(), file, missing]);
        assert!(matches!(agent.mode, Some(AgentCmd::Stdio)));
        assert!(agent.no_leader);
        assert_eq!(
            agent.canonical_plugin_dirs(),
            vec![dunce::canonicalize(&dir).unwrap()]
        );
    }
    #[test]
    fn resolve_startup_sandbox_cases() {
        use SandboxStartup::{Apply, Conflict};
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("strict"), None),
            Apply(Some("strict".to_string()))
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("workspace"), Some("workspace".to_string())),
            Apply(Some("workspace".to_string()))
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("read-only"), Some("workspace".to_string())),
            Conflict {
                requested: "read-only".to_string(),
                saved: "workspace".to_string(),
            }
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(None, Some("workspace".to_string())),
            Apply(Some("workspace".to_string()))
        );
        assert_eq!(PagerArgs::resolve_startup_sandbox(None, None), Apply(None));
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("readonly"), Some("read-only".to_string())),
            Apply(Some("readonly".to_string()))
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("none"), Some("off".to_string())),
            Apply(Some("none".to_string()))
        );
    }
    #[test]
    fn startup_sandbox_profile_no_resume() {
        assert_eq!(
            PagerArgs::try_parse_from(["qidi", "--sandbox", "strict"])
                .unwrap()
                .startup_sandbox_profile(None),
            SandboxStartup::Apply(Some("strict".to_string()))
        );
        assert_eq!(
            PagerArgs::try_parse_from(["qidi", "--sandbox", ""])
                .unwrap()
                .startup_sandbox_profile(None),
            SandboxStartup::Apply(None)
        );
        assert_eq!(
            PagerArgs::try_parse_from(["qidi"])
                .unwrap()
                .startup_sandbox_profile(None),
            SandboxStartup::Apply(None)
        );
    }
    #[test]
    fn leader_socket_flag_parses_at_root() {
        let args = PagerArgs::try_parse_from(["qidi", "--leader-socket", "/tmp/leader-x.sock"])
            .expect("--leader-socket parses at the root");
        assert_eq!(
            args.leader_socket.as_deref(),
            Some(std::path::Path::new("/tmp/leader-x.sock"))
        );
    }
    #[test]
    fn leader_socket_flag_is_global_for_subcommands() {
        let args = PagerArgs::try_parse_from([
            "qidi",
            "agent",
            "leader",
            "--leader-socket",
            "/tmp/leader-y.sock",
        ])
        .expect("--leader-socket parses after a subcommand (global)");
        assert_eq!(
            args.leader_socket.as_deref(),
            Some(std::path::Path::new("/tmp/leader-y.sock"))
        );
    }
    #[test]
    fn leader_socket_flag_defaults_to_none() {
        let args = PagerArgs::try_parse_from(["qidi"]).expect("bare grok parses");
        assert!(args.leader_socket.is_none());
    }
    #[test]
    fn debug_file_flag_parses_and_is_global() {
        let root = PagerArgs::try_parse_from(["qidi", "--debug-file", "/tmp/fire.txt"])
            .expect("--debug-file parses at the root");
        assert_eq!(
            root.debug_file.as_deref(),
            Some(std::path::Path::new("/tmp/fire.txt"))
        );
        let sub =
            PagerArgs::try_parse_from(["qidi", "agent", "stdio", "--debug-file", "/tmp/f.txt"])
                .expect("--debug-file parses after a subcommand (global)");
        assert_eq!(
            sub.debug_file.as_deref(),
            Some(std::path::Path::new("/tmp/f.txt"))
        );
    }
    #[test]
    fn debug_file_flag_defaults_to_none() {
        let args = PagerArgs::try_parse_from(["qidi"]).expect("bare grok parses");
        assert!(args.debug_file.is_none());
    }
    #[test]
    fn positional_prompt_seeds_interactive_session() {
        let args =
            PagerArgs::try_parse_from(["qidi", "fix the bug"]).expect("positional prompt parses");
        assert_eq!(args.initial_prompt(), Some("fix the bug"));
        assert!(args.command.is_none());
        assert!(args.single.is_none());
    }
    #[test]
    fn bare_grok_has_no_initial_prompt() {
        let args = PagerArgs::try_parse_from(["qidi"]).expect("bare grok parses");
        assert_eq!(args.initial_prompt(), None);
    }
    #[test]
    fn initial_prompt_trims_and_ignores_whitespace_only() {
        let args = PagerArgs::try_parse_from(["qidi", "  spaced  "]).expect("padded prompt parses");
        assert_eq!(args.initial_prompt(), Some("spaced"));
        let blank = PagerArgs::try_parse_from(["qidi", "   "]).expect("blank prompt parses");
        assert_eq!(blank.initial_prompt(), None);
    }
    #[test]
    fn subcommand_takes_precedence_over_positional_prompt() {
        let args = PagerArgs::try_parse_from(["qidi", "logout"]).expect("subcommand parses");
        assert!(matches!(args.command, Some(Command::Logout)));
        assert!(args.prompt.is_none());
    }
    #[test]
    fn positional_prompt_conflicts_with_headless_single() {
        let err = PagerArgs::try_parse_from(["qidi", "-p", "headless", "interactive"])
            .expect_err("positional prompt + --single must conflict");
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }
    #[test]
    fn worktree_flag_and_initial_prompt_combine() {
        let a = PagerArgs::try_parse_from(["qidi", "do the thing", "-w"])
            .expect("prompt then bare -w parses");
        assert_eq!(a.initial_prompt(), Some("do the thing"));
        assert_eq!(a.worktree.as_deref(), Some(""));
        let b = PagerArgs::try_parse_from(["qidi", "--worktree=feat", "do the thing"])
            .expect("--worktree=name + positional parses");
        assert_eq!(b.initial_prompt(), Some("do the thing"));
        assert_eq!(b.worktree.as_deref(), Some("feat"));
        let c = PagerArgs::try_parse_from(["qidi", "-w", "x"]).expect("-w x parses");
        assert_eq!(c.worktree.as_deref(), Some("x"));
        assert_eq!(c.initial_prompt(), None);
    }
    #[test]
    fn trust_flag_parses_on_pager_and_alias() {
        let bare = PagerArgs::try_parse_from(["qidi"]).expect("bare grok parses");
        assert!(!bare.trust);
        let long = PagerArgs::try_parse_from(["qidi", "--trust"]).expect("--trust parses");
        assert!(long.trust);
        let alias =
            PagerArgs::try_parse_from(["qidi", "--trust-folder"]).expect("--trust-folder parses");
        assert!(alias.trust);
    }
    #[test]
    fn reasoning_effort_and_effort_alias_parse_same_field() {
        let long = PagerArgs::try_parse_from(["qidi", "--reasoning-effort", "high"])
            .expect("--reasoning-effort parses");
        assert_eq!(long.reasoning_effort.as_deref(), Some("high"));
        let alias =
            PagerArgs::try_parse_from(["qidi", "--effort", "high"]).expect("--effort alias parses");
        assert_eq!(alias.reasoning_effort.as_deref(), Some("high"));
    }
    #[test]
    fn reasoning_effort_accepts_max_and_remapped_ids() {
        let max = PagerArgs::try_parse_from(["qidi", "--effort", "max"]).expect("max parses");
        assert_eq!(max.reasoning_effort.as_deref(), Some("max"));
        let deep =
            PagerArgs::try_parse_from(["qidi", "--reasoning-effort", "deep"]).expect("deep parses");
        assert_eq!(deep.reasoning_effort.as_deref(), Some("deep"));
    }
    #[test]
    fn reasoning_effort_last_flag_wins_when_both_names_set() {
        let args =
            PagerArgs::try_parse_from(["qidi", "--reasoning-effort", "low", "--effort", "high"])
                .expect("both effort flag names parse");
        assert_eq!(args.reasoning_effort.as_deref(), Some("high"));
        let reverse =
            PagerArgs::try_parse_from(["qidi", "--effort", "high", "--reasoning-effort", "low"])
                .expect("both effort flag names parse (reverse order)");
        assert_eq!(reverse.reasoning_effort.as_deref(), Some("low"));
    }
    #[test]
    fn agent_args_effort_alias_parses() {
        let args = PagerArgs::try_parse_from(["qidi", "agent", "--effort", "max", "stdio"])
            .expect("agent --effort parses");
        let Command::Agent(agent) = args.command.expect("agent subcommand") else {
            panic!("expected agent subcommand");
        };
        assert_eq!(agent.reasoning_effort.as_deref(), Some("max"));
    }
    /// Pull the `HeadlessArgs` out of `agent headless <args>`.
    fn parse_headless(extra: &[&str]) -> HeadlessArgs {
        let mut argv = vec!["qidi", "agent", "headless"];
        argv.extend_from_slice(extra);
        let args = PagerArgs::try_parse_from(argv).expect("agent headless parses");
        let Command::Agent(agent) = args.command.expect("agent subcommand") else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Headless(headless)) = agent.mode else {
            panic!("expected headless mode");
        };
        headless
    }
    /// The qidi-named flags are canonical; the legacy grok-named flags remain
    /// visible aliases so existing scripts keep parsing.
    #[test]
    fn headless_ws_flags_accept_qidi_names_and_grok_aliases() {
        let qidi = parse_headless(&[
            "--qidi-ws-url",
            "wss://relay.example/ws",
            "--qidi-ws-origin",
            "https://relay.example",
        ]);
        assert_eq!(qidi.grok_ws_url.as_deref(), Some("wss://relay.example/ws"));
        assert_eq!(
            qidi.grok_ws_origin.as_deref(),
            Some("https://relay.example")
        );
        let grok = parse_headless(&[
            "--grok-ws-url",
            "wss://legacy.example/ws",
            "--grok-ws-origin",
            "https://legacy.example",
        ]);
        assert_eq!(grok.grok_ws_url.as_deref(), Some("wss://legacy.example/ws"));
        assert_eq!(
            grok.grok_ws_origin.as_deref(),
            Some("https://legacy.example")
        );
        let none = parse_headless(&[]);
        assert!(none.grok_ws_url.is_none() && none.grok_ws_origin.is_none());
    }

    /// Regression: a relative `--cwd` used to be applied twice — chdir in
    /// `parse_and_apply_cwd`, then `dunce::canonicalize(<relative>)` in
    /// headless *after* the chdir (→ `os error 3`). The pure resolver must
    /// normalize against the explicit base. Touches no process state.
    #[test]
    fn resolve_cwd_makes_relative_absolute_against_base() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let rel = PathBuf::from("sub").join("dir");
        std::fs::create_dir_all(tmp.path().join(&rel)).expect("create rel dir");
        let resolved = resolve_cwd(Some(rel.clone()), tmp.path())
            .expect("relative --cwd must resolve")
            .expect("relative --cwd must yield Some");
        assert!(resolved.is_absolute(), "got non-absolute {resolved:?}");
        assert_eq!(
            dunce::canonicalize(&resolved).expect("canonicalize resolved"),
            dunce::canonicalize(tmp.path().join(&rel)).expect("canonicalize base.join(rel)"),
            "resolved cwd must equal base.join(rel) after canonicalization"
        );
    }

    /// An absolute `--cwd` is already usable by callers; it must come back
    /// unchanged rather than being re-derived from the base.
    #[test]
    fn resolve_cwd_keeps_absolute_unchanged() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let abs = std::path::absolute(tmp.path()).expect("absolute dir");
        let resolved = resolve_cwd(Some(abs.clone()), Path::new("ignored-base"))
            .expect("absolute --cwd must resolve")
            .expect("absolute --cwd must yield Some");
        assert_eq!(resolved, abs);
    }

    /// No `--cwd` stays absent.
    #[test]
    fn resolve_cwd_passes_none_through() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(resolve_cwd(None, tmp.path()).expect("no --cwd"), None);
    }

    /// A missing target still gets through `absolute` (purely lexical; no
    /// filesystem access). Existence is enforced by `set_current_dir`, which
    /// keeps the existing `Failed to set working directory to ...` semantics.
    #[test]
    fn resolve_cwd_absolute_succeeds_for_missing_path() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = PathBuf::from("qidi-cwd-missing-dir");
        let resolved = resolve_cwd(Some(missing.clone()), tmp.path())
            .expect("absolute must not stat the path")
            .expect("missing --cwd must still yield Some");
        assert!(resolved.is_absolute(), "got non-absolute {resolved:?}");
        assert!(resolved.ends_with(&missing), "got {resolved:?}");
    }

    #[test]
    fn serve_attach_flag_parses_and_defaults_off() {
        let attached = PagerArgs::try_parse_from(["grok", "agent", "serve", "--attach"])
            .expect("serve --attach parses");
        let Some(Command::Agent(agent)) = attached.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Serve(serve)) = agent.mode else {
            panic!("expected serve subcommand");
        };
        assert!(serve.attach);

        let direct =
            PagerArgs::try_parse_from(["grok", "agent", "serve"]).expect("direct serve parses");
        let Some(Command::Agent(agent)) = direct.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Serve(serve)) = agent.mode else {
            panic!("expected serve subcommand");
        };
        assert!(!serve.attach);
    }

    #[test]
    fn devices_subcommands_parse() {
        let listed = PagerArgs::try_parse_from(["grok", "agent", "devices", "list"])
            .expect("devices list parses");
        let Some(Command::Agent(agent)) = listed.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Devices(devices)) = agent.mode else {
            panic!("expected devices subcommand");
        };
        assert!(matches!(devices.action, DevicesCmd::List));
        assert!(devices.device_store.is_none());

        let created = PagerArgs::try_parse_from([
            "grok", "agent", "devices", "create", "--name", "Pixel 8", "--json",
        ])
        .expect("devices create parses");
        let Some(Command::Agent(agent)) = created.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Devices(devices)) = agent.mode else {
            panic!("expected devices subcommand");
        };
        match devices.action {
            DevicesCmd::Create { name, json } => {
                assert_eq!(name, "Pixel 8");
                assert!(json);
            }
            other => panic!("expected create, got {other:?}"),
        }

        let revoked = PagerArgs::try_parse_from([
            "grok",
            "agent",
            "devices",
            "--device-store",
            "/tmp/devices.json",
            "revoke",
            "dev_01J",
        ])
        .expect("devices revoke parses");
        let Some(Command::Agent(agent)) = revoked.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Devices(devices)) = agent.mode else {
            panic!("expected devices subcommand");
        };
        assert_eq!(
            devices.device_store.as_deref(),
            Some(std::path::Path::new("/tmp/devices.json"))
        );
        match devices.action {
            DevicesCmd::Revoke { device_id } => assert_eq!(device_id, "dev_01J"),
            other => panic!("expected revoke, got {other:?}"),
        }
    }

    #[test]
    fn pairing_create_parses_with_defaults_and_overrides() {
        let default = PagerArgs::try_parse_from(["grok", "agent", "pairing", "create"])
            .expect("pairing create parses");
        let Some(Command::Agent(agent)) = default.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Pairing(pairing)) = agent.mode else {
            panic!("expected pairing subcommand");
        };
        assert!(pairing.pairing_store.is_none());
        match pairing.action {
            PairingCmd::Create {
                ttl,
                device_name,
                json,
            } => {
                assert_eq!(ttl, 300, "default TTL is five minutes");
                assert!(device_name.is_none());
                assert!(!json);
            }
            other => panic!("expected create, got {other:?}"),
        }

        let explicit = PagerArgs::try_parse_from([
            "grok",
            "agent",
            "pairing",
            "--pairing-store",
            "/tmp/pairing.json",
            "create",
            "--ttl",
            "60",
            "--device-name",
            "Pixel 8",
            "--json",
        ])
        .expect("pairing create with overrides parses");
        let Some(Command::Agent(agent)) = explicit.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Pairing(pairing)) = agent.mode else {
            panic!("expected pairing subcommand");
        };
        assert_eq!(
            pairing.pairing_store.as_deref(),
            Some(std::path::Path::new("/tmp/pairing.json"))
        );
        match pairing.action {
            PairingCmd::Create {
                ttl,
                device_name,
                json,
            } => {
                assert_eq!(ttl, 60);
                assert_eq!(device_name.as_deref(), Some("Pixel 8"));
                assert!(json);
            }
            other => panic!("expected create, got {other:?}"),
        }
    }

    #[test]
    fn pairing_ttl_outside_60_3600_is_rejected() {
        for ttl in ["59", "0", "3601"] {
            assert!(
                PagerArgs::try_parse_from(["grok", "agent", "pairing", "create", "--ttl", ttl])
                    .is_err(),
                "ttl {ttl} must be rejected by the CLI range check"
            );
        }
        for ttl in ["60", "300", "3600"] {
            assert!(
                PagerArgs::try_parse_from(["grok", "agent", "pairing", "create", "--ttl", ttl])
                    .is_ok(),
                "ttl {ttl} must be accepted"
            );
        }
    }

    #[test]
    fn serve_pairing_store_flag_parses() {
        let default =
            PagerArgs::try_parse_from(["grok", "agent", "serve"]).expect("direct serve parses");
        let Some(Command::Agent(agent)) = default.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Serve(serve)) = agent.mode else {
            panic!("expected serve subcommand");
        };
        assert!(serve.pairing_store.is_none());

        let explicit = PagerArgs::try_parse_from([
            "grok",
            "agent",
            "serve",
            "--pairing-store",
            "/tmp/pairing.json",
        ])
        .expect("serve --pairing-store parses");
        let Some(Command::Agent(agent)) = explicit.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Serve(serve)) = agent.mode else {
            panic!("expected serve subcommand");
        };
        assert_eq!(
            serve.pairing_store.as_deref(),
            Some(std::path::Path::new("/tmp/pairing.json"))
        );
    }

    #[test]
    fn serve_device_flags_parse_and_default_to_legacy_friendly() {
        let default =
            PagerArgs::try_parse_from(["grok", "agent", "serve"]).expect("direct serve parses");
        let Some(Command::Agent(agent)) = default.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Serve(serve)) = agent.mode else {
            panic!("expected serve subcommand");
        };
        assert!(serve.device_store.is_none());
        assert!(!serve.no_legacy_secret, "legacy fallback is the default");

        let hardened = PagerArgs::try_parse_from([
            "grok",
            "agent",
            "serve",
            "--device-store",
            "/tmp/devices.json",
            "--no-legacy-secret",
        ])
        .expect("hardened serve parses");
        let Some(Command::Agent(agent)) = hardened.command else {
            panic!("expected agent subcommand");
        };
        let Some(AgentCmd::Serve(serve)) = agent.mode else {
            panic!("expected serve subcommand");
        };
        assert_eq!(
            serve.device_store.as_deref(),
            Some(std::path::Path::new("/tmp/devices.json"))
        );
        assert!(serve.no_legacy_secret);
    }

    #[test]
    fn serve_attach_reports_leader_owned_policy_flags() {
        let cases: &[(&[&str], &[&str])] = &[
            (
                &[
                    "grok",
                    "--model",
                    "leader-model",
                    "agent",
                    "serve",
                    "--attach",
                ],
                &["--model"],
            ),
            (
                &[
                    "grok",
                    "agent",
                    "--model",
                    "leader-model",
                    "serve",
                    "--attach",
                ],
                &["--model"],
            ),
            (
                &["grok", "agent", "--yolo", "serve", "--attach"],
                &["--yolo"],
            ),
            (
                &[
                    "grok",
                    "--permission-mode",
                    "auto",
                    "agent",
                    "serve",
                    "--attach",
                ],
                &["--permission-mode"],
            ),
            (
                &[
                    "grok",
                    "agent",
                    "--plugin-dir",
                    "/tmp/plugin",
                    "serve",
                    "--attach",
                ],
                &["--plugin-dir"],
            ),
            (
                &[
                    "qidi",
                    "agent",
                    "--grok-ws-url",
                    "wss://leader",
                    "serve",
                    "--attach",
                ],
                &["--grok-ws-url"],
            ),
            (
                &[
                    "qidi",
                    "agent",
                    "--grok-ws-origin",
                    "https://leader",
                    "serve",
                    "--attach",
                ],
                &["--grok-ws-origin"],
            ),
            (
                &[
                    "grok",
                    "agent",
                    "serve",
                    "--attach",
                    "--grok-ws-url",
                    "wss://leader",
                ],
                &["--grok-ws-url"],
            ),
            (
                &[
                    "grok",
                    "agent",
                    "serve",
                    "--attach",
                    "--grok-ws-origin",
                    "https://leader",
                ],
                &["--grok-ws-origin"],
            ),
        ];
        for (argv, expected) in cases {
            let args = PagerArgs::try_parse_from(*argv).expect("case should parse");
            let conflicts = args.attach_policy_conflicts();
            for flag in *expected {
                assert!(
                    conflicts.contains(flag),
                    "{argv:?}: expected {flag} in {conflicts:?}"
                );
            }
        }
    }

    #[test]
    fn direct_serve_keeps_leader_owned_policy_flags() {
        let args = PagerArgs::try_parse_from([
            "grok",
            "agent",
            "--model",
            "direct-model",
            "serve",
            "--grok-ws-url",
            "wss://direct",
        ])
        .expect("direct serve policy flags parse");
        assert!(args.attach_policy_conflicts().is_empty());
    }

    #[test]
    fn headless_timeout_defaults_to_1800_and_zero_disables() {
        let default = PagerArgs::try_parse_from(["qidi", "-p", "hi"]).expect("parse default");
        assert_eq!(default.timeout_secs, 1800);
        let disabled =
            PagerArgs::try_parse_from(["qidi", "-p", "hi", "--timeout", "0"]).expect("parse zero");
        assert_eq!(disabled.timeout_secs, 0);
    }

    #[test]
    fn serve_attach_allows_transport_and_leader_socket_flags() {
        let args = PagerArgs::try_parse_from([
            "grok",
            "agent",
            "serve",
            "--attach",
            "--leader-socket",
            "/tmp/leader-test.sock",
            "--bind",
            "127.0.0.1:2420",
            "--channel-capacity",
            "8",
        ])
        .expect("attach transport flags parse");
        assert!(args.attach_policy_conflicts().is_empty());
    }
}

/// `qidi vault <subcommand>` arguments.
#[derive(Debug, Clone, clap::Args)]
pub struct VaultArgs {
    #[command(subcommand)]
    pub command: VaultCommand,
}

#[derive(Debug, Clone, clap::Subcommand)]
pub enum VaultCommand {
    /// Add an account (password read from prompt or stdin)
    Add(VaultAddArgs),
    /// List account metadata (never prints passwords or TOTP secrets)
    List {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Remove an account by name or id
    Remove {
        /// Account name or id.
        account: String,
    },
    /// Print the current TOTP code for an account
    Totp {
        /// Account name or id.
        account: String,
    },
    /// Lock the vault for this process (lock is session-scoped)
    Lock,
    /// Show vault lock/status information
    Status {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Verify the vault can be unlocked/decrypted
    Unlock,
}

#[derive(Debug, Clone, clap::Args)]
pub struct VaultAddArgs {
    /// Unique account name (e.g. "小红书主号").
    pub name: String,
    /// Login username.
    pub username: String,
    /// Optional platform label.
    #[arg(long)]
    pub platform: Option<String>,
    /// Optional login URL.
    #[arg(long)]
    pub url: Option<String>,
    /// Optional Base32 TOTP secret or otpauth:// URI.
    #[arg(long)]
    pub totp_secret: Option<String>,
    /// Optional notes.
    #[arg(long)]
    pub notes: Option<String>,
    /// Read the password from stdin (one line) instead of prompting without echo.
    #[arg(long)]
    pub password_stdin: bool,
}
