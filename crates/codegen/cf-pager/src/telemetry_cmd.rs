//! `qidi telemetry status|on|off` — user-facing telemetry (usage analytics)
//! switch plus the effective-mode report.
//!
//! The reported mode is the one that is *actually* in effect, resolved through
//! [`cf_shell::agent::config::Config::resolve_telemetry_status`]
//! (requirement pin > env `QIDI_TELEMETRY_ENABLED` > `[features] telemetry` >
//! remote settings > default `Disabled`), never the config file alone.
//! No key, token or credential value is ever printed.

use anyhow::Result;
use std::path::{Path, PathBuf};

/// `qidi telemetry` arguments.
#[derive(Debug, clap::Args, Clone)]
pub struct TelemetryArgs {
    #[command(subcommand)]
    pub command: TelemetryCommand,
}

/// `qidi telemetry status|on|off`.
#[derive(Debug, clap::Subcommand, Clone)]
pub enum TelemetryCommand {
    /// Show the telemetry mode that is actually in effect and where it comes from
    Status,
    /// Opt in: write `[features] telemetry = true` to the user config
    On,
    /// Opt out: write `[features] telemetry = false` to the user config
    Off,
}

/// Entry point for `qidi telemetry ...`.
pub fn run(args: TelemetryArgs) -> Result<()> {
    match args.command {
        TelemetryCommand::Status => {
            print_status();
            Ok(())
        }
        TelemetryCommand::On => {
            set_user_config(true)?;
            print_explicit_result(true);
            Ok(())
        }
        TelemetryCommand::Off => {
            set_user_config(false)?;
            print_explicit_result(false);
            Ok(())
        }
    }
}

fn user_config_path() -> PathBuf {
    cf_tools::util::grok_home::grok_home().join("config.toml")
}

/// Effective mode wire value + source label for a merged config document.
fn resolve_mode_and_source(effective: &toml::Value) -> (String, String) {
    let resolved = cf_shell::agent::config::Config::resolve_telemetry_status(effective);
    (
        format!("{}", resolved.value),
        format!("{}", resolved.source),
    )
}

/// Human label for the wire value of `TelemetryMode`'s `Display` impl.
fn mode_label(wire: &str) -> &'static str {
    match wire {
        "true" => "Enabled",
        "session_metrics" => "SessionMetrics",
        _ => "Disabled",
    }
}

/// True for both `SessionMetrics` and `Enabled`.
fn mode_is_on(wire: &str) -> bool {
    wire == "true" || wire == "session_metrics"
}

/// Effective mode from the merged config layers (requirement + env + config +
/// remote + default). Falls back to an empty document on a load error.
fn effective_mode_and_source() -> (String, String) {
    let effective = cf_shell::config::load_effective_config()
        .unwrap_or_else(|_| toml::Value::Table(Default::default()));
    resolve_mode_and_source(&effective)
}

/// Write `[features] telemetry = <enabled>` into the user config, preserving
/// every other key and table. Returns `Ok(false)` when the existing file is
/// non-empty but unparseable — it is left untouched (same policy as
/// `config_toml_edit::set_hint`).
fn set_feature_telemetry_at(path: &Path, enabled: bool) -> std::io::Result<bool> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let Some(mut doc) = crate::config_toml_edit::read_config_document_for_edit(path) else {
        return Ok(false);
    };
    doc["features"]["telemetry"] = toml_edit::value(enabled);
    std::fs::write(path, doc.to_string())?;
    Ok(true)
}

fn set_user_config(enabled: bool) -> Result<()> {
    let path = user_config_path();
    if !set_feature_telemetry_at(&path, enabled)? {
        anyhow::bail!(
            "{} is not valid TOML; refusing to overwrite it",
            path.display()
        );
    }
    Ok(())
}

/// `[features] telemetry` as written in the user config file, for display only.
fn config_layer_summary(path: &Path) -> String {
    match crate::config_toml_edit::read_config_document_for_edit(path) {
        None => "<unreadable: invalid TOML>".to_string(),
        Some(doc) => match doc.get("features").and_then(|f| f.get("telemetry")) {
            Some(v) => v.to_string().trim().to_string(),
            None => "not set".to_string(),
        },
    }
}

/// Which higher-precedence layer decided the value, if any.
fn override_origin(source: &str) -> Option<&'static str> {
    match source {
        "env" => Some("the QIDI_TELEMETRY_ENABLED environment variable"),
        "requirement" => Some("an administrator pin in requirements.toml"),
        _ => None,
    }
}

/// Notice shown after `on`/`off` when a higher-precedence layer still decides
/// the effective mode, so the command never claims a change it did not make.
fn override_notice(source: &str, wire: &str, requested_on: bool) -> Option<String> {
    let origin = override_origin(source)?;
    if mode_is_on(wire) == requested_on {
        return None;
    }
    let (actual, wanted) = if mode_is_on(wire) {
        ("enabled", "disabled")
    } else {
        ("disabled", "enabled")
    };
    Some(format!(
        "telemetry is still {actual}: {origin} takes precedence over config.toml \
         (source: {source}), so it could not be {wanted}. Remove that override to change it."
    ))
}

fn print_status() {
    let (wire, source) = effective_mode_and_source();
    let path = user_config_path();
    println!("Telemetry mode: {}", mode_label(&wire));
    println!("Source:         {source}");
    println!(
        "User config:    {} ([features] telemetry = {})",
        path.display(),
        config_layer_summary(&path)
    );
    println!(
        "Default is off (Disabled). Change it with `qidi telemetry on` / `qidi telemetry off`."
    );
    if let Some(origin) = override_origin(&source) {
        println!("Note: {origin} decides this value and takes precedence over config.toml.");
    }
}

fn print_explicit_result(requested_on: bool) {
    let path = user_config_path();
    println!(
        "Wrote [features] telemetry = {requested_on} to {}",
        path.display()
    );
    let (wire, source) = effective_mode_and_source();
    println!(
        "Effective telemetry mode: {} (source: {source})",
        mode_label(&wire)
    );
    if let Some(notice) = override_notice(&source, &wire, requested_on) {
        println!("Note: {notice}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    /// Hermetic resolution of the env > config > default layers using the same
    /// `Config` resolver the CLI delegates to (the `requirements.toml` layer is
    /// applied only on the production path, because it reads `$QIDI_HOME`).
    fn resolve_config_layer(effective: &toml::Value) -> (String, String) {
        let cfg = cf_shell::agent::config::Config::new_from_toml_cfg(effective).expect("config");
        let resolved = cfg.resolve_telemetry_mode();
        (
            format!("{}", resolved.value),
            format!("{}", resolved.source),
        )
    }

    fn toml_doc(s: &str) -> toml::Value {
        toml::from_str::<toml::Value>(s).expect("valid toml")
    }

    #[test]
    fn default_mode_is_disabled_from_default_source() {
        let (wire, source) = resolve_config_layer(&toml_doc(""));
        assert_eq!(wire, "false");
        assert_eq!(source, "default");
        assert_eq!(mode_label(&wire), "Disabled");
        assert!(!mode_is_on(&wire));
    }

    #[test]
    fn config_layer_modes_and_labels() {
        let (wire, source) = resolve_config_layer(&toml_doc("[features]\ntelemetry = true\n"));
        assert_eq!((wire.as_str(), source.as_str()), ("true", "config"));
        assert_eq!(mode_label("true"), "Enabled");
        assert!(mode_is_on("true"));

        let (wire, source) = resolve_config_layer(&toml_doc("[features]\ntelemetry = false\n"));
        assert_eq!((wire.as_str(), source.as_str()), ("false", "config"));

        let (wire, source) =
            resolve_config_layer(&toml_doc("[features]\ntelemetry = \"session_metrics\"\n"));
        assert_eq!(
            (wire.as_str(), source.as_str()),
            ("session_metrics", "config")
        );
        assert_eq!(mode_label("session_metrics"), "SessionMetrics");
        assert!(mode_is_on("session_metrics"));
    }

    #[test]
    fn on_then_off_round_trips_and_preserves_sibling_keys() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[ui]\ncompact_mode = false\n\n[features]\nfeedback = true\n",
        )
        .unwrap();

        assert!(set_feature_telemetry_at(&path, true).unwrap());
        let body = fs::read_to_string(&path).unwrap();
        assert!(
            body.contains("compact_mode"),
            "sibling [ui] preserved: {body}"
        );
        assert!(body.contains("feedback"), "sibling key preserved: {body}");
        assert_eq!(config_layer_summary(&path), "true");

        assert!(set_feature_telemetry_at(&path, false).unwrap());
        assert_eq!(config_layer_summary(&path), "false");
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("compact_mode") && body.contains("feedback"));
    }

    #[test]
    fn on_creates_missing_file_and_parent_dir() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested/config.toml");
        assert!(set_feature_telemetry_at(&path, true).unwrap());
        assert_eq!(config_layer_summary(&path), "true");
        assert_eq!(
            config_layer_summary(&dir.path().join("absent.toml")),
            "not set"
        );
    }

    #[test]
    fn unparseable_config_is_left_untouched() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let bad = "this is [not valid toml\n";
        fs::write(&path, bad).unwrap();
        assert!(!set_feature_telemetry_at(&path, true).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        assert_eq!(config_layer_summary(&path), "<unreadable: invalid TOML>");
    }

    #[test]
    fn override_notice_reports_env_and_requirement_overrides() {
        // env says off while the user just asked for on.
        let notice = override_notice("env", "false", true).expect("must warn");
        assert!(notice.contains("still disabled"), "{notice}");
        assert!(notice.contains("QIDI_TELEMETRY_ENABLED"), "{notice}");

        // requirement says off while the user just asked for on.
        let notice = override_notice("requirement", "false", true).expect("must warn");
        assert!(notice.contains("still disabled"), "{notice}");
        assert!(notice.contains("requirements.toml"), "{notice}");

        // env says on while the user just asked for off.
        let notice = override_notice("env", "true", false).expect("must warn");
        assert!(notice.contains("still enabled"), "{notice}");
    }

    #[test]
    fn no_notice_without_override_or_when_override_agrees() {
        assert!(override_notice("config", "true", true).is_none());
        assert!(override_notice("default", "false", false).is_none());
        // Override agrees with the request: nothing to warn about.
        assert!(override_notice("env", "true", true).is_none());
        assert!(override_notice("requirement", "false", false).is_none());
        assert!(override_notice("env", "session_metrics", true).is_none());
        assert!(override_origin("default").is_none());
        assert!(override_origin("config").is_none());
    }
}
