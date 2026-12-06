use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::VoiceError;

/// STT transport selector, parsed from `[voice].backend`.
///
/// `Remote` (default) streams mic audio to the xAI STT WebSocket; `Local` runs a
/// configured offline engine (SenseVoice / whisper.cpp) over a captured WAV.
/// Wire values are `"remote"` and `"local"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceBackend {
    /// xAI streaming STT over WebSocket (default).
    #[default]
    Remote,
    /// Local offline STT engine over a captured WAV.
    Local,
}

/// Offline STT engine used when [`VoiceConfig::backend`] is [`VoiceBackend::Local`].
///
/// Explicit serde renames keep the wire values stable regardless of the derive's
/// case convention: `"sensevoice"` / `"whisper-cpp"` / `"faster-whisper"`.
/// Defaults to SenseVoice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalSttEngine {
    /// SenseVoice CLI (`--sensevoice-model=<model> --tokens=<tokens> <wav>`).
    #[default]
    #[serde(rename = "sensevoice")]
    SenseVoice,
    /// whisper.cpp CLI (`-nt -m <model> -f <wav> -l <lang>`).
    #[serde(rename = "whisper-cpp")]
    WhisperCpp,
    /// faster-whisper (CTranslate2) via `python -c <embedded script>`
    /// (`--model-dir <dir> --wav <wav> --language <zh|en> --threads <n>`).
    #[serde(rename = "faster-whisper")]
    FasterWhisper,
}

/// Local offline STT knobs, parsed from the optional `[voice.local]` table.
///
/// Every field has a default so a `[voice]` table without `[voice.local]` (or an
/// old config with no local knobs at all) still parses, and remote-only setups
/// are unaffected. `binary_path` / `model_dir` default to empty; the local
/// reader only rejects an unset binary when it is actually asked to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalVoiceConfig {
    /// Engine adapter (argument layout) to run.
    pub engine: LocalSttEngine,
    /// Engine executable (`argv[0]`); only validated when local mode runs.
    pub binary_path: PathBuf,
    /// Directory holding the engine model files.
    pub model_dir: PathBuf,
    /// Hard timeout for a single engine invocation, in seconds. Default 30;
    /// values below 1 are clamped to 1 second at use time.
    pub timeout_secs: u64,
    /// Maximum audio accumulated per utterance, in seconds. Default 60; values
    /// below 1 are clamped to 1 second at use time. Capture keeps running
    /// (discarding audio) past the cap until push-to-talk is released.
    pub max_capture_secs: u64,
    /// CPU threads passed to the engine (`--threads` for faster-whisper).
    /// Default 6; clamped to `1..=64` when building engine arguments.
    pub threads: u32,
}

impl Default for LocalVoiceConfig {
    fn default() -> Self {
        Self {
            engine: LocalSttEngine::SenseVoice,
            binary_path: PathBuf::new(),
            model_dir: PathBuf::new(),
            timeout_secs: 30,
            max_capture_secs: 60,
            threads: 6,
        }
    }
}

/// Voice settings for the STT transport.
///
/// Carries the transport knobs parsed from optional `[voice]` in
/// `~/.qidi/config.toml` (STT URL pieces, language, sample rate, endpointing)
/// plus two `#[serde(skip)]` request-identity fields the pager stamps in after
/// parsing (documented on the fields below). [`VoiceConfig::backend`] selects
/// the remote xAI WebSocket backend (default) or the local offline engine
/// configured by [`VoiceConfig::local`]. Whether voice is available is still
/// resolved by the pager (GA default on; remote kill switch / `QIDI_VOICE_MODE`
/// override). All serde fields have defaults, so the `[voice]` table is optional.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceConfig {
    pub api_base: String,
    pub stt_ws_path: String,
    /// Which STT backend to run: remote xAI streaming (default) or local offline.
    pub backend: VoiceBackend,
    /// Local offline engine settings; ignored when `backend = "remote"`.
    pub local: LocalVoiceConfig,
    /// Preferred STT language: a catalog code from [`crate::STT_LANGUAGES`], or
    /// the client-only sentinel `"auto"` (system locale). Resolved to a concrete
    /// API code via [`crate::language_for_api`] at connect time — never send the
    /// raw field when it may be `"auto"`.
    pub language: String,
    pub sample_rate: u32,
    pub stt_endpointing_ms: u32,
    pub stt_interim_results: bool,

    /// Request-identity headers attached to every STT handshake so the backend
    /// can attribute and meter voice usage by client — mirroring the
    /// `x-grok-client-identifier` / `User-Agent` headers the sampler and imagine
    /// request paths send. These are **runtime identity, not user config**:
    /// `#[serde(skip)]` keeps them out of the parsed `[voice]` table (a user
    /// can't spoof them) and the pager fills them in after parsing. Empty →
    /// the corresponding header is omitted.
    ///
    /// `x-grok-client-identifier` value (e.g. `"grok-shell"`).
    #[serde(skip)]
    pub client_identifier: String,
    /// `User-Agent` value (e.g. `"grok-shell/1.2.3 (macos; aarch64)"`).
    #[serde(skip)]
    pub user_agent: String,

    /// Non-`None` when a *present* `[voice]` table failed to parse.
    ///
    /// Such a config is **not usable**: callers must disable voice instead of
    /// selecting a backend ([`VoiceConfig::is_usable`]). It never falls back to
    /// the remote default, because a typo in `backend = "local"` would then
    /// silently upload the audio the user meant to keep on-device. Voice is
    /// built through [`VoiceConfig::disabled_by_config_error`] on that path.
    #[serde(skip)]
    pub config_error: Option<String>,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            api_base: "https://api.x.ai".into(),
            stt_ws_path: "/v1/stt".into(),
            backend: VoiceBackend::Remote,
            local: LocalVoiceConfig::default(),
            language: "en".into(),
            sample_rate: 16_000,
            stt_endpointing_ms: 400,
            stt_interim_results: true,
            client_identifier: String::new(),
            user_agent: String::new(),
            config_error: None,
        }
    }
}

impl VoiceConfig {
    /// Build the streaming-STT WebSocket URL.
    ///
    /// Only TLS endpoints are allowed: an `https://` / `wss://` (or scheme-less)
    /// `api_base` maps to `wss://`. An `http://`/`ws://` `api_base` is rejected with a
    /// [`VoiceError::Config`] rather than silently downgrading, since the bearer
    /// token is sent as a header on this connection and must never traverse a
    /// plaintext socket.
    pub fn stt_ws_url(&self) -> Result<String, VoiceError> {
        ws_url(&self.api_base, &self.stt_ws_path)
    }

    /// Parse `[voice]` from the root of an effective config document,
    /// *failing closed*.
    ///
    /// A missing table yields defaults. A *present but invalid* table is an
    /// error: silently reverting to the defaults would select
    /// [`VoiceBackend::Remote`] and could upload audio the user configured to
    /// keep on-device (`backend = "local"` with a typo'd enum value). Callers
    /// must disable voice on `Err` rather than run a backend.
    pub fn try_from_config_table(root: &toml::Table) -> Result<Self, VoiceError> {
        let Some(value) = root.get("voice") else {
            return Ok(Self::default());
        };
        value.clone().try_into().map_err(|error| {
            VoiceError::Config(format!(
                "invalid [voice] config ({error}); voice disabled rather than \
                 falling back to the remote backend"
            ))
        })
    }

    /// Infallible wrapper over [`Self::try_from_config_table`].
    ///
    /// A *present but invalid* `[voice]` table yields
    /// [`Self::disabled_by_config_error`]: a config that is not usable
    /// ([`Self::is_usable`] is `false`) and cannot reach the remote backend.
    /// Prefer `try_from_config_table` where the error can be surfaced to the
    /// user.
    pub fn from_config_table(root: &toml::Table) -> Self {
        match Self::try_from_config_table(root) {
            Ok(config) => config,
            Err(error) => {
                tracing::warn!(error = %error, "invalid [voice] config; voice disabled");
                Self::disabled_by_config_error(error.to_string())
            }
        }
    }

    /// The fail-closed representation of an unparseable `[voice]` table.
    ///
    /// `config_error` carries the reason (user-facing) and `backend` is pinned
    /// to [`VoiceBackend::Local`], so no code path can select the remote
    /// (network upload) backend from a config the user never successfully
    /// specified. `run_voice_pipeline` refuses to open a session for such a
    /// config, so the pinned backend is never actually run either.
    pub fn disabled_by_config_error(error: impl Into<String>) -> Self {
        Self {
            backend: VoiceBackend::Local,
            config_error: Some(error.into()),
            ..Self::default()
        }
    }

    /// Whether this config may select a backend at all (`[voice]` parsed).
    pub fn is_usable(&self) -> bool {
        self.config_error.is_none()
    }
}

fn ws_url(api_base: &str, path: &str) -> Result<String, VoiceError> {
    let base = api_base.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    if base.starts_with("http://") || base.starts_with("ws://") {
        return Err(VoiceError::Config(format!(
            "insecure voice api_base {api_base:?}: voice requires a TLS endpoint \
             (https:// / wss://). Refusing to send the bearer token over a \
             plaintext connection."
        )));
    }
    let host = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("wss://"))
        .unwrap_or(base);
    Ok(format!("wss://{host}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_stt_ws_uses_wss() {
        let cfg = VoiceConfig::default();
        assert_eq!(cfg.stt_ws_url().unwrap(), "wss://api.x.ai/v1/stt");
    }

    #[test]
    fn scheme_less_api_base_uses_wss() {
        let cfg = VoiceConfig {
            api_base: "api.x.ai".into(),
            ..VoiceConfig::default()
        };
        assert_eq!(cfg.stt_ws_url().unwrap(), "wss://api.x.ai/v1/stt");
    }

    #[test]
    fn wss_api_base_is_not_doubled() {
        let cfg = VoiceConfig {
            api_base: "wss://api.x.ai".into(),
            ..VoiceConfig::default()
        };
        assert_eq!(cfg.stt_ws_url().unwrap(), "wss://api.x.ai/v1/stt");
    }

    #[test]
    fn http_api_base_is_rejected_not_downgraded() {
        let cfg = VoiceConfig {
            api_base: "http://localhost:8080".into(),
            ..VoiceConfig::default()
        };
        let err = cfg.stt_ws_url().unwrap_err();
        assert!(matches!(err, VoiceError::Config(_)), "got {err:?}");
    }

    #[test]
    fn ws_api_base_is_rejected() {
        let cfg = VoiceConfig {
            api_base: "ws://localhost:8080".into(),
            ..VoiceConfig::default()
        };
        assert!(cfg.stt_ws_url().is_err());
    }

    /// Legacy / unknown keys — including the removed local `enabled` opt-out —
    /// must be ignored without failing the parse (no `deny_unknown_fields`), so
    /// old configs still load (the key is now a silent no-op; the pager owns the
    /// voice gate — default on, remote kill switch / `QIDI_VOICE_MODE`).
    #[test]
    fn ignores_additional_fields() {
        let raw = r#"
[voice]
enabled = false
push_to_talk = true
language = "es"
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let cfg = VoiceConfig::from_config_table(&table);
        // Known fields still apply; unknown/legacy keys are dropped silently.
        assert_eq!(cfg.language, "es");
        assert_eq!(cfg.sample_rate, 16_000);
    }

    /// `client_identifier` / `user_agent` are `#[serde(skip)]` runtime identity,
    /// not user config: a value placed in `[voice]` must be ignored so a user
    /// can't spoof the attribution headers. The pager stamps them after parsing.
    #[test]
    fn identity_fields_are_not_parsed_from_config() {
        let raw = r#"
[voice]
client_identifier = "spoofed"
user_agent = "malicious/9.9"
language = "es"
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let cfg = VoiceConfig::from_config_table(&table);
        assert_eq!(cfg.language, "es", "ordinary fields still parse");
        assert!(
            cfg.client_identifier.is_empty(),
            "client_identifier must not be settable via config"
        );
        assert!(
            cfg.user_agent.is_empty(),
            "user_agent must not be settable via config"
        );
    }

    #[test]
    fn backend_defaults_to_remote() {
        let cfg = VoiceConfig::default();
        assert_eq!(cfg.backend, VoiceBackend::Remote);
        assert_eq!(cfg.local, LocalVoiceConfig::default());
        assert_eq!(cfg.local.engine, LocalSttEngine::SenseVoice);
        assert_eq!(cfg.local.timeout_secs, 30);
        assert_eq!(cfg.local.max_capture_secs, 60);
        assert_eq!(cfg.local.threads, 6, "threads defaults to 6");
        assert!(cfg.local.binary_path.as_os_str().is_empty());
        assert!(cfg.local.model_dir.as_os_str().is_empty());
    }

    /// A `[voice]` table with only remote knobs (no `backend` / `[voice.local]`)
    /// must keep the pre-local behavior: remote backend, local defaults.
    #[test]
    fn old_config_without_local_knobs_parses() {
        let raw = r#"
[voice]
api_base = "https://api.x.ai"
language = "ja"
sample_rate = 8000
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let cfg = VoiceConfig::from_config_table(&table);
        assert_eq!(cfg.backend, VoiceBackend::Remote);
        assert_eq!(cfg.local, LocalVoiceConfig::default());
        assert_eq!(cfg.language, "ja");
        assert_eq!(cfg.sample_rate, 8000);
    }

    #[test]
    fn local_config_parses_all_fields() {
        let raw = r#"
[voice]
backend = "local"
language = "zh"

[voice.local]
engine = "whisper-cpp"
binary_path = "C:/tools/whisper-cli.exe"
model_dir = "C:/models/whisper"
timeout_secs = 45
max_capture_secs = 20
threads = 12
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let cfg = VoiceConfig::from_config_table(&table);
        assert_eq!(cfg.backend, VoiceBackend::Local);
        assert_eq!(cfg.language, "zh");
        assert_eq!(cfg.local.engine, LocalSttEngine::WhisperCpp);
        assert_eq!(
            cfg.local.binary_path,
            PathBuf::from("C:/tools/whisper-cli.exe")
        );
        assert_eq!(cfg.local.model_dir, PathBuf::from("C:/models/whisper"));
        assert_eq!(cfg.local.timeout_secs, 45);
        assert_eq!(cfg.local.max_capture_secs, 20);
        assert_eq!(cfg.local.threads, 12);
    }

    /// The faster-whisper engine uses the explicit wire name `faster-whisper`,
    /// and `threads` parses from `[voice.local]`.
    #[test]
    fn faster_whisper_config_parses_engine_and_threads() {
        let raw = r#"
[voice]
backend = "local"
language = "en"

[voice.local]
engine = "faster-whisper"
binary_path = "C:/Python312/python.exe"
model_dir = "C:/models/faster-whisper-small"
threads = 8
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let cfg = VoiceConfig::from_config_table(&table);
        assert_eq!(cfg.backend, VoiceBackend::Local);
        assert_eq!(cfg.local.engine, LocalSttEngine::FasterWhisper);
        assert_eq!(
            cfg.local.binary_path,
            PathBuf::from("C:/Python312/python.exe")
        );
        assert_eq!(
            cfg.local.model_dir,
            PathBuf::from("C:/models/faster-whisper-small")
        );
        assert_eq!(cfg.local.threads, 8);
        // Unspecified knobs keep their defaults.
        assert_eq!(cfg.local.timeout_secs, 30);
        assert_eq!(cfg.local.max_capture_secs, 60);
    }

    #[test]
    fn local_config_defaults_when_table_partial() {
        let raw = r#"
[voice]
backend = "local"

[voice.local]
engine = "sensevoice"
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let cfg = VoiceConfig::from_config_table(&table);
        assert_eq!(cfg.local.engine, LocalSttEngine::SenseVoice);
        assert_eq!(cfg.local.timeout_secs, 30);
        assert_eq!(cfg.local.max_capture_secs, 60);
        assert_eq!(cfg.local.threads, 6);
    }

    /// A present-but-invalid `[voice]` table must **not** fall back to the
    /// remote defaults (that would upload audio meant for the local engine):
    /// the fallible parse errors and the infallible wrapper yields an unusable,
    /// non-remote config.
    #[test]
    fn invalid_voice_table_fails_closed_instead_of_remote_fallback() {
        let raw = r#"
[voice]
backend = "local-offline"
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let err = VoiceConfig::try_from_config_table(&table).unwrap_err();
        assert!(matches!(err, VoiceError::Config(_)), "got {err:?}");

        let cfg = VoiceConfig::from_config_table(&table);
        assert!(!cfg.is_usable(), "invalid [voice] must disable voice");
        assert_eq!(
            cfg.backend,
            VoiceBackend::Local,
            "an unusable config must not point at the remote upload backend"
        );
        assert!(
            cfg.config_error
                .as_deref()
                .is_some_and(|e| e.contains("backend")),
            "config_error must carry the parse failure: {:?}",
            cfg.config_error
        );
        assert_ne!(
            cfg,
            VoiceConfig::default(),
            "falling back to the remote defaults is the bug under test"
        );
    }

    /// A missing `[voice]` table is not an error: voice keeps its defaults.
    #[test]
    fn missing_voice_table_stays_usable() {
        let table: toml::Table = toml::from_str("[ui]\ntheme = \"dark\"").unwrap();
        let cfg = VoiceConfig::try_from_config_table(&table).unwrap();
        assert_eq!(cfg, VoiceConfig::default());
        assert!(cfg.is_usable());
        assert!(cfg.config_error.is_none());
    }

    /// `config_error` is runtime state (`#[serde(skip)]`), never user config.
    #[test]
    fn config_error_is_not_settable_from_config() {
        let raw = r#"
[voice]
language = "es"
config_error = "hand-written"
"#;
        let table: toml::Table = toml::from_str(raw).unwrap();
        let cfg = VoiceConfig::from_config_table(&table);
        assert_eq!(cfg.language, "es");
        assert!(
            cfg.config_error.is_none(),
            "config_error must not be settable via config"
        );
    }

    #[test]
    fn local_engine_wire_names_are_explicit() {
        let parse_engine = |raw: &str| -> LocalSttEngine {
            let table: toml::Table = toml::from_str(raw).unwrap();
            VoiceConfig::from_config_table(&table).local.engine
        };
        assert_eq!(
            parse_engine("[voice.local]\nengine = \"sensevoice\""),
            LocalSttEngine::SenseVoice
        );
        assert_eq!(
            parse_engine("[voice.local]\nengine = \"whisper-cpp\""),
            LocalSttEngine::WhisperCpp
        );
        assert_eq!(
            parse_engine("[voice.local]\nengine = \"faster-whisper\""),
            LocalSttEngine::FasterWhisper
        );
        // Serialized back with the same wire values.
        assert_eq!(
            serde_json::to_string(&LocalSttEngine::SenseVoice).unwrap(),
            "\"sensevoice\""
        );
        assert_eq!(
            serde_json::to_string(&LocalSttEngine::WhisperCpp).unwrap(),
            "\"whisper-cpp\""
        );
        assert_eq!(
            serde_json::to_string(&LocalSttEngine::FasterWhisper).unwrap(),
            "\"faster-whisper\""
        );
        assert_eq!(
            serde_json::to_string(&VoiceBackend::Remote).unwrap(),
            "\"remote\""
        );
        assert_eq!(
            serde_json::to_string(&VoiceBackend::Local).unwrap(),
            "\"local\""
        );
    }
}
