//! `qidi doctor` — redacted, user-pasteable diagnostic snapshot.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

use anyhow::Result;
use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::agent::config::{Config, ModelEntry};
use crate::config::ConfigLayers;

const SCHEMA_VERSION: u32 = 1;
pub const EXIT_OK: i32 = 0;
pub const EXIT_CONFIG_ERROR: i32 = 2;
pub const EXIT_NETWORK_ERROR: i32 = 3;

/// CLI flags for `qidi doctor`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DoctorOptions {
    pub json: bool,
    pub offline: bool,
    pub check_network: bool,
}

/// Single redaction choke point. Every emitted string passes through here.
pub mod redact {
    use super::*;

    static AUTH_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(authorization)\b\s*[:=]\s*[^\r\n,;]+").expect("auth header regex")
    });
    static URL_USERINFO_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)([a-z][a-z0-9+.-]*://)([^\s/@:]+):([^\s/@]+)@")
            .expect("url userinfo regex")
    });

    /// Mask a secret to a stable preview (`sk-****abcd`); never returns the raw value.
    pub fn mask_secret(raw: &str) -> String {
        let t = raw.trim();
        if t.is_empty() {
            return "<none>".to_string();
        }
        if is_safe_placeholder(t) {
            return t.to_string();
        }
        if t.chars().count() <= 8 {
            return "****".to_string();
        }
        let (prefix, rest) = if let Some(idx) = t.find('-') {
            let p = &t[..=idx];
            let pl = p.to_ascii_lowercase();
            if matches!(pl.as_str(), "sk-" | "xai-" | "ghp-" | "gho-" | "ghs-") {
                (p, &t[idx + 1..])
            } else {
                ("", t)
            }
        } else {
            ("", t)
        };
        let tail: String = rest
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("{prefix}****{tail}")
    }

    fn is_safe_placeholder(s: &str) -> bool {
        let t = s.trim();
        t.contains("****")
            || t.eq_ignore_ascii_case("<none>")
            || t.eq_ignore_ascii_case("<redacted>")
            || (t.starts_with('<') && t.ends_with('>'))
            || (t.starts_with('[') && t.ends_with(']'))
    }

    /// Redact credentials/URL credentials from free text.
    pub fn redact_text(input: &str) -> String {
        let mut s = cf_secrets::redact_secrets(input).into_owned();
        s = AUTH_HEADER_RE
            .replace_all(&s, "$1: [REDACTED]")
            .into_owned();
        s = URL_USERINFO_RE
            .replace_all(&s, "${1}<redacted>@")
            .into_owned();
        s
    }

    fn is_sensitive_json_field(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        if lower == "key" {
            return false;
        }
        matches!(
            lower.as_str(),
            "api_key"
                | "password"
                | "passwd"
                | "token"
                | "secret"
                | "authorization"
                | "x-api-key"
                | "x-auth-token"
                | "credentials"
                | "credential"
        ) || lower.ends_with("_api_key")
            || lower.ends_with("_token")
            || lower.ends_with("_password")
            || lower.ends_with("_secret")
            || lower.ends_with("_authorization")
            || lower.ends_with("_credentials")
    }

    fn redact_sensitive_value(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::String(s) => {
                if is_safe_placeholder(s) {
                    return;
                }
                if s.trim().is_empty() {
                    *s = "<none>".to_string();
                } else {
                    *s = mask_secret(s);
                }
            }
            serde_json::Value::Array(arr) => {
                for x in arr.iter_mut() {
                    redact_sensitive_value(x);
                }
            }
            serde_json::Value::Object(map) => {
                for x in map.values_mut() {
                    redact_sensitive_value(x);
                }
            }
            _ => {}
        }
    }

    /// Walk a JSON document: sensitive field names are masked, all other strings
    /// pass through [`redact_text`]. Only serializer-side redaction path.
    pub fn redact_json_value(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for (k, v) in map.iter_mut() {
                    if is_sensitive_json_field(k) {
                        redact_sensitive_value(v);
                    } else {
                        redact_json_value(v);
                    }
                }
            }
            serde_json::Value::Array(arr) => {
                for v in arr.iter_mut() {
                    redact_json_value(v);
                }
            }
            serde_json::Value::String(s) => {
                let replaced = redact_text(s);
                if replaced != *s {
                    *s = replaced;
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub schema_version: u32,
    pub status: String,
    pub version: String,
    pub commit: String,
    pub platform: String,
    pub build_target: String,
    pub build: String,
    pub os: String,
    pub arch: String,
    pub terminal: String,
    pub shell: String,
    pub locale: String,
    pub qidi_home: String,
    pub config_source: String,
    pub config_status: String,
    pub config_error: Option<String>,
    pub config_paths: Vec<ConfigPathInfo>,
    pub config_entries: Vec<ConfigEntry>,
    pub workspace: WorkspaceInfo,
    pub features: FeatureStatus,
    pub models: ModelSection,
    pub security: SecurityInfo,
    pub sessions: SessionsInfo,
    pub diagnostics: DiagnosticsInfo,
    pub network: NetworkInfo,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigPathInfo {
    pub role: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigEntry {
    pub key: String,
    pub value: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub cwd: String,
    pub project_root: Option<String>,
    pub project_trusted: bool,
    pub project_config_paths: Vec<String>,
    pub project_instructions_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureStatus {
    pub lsp_tools: Option<bool>,
    pub tool_search: Option<bool>,
    pub web_fetch: Option<bool>,
    pub write_file: Option<bool>,
    pub ask_user_question: Option<bool>,
    pub symbol_index: String,
    pub lsp_servers: Vec<LspStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LspStatus {
    pub name: String,
    pub command: String,
    pub source: String,
    pub untrusted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSection {
    pub provider: String,
    pub model: String,
    pub base_url_host: String,
    pub api_key: String,
    pub api_key_source: String,
    pub context_window: u64,
    pub fallback_models: Vec<String>,
    pub available: bool,
    pub auth_status: String,
    pub aliases: Vec<ModelAliasStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelAliasStatus {
    pub alias: String,
    pub resolved: bool,
    pub canonical_model: Option<String>,
    pub available: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityInfo {
    pub permission_mode: String,
    pub yolo: bool,
    pub yolo_allowlist: Vec<String>,
    pub sandbox_type: String,
    pub sandbox_active: bool,
    pub sandbox_profile: String,
    pub dangerous_command_blocking: bool,
    pub project_trusted: bool,
    pub hooks_count: usize,
    pub plugins_count: usize,
    pub mcp_allowlist_count: usize,
    pub enforced_policies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionsInfo {
    pub sessions_dir: String,
    pub sessions_dir_exists: bool,
    pub session_count: usize,
    pub recent_sessions: Vec<RecentSession>,
    pub db_journal: Vec<ReadableFile>,
    pub recent_crashes: Vec<CrashSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentSession {
    pub id: String,
    pub modified_unix: u64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadableFile {
    pub path: String,
    pub exists: bool,
    pub readable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashSummary {
    pub path: String,
    pub first_line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsInfo {
    pub logs_path: String,
    pub logs_readable: bool,
    pub recent_log_lines: Vec<String>,
    pub tap_enabled: bool,
    pub telemetry_enabled: bool,
    pub crash_handler_enabled: Option<bool>,
    pub mcp_servers: Vec<McpSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpSummary {
    pub name: String,
    pub transport: String,
    pub target: String,
    pub source: String,
    pub status: String,
    pub disabled_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkInfo {
    pub requested: bool,
    pub offline: bool,
    pub performed: bool,
    pub status: String,
    pub detail: String,
    pub base_url_host: String,
    pub consumes_tokens: bool,
}

#[derive(Debug, Clone)]
pub struct NetworkCheckResult {
    pub ok: bool,
    pub detail: String,
    pub consumes_tokens: bool,
}

#[async_trait::async_trait]
pub trait NetworkProbe: Send + Sync {
    async fn check(
        &self,
        url: &str,
        api_key: Option<&str>,
    ) -> std::result::Result<NetworkCheckResult, String>;
}

struct ReqwestProbe;

#[async_trait::async_trait]
impl NetworkProbe for ReqwestProbe {
    async fn check(
        &self,
        url: &str,
        api_key: Option<&str>,
    ) -> std::result::Result<NetworkCheckResult, String> {
        let host = url_host(url);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .user_agent("qidi-doctor/1")
            .build()
            .map_err(|e| format!("client build failed: {e}"))?;
        let mut req = client.get(url);
        if let Some(key) = api_key {
            if let Ok(hv) = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}")) {
                req = req.header(reqwest::header::AUTHORIZATION, hv);
            }
        }
        match req.send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                Ok(NetworkCheckResult {
                    ok: code < 500,
                    detail: format!("GET {host} -> HTTP {code}"),
                    consumes_tokens: false,
                })
            }
            Err(e) => Err(format!("GET {host} failed: {e}")),
        }
    }
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn url_host(raw: &str) -> String {
    url::Url::parse(raw)
        .ok()
        .and_then(|u| {
            u.host_str().map(|h| match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h.to_string(),
            })
        })
        .unwrap_or_else(|| "<invalid>".to_string())
}

fn extract_commit(label: &str) -> String {
    if let Some(start) = label.find('(') {
        if let Some(end) = label.rfind(')') {
            if end > start + 1 {
                return label[start + 1..end].trim().to_string();
            }
        }
    }
    label
        .split_whitespace()
        .last()
        .unwrap_or(label)
        .trim()
        .to_string()
}

fn toml_get<'a>(value: &'a toml::Value, dotted: &str) -> Option<&'a toml::Value> {
    let mut cur = value;
    for part in dotted.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

fn entry_value_string(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn is_sensitive_config_key(key: &str) -> bool {
    let l = key.to_ascii_lowercase();
    [
        "api_key",
        "apikey",
        "token",
        "password",
        "passwd",
        "secret",
        "authorization",
        "credential",
        "deployment_key",
    ]
    .iter()
    .any(|p| l.contains(p))
}

fn mask_config_secret(raw: &str) -> String {
    let t = raw.trim();
    if t.contains("****") {
        return t.to_string();
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("sk-") || lower.starts_with("xai-") || lower.starts_with("ghp_") {
        redact::mask_secret(t)
    } else {
        "[REDACTED]".to_string()
    }
}

fn detect_config_source(
    key: &str,
    layers: Option<&ConfigLayers>,
    project_values: &[toml::Value],
) -> String {
    if let Some(l) = layers {
        for req in [
            l.mdm_requirements.as_ref(),
            l.system_requirements.as_ref(),
            l.user_requirements.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if toml_get(req, key).is_some() {
                return "requirements".to_string();
            }
        }
        if toml_get(&l.managed, key).is_some() || toml_get(&l.system_managed, key).is_some() {
            return "managed".to_string();
        }
        if toml_get(&l.user, key).is_some() {
            return "user".to_string();
        }
    }
    if project_values.iter().any(|v| toml_get(v, key).is_some()) {
        return "project".to_string();
    }
    "default".to_string()
}

fn make_config_entry(
    key: &str,
    source_key: &str,
    effective: &toml::Value,
    resolved: Option<String>,
    layers: Option<&ConfigLayers>,
    project_values: &[toml::Value],
) -> ConfigEntry {
    let alt_source = |base: String| -> String {
        if base == "default" && key == "ui.permission_mode" {
            let alt = detect_config_source("ui.approval_mode", layers, project_values);
            if alt != "default" {
                return alt;
            }
        }
        base
    };
    if let Some(v) = toml_get(effective, key) {
        let raw = entry_value_string(v);
        let value = if is_sensitive_config_key(key) {
            mask_config_secret(&raw)
        } else {
            redact::redact_text(&raw)
        };
        return ConfigEntry {
            key: key.to_string(),
            value,
            source: alt_source(detect_config_source(key, layers, project_values)),
        };
    }
    let Some(r) = resolved else {
        return ConfigEntry {
            key: key.to_string(),
            value: "<unset>".to_string(),
            source: "default".to_string(),
        };
    };
    let value = if is_sensitive_config_key(key) {
        mask_config_secret(&r)
    } else {
        redact::redact_text(&r)
    };
    ConfigEntry {
        key: key.to_string(),
        value,
        source: alt_source(detect_config_source(source_key, layers, project_values)),
    }
}

struct KeyResolution {
    masked: String,
    source: String,
    raw: Option<String>,
}

fn resolve_api_key(cfg: &Config, entry: Option<&ModelEntry>, grok_home: &Path) -> KeyResolution {
    if let Some(e) = entry {
        if let Some(k) = e
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return KeyResolution {
                masked: redact::mask_secret(k),
                source: "model.api_key".to_string(),
                raw: Some(k.to_string()),
            };
        }
        if let Some(ek) = e.env_key.as_ref() {
            for name in ek.to_string().split(',') {
                let name = name.trim();
                if name.is_empty() {
                    continue;
                }
                if let Some(v) = env_nonempty(name) {
                    return KeyResolution {
                        masked: redact::mask_secret(&v),
                        source: format!("model.env_key:{name}"),
                        raw: Some(v),
                    };
                }
            }
        }
    }
    if let Some(v) = env_nonempty("XAI_API_KEY") {
        return KeyResolution {
            masked: redact::mask_secret(&v),
            source: "env:XAI_API_KEY".to_string(),
            raw: Some(v),
        };
    }
    if let Some(v) = env_nonempty("QIDI_API_KEY") {
        return KeyResolution {
            masked: redact::mask_secret(&v),
            source: "env:QIDI_API_KEY".to_string(),
            raw: Some(v),
        };
    }
    if let Some(v) = crate::auth::read_api_key(grok_home) {
        if !v.trim().is_empty() {
            return KeyResolution {
                masked: redact::mask_secret(&v),
                source: "auth.json:xai::api_key".to_string(),
                raw: Some(v),
            };
        }
    }
    if let Some(v) = cfg
        .endpoints
        .deployment_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return KeyResolution {
            masked: mask_config_secret(v),
            source: "config:endpoints.deployment_key".to_string(),
            raw: Some(v.to_string()),
        };
    }
    KeyResolution {
        masked: "<none>".to_string(),
        source: "none".to_string(),
        raw: None,
    }
}

fn find_model<'a>(
    models: &'a IndexMap<String, ModelEntry>,
    alias: &str,
) -> Option<(&'a String, &'a ModelEntry)> {
    if let Some((k, e)) = models.get_key_value(alias) {
        return Some((k, e));
    }
    models
        .iter()
        .find(|(_, e)| e.info.model == alias || e.info.id.as_deref() == Some(alias))
}

fn auth_status_string(cfg: &Config, entry: Option<&ModelEntry>, grok_home: &Path) -> String {
    if entry.is_some_and(|e| e.has_own_credentials()) {
        return "model_credentials".to_string();
    }
    if env_nonempty("XAI_API_KEY").is_some() || env_nonempty("QIDI_API_KEY").is_some() {
        return "api_key_env".to_string();
    }
    if crate::auth::read_api_key(grok_home).is_some() {
        return "api_key_auth_json".to_string();
    }
    if grok_home.join("auth.json").exists() {
        return "auth_file_present".to_string();
    }
    if cfg
        .endpoints
        .deployment_key
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return "deployment_key".to_string();
    }
    "not_authenticated".to_string()
}

fn build_model_section(cfg: &Config, grok_home: &Path) -> (ModelSection, Option<String>) {
    let models = crate::agent::config::resolve_model_list(cfg, None);
    let requested = cfg
        .models
        .default
        .clone()
        .or_else(|| models.keys().next().cloned())
        .unwrap_or_else(|| "<none>".to_string());
    let default_entry = find_model(&models, &requested).map(|(_, e)| e);
    let key_res = resolve_api_key(cfg, default_entry, grok_home);
    let fallback_models = default_entry
        .map(|e| e.fallback_models.clone())
        .unwrap_or_default();
    let mut alias_set = BTreeSet::new();
    if requested != "<none>" {
        alias_set.insert(requested.clone());
    }
    for k in cfg.config_models.keys() {
        alias_set.insert(k.clone());
    }
    for f in &fallback_models {
        alias_set.insert(f.clone());
    }
    if let Some(e) = default_entry {
        alias_set.insert(e.info.model.clone());
    }
    let mut aliases = Vec::new();
    for alias in alias_set.into_iter().take(50) {
        match find_model(&models, &alias) {
            Some((_, e)) => {
                let available = !e.info.hidden;
                aliases.push(ModelAliasStatus {
                    alias,
                    resolved: true,
                    canonical_model: Some(e.info.model.clone()),
                    available,
                    reason: if available {
                        "ok".to_string()
                    } else {
                        "hidden".to_string()
                    },
                });
            }
            None => aliases.push(ModelAliasStatus {
                alias,
                resolved: false,
                canonical_model: None,
                available: false,
                reason: "not_found_in_catalog".to_string(),
            }),
        }
    }
    let (model, base_url_host, context_window, available) = match default_entry {
        Some(e) => (
            e.info.model.clone(),
            url_host(&e.info.base_url),
            e.info.context_window.get(),
            !e.info.hidden,
        ),
        None => {
            let base = cfg
                .endpoints
                .models_base_url
                .clone()
                .unwrap_or_else(|| cfg.endpoints.cf_api_base_url.clone());
            (requested.clone(), url_host(&base), 0, false)
        }
    };
    let auth_status = auth_status_string(cfg, default_entry, grok_home);
    let section = ModelSection {
        provider: if base_url_host == "<invalid>" {
            "unknown".to_string()
        } else {
            base_url_host.clone()
        },
        model,
        base_url_host,
        api_key: key_res.masked.clone(),
        api_key_source: key_res.source.clone(),
        context_window,
        fallback_models,
        available,
        auth_status,
        aliases,
    };
    (section, key_res.raw)
}

fn tail_lines(path: &Path, max_lines: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(16 * 1024);
    let _ = f.seek(SeekFrom::Start(start));
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = text.lines().collect();
    let skip = if start > 0 && lines.len() > 1 { 1 } else { 0 };
    lines
        .into_iter()
        .skip(skip)
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|l| redact::redact_text(l))
        .collect()
}

fn modified_unix(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn dir_size_shallow(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

fn build_sessions_section(grok_home: &Path) -> SessionsInfo {
    let sessions_dir = grok_home.join("sessions");
    let sessions_dir_exists = sessions_dir.exists();
    let mut rows: Vec<(String, u64, PathBuf)> = Vec::new();
    if sessions_dir_exists {
        if let Ok(entries) = std::fs::read_dir(&sessions_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let mtime = entry
                        .metadata()
                        .ok()
                        .as_ref()
                        .map(modified_unix)
                        .unwrap_or(0);
                    rows.push((entry.file_name().to_string_lossy().to_string(), mtime, p));
                }
            }
        }
    }
    let session_count = rows.len();
    rows.sort_by(|a, b| b.1.cmp(&a.1));
    let recent_sessions = rows
        .into_iter()
        .take(5)
        .map(|(id, mtime, p)| RecentSession {
            id,
            modified_unix: mtime,
            size_bytes: dir_size_shallow(&p),
        })
        .collect();

    let mut db_journal = Vec::new();
    for p in [
        grok_home.join("sessions.db"),
        grok_home.join("journal.db"),
        grok_home.join("logs").join("unified.jsonl"),
    ] {
        db_journal.push(ReadableFile {
            path: p.display().to_string(),
            exists: p.exists(),
            readable: std::fs::File::open(&p).is_ok(),
        });
    }

    let history_dir = grok_home.join("crash").join("history");
    let mut crash_files: Vec<(PathBuf, u64)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&history_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("crash-") && name.ends_with(".txt") {
                let mtime = entry
                    .metadata()
                    .ok()
                    .as_ref()
                    .map(modified_unix)
                    .unwrap_or(0);
                crash_files.push((entry.path(), mtime));
            }
        }
    }
    crash_files.sort_by(|a, b| b.1.cmp(&a.1));
    let recent_crashes = crash_files
        .into_iter()
        .take(3)
        .map(|(p, _)| {
            let first_line = std::fs::File::open(&p)
                .ok()
                .and_then(|f| {
                    use std::io::BufRead;
                    let mut r = std::io::BufReader::new(f);
                    let mut s = String::new();
                    r.read_line(&mut s).ok().map(|_| s.trim().to_string())
                })
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect::<String>();
            CrashSummary {
                path: p.display().to_string(),
                first_line: redact::redact_text(&first_line),
            }
        })
        .collect();

    SessionsInfo {
        sessions_dir: sessions_dir.display().to_string(),
        sessions_dir_exists,
        session_count,
        recent_sessions,
        db_journal,
        recent_crashes,
    }
}

fn tap_enabled() -> bool {
    match env_nonempty("QIDI_PAYLOAD_TAP") {
        Some(v) => matches!(
            v.to_ascii_lowercase().as_str(),
            "sample" | "1" | "1%" | "full" | "all" | "on" | "true"
        ),
        None => false,
    }
}

fn sandbox_kind() -> &'static str {
    if cfg!(target_os = "linux") {
        "landlock"
    } else if cfg!(target_os = "macos") {
        "seatbelt"
    } else if cfg!(windows) {
        "job_object"
    } else {
        "stub"
    }
}

fn compute_exit_code(report: &DoctorReport) -> i32 {
    if report.config_status != "ok" {
        return EXIT_CONFIG_ERROR;
    }
    if report.network.performed && report.network.status == "failed" {
        return EXIT_NETWORK_ERROR;
    }
    EXIT_OK
}

fn infer_suggestions(report: &DoctorReport, parse_error_path: Option<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let user_config = report.config_source.clone();
    if let Some(err) = parse_error_path {
        out.push(format!(
            "Fix the configuration parse error in {err}; run `qidi inspect` to list active layers."
        ));
    } else if report.config_status != "ok" {
        out.push(format!("Fix the config load error and re-run `qidi doctor`; primary user config is {user_config}."));
    }
    if report.models.api_key_source == "none" {
        out.push("No model credentials found; run `qidi login` or set XAI_API_KEY.".to_string());
    }
    if !report.models.available {
        let alias = report.models.aliases.iter().find(|a| !a.resolved);
        let target = alias
            .map(|a| a.alias.as_str())
            .unwrap_or(report.models.model.as_str());
        let hint = report
            .config_entries
            .iter()
            .find(|e| e.key == "models.default")
            .map(|e| format!("[models] default (source: {})", e.source))
            .unwrap_or_else(|| "[models] default".to_string());
        out.push(format!("Model alias '{target}' was not found in the catalog; check {hint} in {user_config} or the project config."));
    }
    if report.network.performed && report.network.status == "failed" {
        out.push(format!(
            "Network check failed ({}); verify connectivity/proxy or re-run with --offline.",
            report.network.detail
        ));
    } else if report.network.offline && report.network.requested {
        out.push("Network check was skipped because --offline is set; re-run with --check-network (without --offline) to probe connectivity.".to_string());
    }
    if report.config_paths.len() >= 4 {
        let project = report
            .workspace
            .project_config_paths
            .first()
            .cloned()
            .or_else(|| {
                report
                    .config_paths
                    .iter()
                    .find(|l| l.role == "project")
                    .map(|l| l.path.clone())
            });
        match project {
            Some(p) => out.push(format!("{} config layers are active; if this is a project-scoped setting edit {p}, not the user layer ({user_config}).", report.config_paths.len())),
            None => out.push(format!("{} config layers are active; verify which layer should own the setting (user: {user_config}).", report.config_paths.len())),
        }
    }
    if !report.workspace.project_trusted {
        out.push("This folder is not trusted; project hooks/MCP/LSP entries are gated until you trust the folder.".to_string());
    }
    if out.is_empty() {
        out.push("No blocking issue detected; attach this redacted report to bug reports if you need help.".to_string());
    }
    out.truncate(3);
    out
}

async fn build_report_with(
    cwd: &Path,
    opts: DoctorOptions,
    probe: &dyn NetworkProbe,
    version_label: &str,
) -> DoctorReport {
    let grok_home = crate::util::grok_home::grok_home();
    let inspect = crate::inspect::build_report(cwd).await;

    let mut config_errors: Vec<String> = Vec::new();
    let effective_config = match crate::config::load_effective_config() {
        Ok(v) => v,
        Err(e) => {
            config_errors.push(format!("failed to load config: {e}"));
            toml::Value::Table(toml::map::Map::new())
        }
    };
    let cfg = match Config::new_from_toml_cfg(&effective_config) {
        Ok(c) => c,
        Err(e) => {
            config_errors.push(format!("failed to parse config: {e}"));
            Config::default()
        }
    };
    let config_status = if config_errors.is_empty() {
        "ok".to_string()
    } else {
        "error".to_string()
    };
    let config_error = if config_errors.is_empty() {
        None
    } else {
        Some(redact::redact_text(&config_errors.join("; ")))
    };

    let layers = ConfigLayers::load().ok();
    let project_configs = crate::config::find_project_configs(cwd);
    let project_values: Vec<toml::Value> = project_configs
        .iter()
        .filter_map(|p| crate::config::load_config_file(p).ok())
        .collect();

    let user_config_path = grok_home.join("config.toml");
    let mut config_paths: Vec<ConfigPathInfo> = inspect
        .config_sources
        .layers
        .iter()
        .map(|l| ConfigPathInfo {
            role: l.role.clone(),
            path: redact::redact_text(&l.path),
            note: l.note.clone(),
        })
        .collect();
    if !config_paths.iter().any(|l| l.role == "user") {
        config_paths.push(ConfigPathInfo {
            role: "user".to_string(),
            path: user_config_path.display().to_string(),
            note: Some("absent".to_string()),
        });
    }
    let config_layer_parse_error = inspect
        .config_sources
        .layers
        .iter()
        .find(|l| l.note.as_deref() == Some("parse error"))
        .map(|l| l.path.clone());

    let (model_section, raw_api_key) = build_model_section(&cfg, &grok_home);

    let mut config_entries = Vec::new();
    let models_for_base = crate::agent::config::resolve_model_list(&cfg, None);
    let requested = cfg
        .models
        .default
        .clone()
        .or_else(|| models_for_base.keys().next().cloned())
        .unwrap_or_else(|| "<none>".to_string());
    let default_entry = find_model(&models_for_base, &requested).map(|(_, e)| e);
    let resolved_base_url = default_entry
        .map(|e| e.info.base_url.clone())
        .or_else(|| cfg.endpoints.models_base_url.clone())
        .unwrap_or_else(|| cfg.endpoints.cf_api_base_url.clone());
    let provider_host = url_host(&resolved_base_url);
    let push =
        |entries: &mut Vec<ConfigEntry>, key: &str, source_key: &str, resolved: Option<String>| {
            entries.push(make_config_entry(
                key,
                source_key,
                &effective_config,
                resolved,
                layers.as_ref(),
                &project_values,
            ));
        };
    push(
        &mut config_entries,
        "models.default",
        "models.default",
        cfg.models.default.clone(),
    );
    push(
        &mut config_entries,
        "provider",
        "models.default",
        Some(provider_host.clone()),
    );
    push(
        &mut config_entries,
        "base_url",
        "endpoints.models_base_url",
        Some(resolved_base_url.clone()),
    );
    let permission_mode = cfg
        .ui
        .permission_mode
        .clone()
        .or_else(|| cfg.ui.approval_mode.clone())
        .unwrap_or_else(|| "default".to_string());
    push(
        &mut config_entries,
        "ui.permission_mode",
        "ui.permission_mode",
        Some(permission_mode.clone()),
    );
    push(
        &mut config_entries,
        "ui.yolo",
        "ui.yolo",
        Some(cfg.ui.yolo.to_string()),
    );
    let sandbox_profile = cfg
        .sandbox
        .profile
        .clone()
        .or_else(|| env_nonempty("QIDI_SANDBOX"))
        .unwrap_or_else(|| "off".to_string());
    push(
        &mut config_entries,
        "sandbox.profile",
        "sandbox.profile",
        Some(sandbox_profile.clone()),
    );
    let screen_mode = cfg
        .ui
        .screen_mode
        .clone()
        .or_else(|| {
            cfg.ui
                .simple_mode
                .map(|b| if b { "minimal" } else { "fullscreen" }.to_string())
        })
        .unwrap_or_else(|| "default".to_string());
    push(
        &mut config_entries,
        "ui.screen_mode",
        "ui.screen_mode",
        Some(screen_mode),
    );
    push(
        &mut config_entries,
        "features.compaction_mode",
        "features.compaction_mode",
        Some(
            cfg.features
                .compaction_mode
                .clone()
                .unwrap_or_else(|| "default".to_string()),
        ),
    );
    push(
        &mut config_entries,
        "features.two_pass_compaction",
        "features.two_pass_compaction",
        Some(
            cfg.features
                .two_pass_compaction
                .map(|b| b.to_string())
                .unwrap_or_else(|| "default".to_string()),
        ),
    );
    for (key, val) in [
        ("features.lsp_tools", cfg.features.lsp_tools),
        ("features.tool_search", cfg.features.tool_search),
        ("features.web_fetch", cfg.features.web_fetch),
        ("features.write_file", cfg.features.write_file),
        ("features.ask_user_question", cfg.features.ask_user_question),
    ] {
        push(
            &mut config_entries,
            key,
            key,
            Some(
                val.map(|b| b.to_string())
                    .unwrap_or_else(|| "default".to_string()),
            ),
        );
    }
    push(
        &mut config_entries,
        "endpoints.models_list_url",
        "endpoints.models_list_url",
        Some(cfg.endpoints.resolve_models_list_url()),
    );
    push(
        &mut config_entries,
        "cli.channel",
        "cli.channel",
        cfg.cli.channel.clone(),
    );

    let project_config_paths: Vec<String> = project_configs
        .iter()
        .map(|p| redact::redact_text(&p.display().to_string()))
        .collect();
    let workspace = WorkspaceInfo {
        cwd: cwd.display().to_string(),
        project_root: inspect.project_root.clone(),
        project_trusted: inspect.project_trusted,
        project_config_paths,
        project_instructions_count: inspect.project_instructions.len(),
    };

    let symbol_index = toml_get(&effective_config, "features.codebase_indexing")
        .map(entry_value_string)
        .map(|s| redact::redact_text(&s))
        .unwrap_or_else(|| "default".to_string());
    let features = FeatureStatus {
        lsp_tools: cfg.features.lsp_tools,
        tool_search: cfg.features.tool_search,
        web_fetch: cfg.features.web_fetch,
        write_file: cfg.features.write_file,
        ask_user_question: cfg.features.ask_user_question,
        symbol_index,
        lsp_servers: inspect
            .lsp_servers
            .iter()
            .map(|s| LspStatus {
                name: s.name.clone(),
                command: redact::redact_text(&s.command),
                source: s.source.display_label(),
                untrusted: s.untrusted,
            })
            .collect(),
    };

    let yolo_allowlist = crate::util::config::launch_yolo_allowlist()
        .map(|set| {
            let mut v: Vec<String> = set.into_iter().collect();
            v.sort();
            v
        })
        .unwrap_or_default();
    let active_sandbox_profile = cf_sandbox::profile_name()
        .or_else(cf_sandbox::configured_profile_name)
        .map(str::to_string)
        .unwrap_or_else(|| sandbox_profile.clone());
    let security = SecurityInfo {
        permission_mode: permission_mode.clone(),
        yolo: cfg.ui.yolo,
        yolo_allowlist,
        sandbox_type: sandbox_kind().to_string(),
        sandbox_active: cf_sandbox::is_active(),
        sandbox_profile: active_sandbox_profile,
        dangerous_command_blocking: permission_mode != "bypassPermissions" && !cfg.ui.yolo,
        project_trusted: inspect.project_trusted,
        hooks_count: inspect.hooks.len(),
        plugins_count: inspect.plugins.len(),
        mcp_allowlist_count: inspect.permissions.mcp_server_allowlist.len(),
        enforced_policies: inspect
            .permissions
            .enforced
            .iter()
            .map(|e| format!("{}={} ({})", e.setting, e.enabled, e.source))
            .collect(),
    };

    let sessions = build_sessions_section(&grok_home);
    let logs_path = grok_home.join("logs").join("unified.jsonl");
    let diagnostics = DiagnosticsInfo {
        logs_readable: std::fs::File::open(&logs_path).is_ok(),
        logs_path: logs_path.display().to_string(),
        recent_log_lines: tail_lines(&logs_path, 10),
        tap_enabled: tap_enabled(),
        telemetry_enabled: cfg.is_telemetry_enabled(),
        crash_handler_enabled: cfg.diagnostics.crash_handler,
        mcp_servers: inspect
            .mcp_servers
            .iter()
            .map(|s| McpSummary {
                name: s.name.clone(),
                transport: s.transport.clone(),
                target: redact::redact_text(&s.target),
                source: s.source.display_label(),
                status: if s.disabled {
                    "disabled".to_string()
                } else {
                    "configured".to_string()
                },
                disabled_reason: s.disabled_reason.clone().map(|r| redact::redact_text(&r)),
            })
            .collect(),
    };

    let probe_url = cfg.endpoints.resolve_models_list_url();
    let probe_host = url_host(&probe_url);
    let network = if opts.offline {
        NetworkInfo {
            requested: opts.check_network,
            offline: true,
            performed: false,
            status: if opts.check_network {
                "skipped".to_string()
            } else {
                "not_requested".to_string()
            },
            detail: if opts.check_network {
                "network check skipped because --offline is set; no outbound request was made"
                    .to_string()
            } else {
                "offline mode: no network requests were made".to_string()
            },
            base_url_host: probe_host,
            consumes_tokens: false,
        }
    } else if !opts.check_network {
        NetworkInfo {
            requested: false,
            offline: false,
            performed: false,
            status: "not_requested".to_string(),
            detail: "network probe is disabled by default; pass --check-network to run one minimal GET (no tokens consumed)".to_string(),
            base_url_host: probe_host,
            consumes_tokens: false,
        }
    } else {
        match probe.check(&probe_url, raw_api_key.as_deref()).await {
            Ok(res) => NetworkInfo {
                requested: true,
                offline: false,
                performed: true,
                status: if res.ok {
                    "ok".to_string()
                } else {
                    "failed".to_string()
                },
                detail: redact::redact_text(&res.detail),
                base_url_host: probe_host,
                consumes_tokens: res.consumes_tokens,
            },
            Err(e) => NetworkInfo {
                requested: true,
                offline: false,
                performed: true,
                status: "failed".to_string(),
                detail: redact::redact_text(&e),
                base_url_host: probe_host,
                consumes_tokens: false,
            },
        }
    };
    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();
    let commit = extract_commit(version_label);
    let mut report = DoctorReport {
        schema_version: SCHEMA_VERSION,
        status: "ok".to_string(),
        version: cf_version::VERSION.to_string(),
        commit: redact::redact_text(&commit),
        platform: format!("{os}-{arch}"),
        build_target: format!("{os}-{arch}"),
        build: redact::redact_text(version_label),
        os,
        arch,
        terminal: env_nonempty("TERM_PROGRAM")
            .or_else(|| env_nonempty("TERM"))
            .unwrap_or_else(|| "unknown".to_string()),
        shell: env_nonempty("SHELL")
            .or_else(|| env_nonempty("COMSPEC"))
            .unwrap_or_else(|| "unknown".to_string()),
        locale: env_nonempty("LC_ALL")
            .or_else(|| env_nonempty("LC_MESSAGES"))
            .or_else(|| env_nonempty("LANG"))
            .unwrap_or_else(|| "unknown".to_string()),
        qidi_home: grok_home.display().to_string(),
        config_source: user_config_path.display().to_string(),
        config_status,
        config_error,
        config_paths,
        config_entries,
        workspace,
        features,
        models: model_section,
        security,
        sessions,
        diagnostics,
        network,
        suggestions: Vec::new(),
    };
    report.status = if report.config_status != "ok" {
        "error".to_string()
    } else if report.network.performed && report.network.status == "failed" {
        "warn".to_string()
    } else {
        "ok".to_string()
    };
    report.suggestions = infer_suggestions(&report, config_layer_parse_error);
    report
}

fn fmt_opt_bool(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "enabled",
        Some(false) => "disabled",
        None => "default",
    }
}

fn print_human(r: &DoctorReport) {
    let tag = |ok: bool| if ok { "OK" } else { "FAIL" };
    println!();
    println!("QIDI doctor (schema_version={})", r.schema_version);
    println!();
    println!("A. Version & environment");
    println!(
        "  [{}] version: {} commit: {}",
        tag(r.config_status == "ok"),
        r.version,
        r.commit
    );
    println!("  [OK] platform: {} build: {}", r.platform, r.build);
    println!(
        "  [OK] terminal: {} shell: {} locale: {}",
        r.terminal, r.shell, r.locale
    );
    println!("  [OK] qidi_home: {}", r.qidi_home);
    println!("  [OK] config_source: {}", r.config_source);
    for p in &r.config_paths {
        println!(
            "      - {}: {} {}",
            p.role,
            p.path,
            p.note.as_deref().unwrap_or("")
        );
    }
    if let Some(err) = &r.config_error {
        println!("  [FAIL] config error: {err}");
    }
    println!();
    println!("B. Config sources");
    for e in &r.config_entries {
        println!("  [OK] {} = {}  ({})", e.key, e.value, e.source);
    }
    println!();
    println!("C. Model & connectivity");
    println!(
        "  [{}] provider: {} model: {} base_url_host: {}",
        tag(r.models.available),
        r.models.provider,
        r.models.model,
        r.models.base_url_host
    );
    println!(
        "  [OK] api_key: {} ({}) context_window: {} auth: {}",
        r.models.api_key, r.models.api_key_source, r.models.context_window, r.models.auth_status
    );
    for a in &r.models.aliases {
        println!(
            "  [{}] alias {} -> {} ({})",
            tag(a.resolved && a.available),
            a.alias,
            a.canonical_model.as_deref().unwrap_or("<unresolved>"),
            a.reason
        );
    }
    println!(
        "  [{}] network: status={} performed={} consumes_tokens={} detail={}",
        tag(!(r.network.performed && r.network.status == "failed")),
        r.network.status,
        r.network.performed,
        r.network.consumes_tokens,
        r.network.detail
    );
    println!();
    println!("D. Permissions & security");
    println!(
        "  [OK] permission_mode: {} yolo: {}",
        r.security.permission_mode, r.security.yolo
    );
    println!(
        "  [OK] sandbox: {} active={} profile={}",
        r.security.sandbox_type, r.security.sandbox_active, r.security.sandbox_profile
    );
    println!(
        "  [OK] dangerous_command_blocking: {} project_trusted: {}",
        r.security.dangerous_command_blocking, r.security.project_trusted
    );
    println!(
        "  [OK] hooks: {} plugins: {} mcp_allowlist: {}",
        r.security.hooks_count, r.security.plugins_count, r.security.mcp_allowlist_count
    );
    println!();
    println!("E. Sessions & history");
    println!(
        "  [{}] sessions_dir: {} exists={} count={}",
        tag(r.sessions.sessions_dir_exists),
        r.sessions.sessions_dir,
        r.sessions.sessions_dir_exists,
        r.sessions.session_count
    );
    for s in &r.sessions.recent_sessions {
        println!(
            "      - {} modified={} size={}",
            s.id, s.modified_unix, s.size_bytes
        );
    }
    for f in &r.sessions.db_journal {
        println!(
            "      - {} exists={} readable={}",
            f.path, f.exists, f.readable
        );
    }
    println!("  [OK] recent crashes: {}", r.sessions.recent_crashes.len());
    for c in &r.sessions.recent_crashes {
        println!("      - {}: {}", c.path, c.first_line);
    }
    println!();
    println!("F. Diagnostics");
    println!(
        "  [{}] logs: {} readable={}",
        tag(r.diagnostics.logs_readable),
        r.diagnostics.logs_path,
        r.diagnostics.logs_readable
    );
    for l in &r.diagnostics.recent_log_lines {
        println!("      {l}");
    }
    println!(
        "  [OK] tap: {} telemetry: {} crash_handler: {:?}",
        r.diagnostics.tap_enabled,
        r.diagnostics.telemetry_enabled,
        r.diagnostics.crash_handler_enabled
    );
    println!("  [OK] MCP servers: {}", r.diagnostics.mcp_servers.len());
    for m in &r.diagnostics.mcp_servers {
        println!(
            "      - {} ({}) {} [{}]",
            m.name, m.transport, m.source, m.status
        );
    }
    println!();
    println!(
        "Features: lsp_tools={} tool_search={} web_fetch={} write_file={} symbol_index={} lsp_servers={}",
        fmt_opt_bool(r.features.lsp_tools),
        fmt_opt_bool(r.features.tool_search),
        fmt_opt_bool(r.features.web_fetch),
        fmt_opt_bool(r.features.write_file),
        r.features.symbol_index,
        r.features.lsp_servers.len()
    );
    println!();
    println!("Suggested next steps:");
    for (i, s) in r.suggestions.iter().enumerate() {
        println!("  {}. {}", i + 1, s);
    }
}

pub async fn build_report(cwd: &Path, opts: DoctorOptions, version_label: &str) -> DoctorReport {
    let probe = ReqwestProbe;
    build_report_with(cwd, opts, &probe, version_label).await
}

/// Run `qidi doctor`, emit the redacted report, and return the process exit code.
pub async fn run_command(cwd: &Path, opts: DoctorOptions, version_label: &str) -> Result<i32> {
    let report = build_report(cwd, opts, version_label).await;
    let mut value = serde_json::to_value(&report)?;
    redact::redact_json_value(&mut value);
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        let redacted: DoctorReport = serde_json::from_value(value)?;
        print_human(&redacted);
    }
    Ok(compute_exit_code(&report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingProbe {
        calls: Arc<AtomicUsize>,
        fail: bool,
    }
    impl CountingProbe {
        fn new(fail: bool) -> Self {
            Self {
                calls: Arc::new(AtomicUsize::new(0)),
                fail,
            }
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }
    #[async_trait::async_trait]
    impl NetworkProbe for CountingProbe {
        async fn check(
            &self,
            _url: &str,
            _api_key: Option<&str>,
        ) -> std::result::Result<NetworkCheckResult, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err("simulated network failure".to_string())
            } else {
                Ok(NetworkCheckResult {
                    ok: true,
                    detail: "fake probe ok".to_string(),
                    consumes_tokens: false,
                })
            }
        }
    }

    #[test]
    fn mask_secret_formats_preview_without_raw_value() {
        let raw = ["sk-", "ABCDEFGHIJKLMNOPQRSTUVWXYZ", "123456"].concat();
        let masked = redact::mask_secret(&raw);
        assert!(masked.starts_with("sk-****"), "got {masked}");
        assert!(masked.ends_with("3456"), "got {masked}");
        assert!(!masked.contains(&raw));
        assert_eq!(redact::mask_secret("short"), "****");
    }

    #[test]
    fn redact_json_masks_keys_tokens_passwords_authorization_and_url_credentials() {
        let fake = ["sk-", "ABCDEFGHIJKLMNOPQRSTUVWXYZ", "123456"].concat();
        let bearer = ["Bearer ", "abcdefghijklmnop", "xyz"].concat();
        let mut v = serde_json::json!({
            "api_key": fake,
            "password": "hunter2secret",
            "config_entries": [{"key": "endpoints.deployment_key", "value": fake, "source": "user"}],
            "headers": {"Authorization": bearer},
            "url": "https://alice:s3cr3tpass@example.com/v1?api_key=supersecretquery&x=1"
        });
        redact::redact_json_value(&mut v);
        let rendered = serde_json::to_string(&v).unwrap();
        assert!(!rendered.contains(&fake), "raw api key leaked: {rendered}");
        assert!(
            !rendered.contains("hunter2secret"),
            "password leaked: {rendered}"
        );
        assert!(
            !rendered.contains("s3cr3tpass"),
            "url password leaked: {rendered}"
        );
        assert!(
            !rendered.contains("supersecretquery"),
            "url token leaked: {rendered}"
        );
        assert!(
            !rendered.contains("abcdefghijklmnopxyz"),
            "bearer leaked: {rendered}"
        );
        let masked = v["api_key"].as_str().unwrap();
        assert!(masked.starts_with("sk-****"), "got {masked}");
    }

    #[tokio::test]
    async fn doctor_json_contract_and_offline_makes_no_network_requests() {
        let dir = tempfile::tempdir().unwrap();
        let probe = CountingProbe::new(false);
        let opts = DoctorOptions {
            json: true,
            offline: true,
            check_network: true,
        };
        let report = build_report_with(dir.path(), opts, &probe, "0.2.0 (abc1234)").await;
        assert_eq!(
            probe.calls(),
            0,
            "offline must not perform any network call"
        );
        assert!(!report.network.performed);
        assert_eq!(report.network.status, "skipped");
        let mut value = serde_json::to_value(&report).unwrap();
        redact::redact_json_value(&mut value);
        assert_eq!(value["schema_version"].as_u64(), Some(1));
        for key in [
            "version",
            "commit",
            "platform",
            "build",
            "os",
            "arch",
            "terminal",
            "shell",
            "locale",
            "qidi_home",
            "config_source",
            "config_paths",
            "config_entries",
            "workspace",
            "features",
            "models",
            "security",
            "sessions",
            "diagnostics",
            "network",
            "suggestions",
        ] {
            assert!(value.get(key).is_some(), "missing top-level field {key}");
        }
        for key in [
            "provider",
            "model",
            "base_url_host",
            "api_key",
            "api_key_source",
            "context_window",
            "fallback_models",
            "available",
            "aliases",
        ] {
            assert!(value["models"].get(key).is_some(), "missing models.{key}");
        }
        assert!(value["features"].get("lsp_servers").is_some());
        assert!(value["network"].get("performed").is_some());
        assert_eq!(report.commit, "abc1234");
    }

    #[tokio::test]
    async fn offline_without_check_network_never_calls_probe() {
        let dir = tempfile::tempdir().unwrap();
        let probe = CountingProbe::new(false);
        let opts = DoctorOptions {
            json: false,
            offline: true,
            check_network: false,
        };
        let report = build_report_with(dir.path(), opts, &probe, "0.2.0 (abc1234)").await;
        assert_eq!(probe.calls(), 0);
        assert!(!report.network.performed);
        assert_eq!(report.network.status, "not_requested");
    }

    #[tokio::test]
    async fn check_network_uses_probe_once_and_exit_codes_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let opts = DoctorOptions {
            json: true,
            offline: false,
            check_network: true,
        };
        let ok_probe = CountingProbe::new(false);
        let report = build_report_with(dir.path(), opts, &ok_probe, "0.2.0 (abc1234)").await;
        assert_eq!(ok_probe.calls(), 1);
        assert!(report.network.performed);
        assert_eq!(report.network.status, "ok");

        let fail_probe = CountingProbe::new(true);
        let failed = build_report_with(dir.path(), opts, &fail_probe, "0.2.0 (abc1234)").await;
        assert_eq!(fail_probe.calls(), 1);
        assert!(failed.network.performed);
        assert_eq!(failed.network.status, "failed");

        let mut base = failed.clone();
        base.config_status = "ok".to_string();
        base.network.performed = true;
        base.network.status = "failed".to_string();
        assert_eq!(compute_exit_code(&base), EXIT_NETWORK_ERROR);
        let mut cfg_err = base.clone();
        cfg_err.config_status = "error".to_string();
        assert_eq!(compute_exit_code(&cfg_err), EXIT_CONFIG_ERROR);
        let mut ok = base.clone();
        ok.network.status = "ok".to_string();
        assert_eq!(compute_exit_code(&ok), EXIT_OK);
    }
}
