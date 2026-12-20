//! First-run onboarding wizard and one-shot post-session next-step hints (T-06 6.1).
//!
//! Runs *before* the pager enters raw mode / alt-screen, using plain line
//! input on the terminal. Two steps:
//!   1. Choose the permission mode (four documented modes; default `default`).
//!   2. Confirm the context-compaction / skill-listing defaults.
//!
//! Copy is sourced from `docs/user-guide/` (packaged by `cf-pager/src/docs.rs`):
//!   - `03-permissions.md` (permission mode names and one-line risk text)
//!   - `06-context-and-cost.md` (essential skill listing, `/context`, `/compact`)
//!   - `docs/token-optimization/P0-3-skill清单按需投影-立项与侦察.md` and
//!     `docs/ops/milestone-first-user.md` (15-25K token/session savings)
//!
//! Completion is recorded once in `$QIDI_HOME/onboarding_state` (`$QIDI_HOME`
//! defaults to `~/.qidi`). Non-TTY launches (headless/pipes) never write state and never
//! prompt.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub const STATE_FILE_NAME: &str = "onboarding_state";
/// Older builds wrote `$QIDI_HOME/state`; on some machines that path is an
/// existing directory (e.g. `~/.qidi/state/uumit-agent`), so reads fall back to
/// it only when it is a readable file.
const LEGACY_STATE_FILE_NAME: &str = "state";
pub const ONBOARDING_STATE_KEY: &str = "onboarding_seen";
pub const NEXT_STEPS_STATE_KEY: &str = "next_steps_seen";
pub const AUTO_COMPACT_THRESHOLD_ENV: &str = "QIDI_AUTO_COMPACT_THRESHOLD_PERCENT";
/// Measured per-session token saving of the default `essential` skill listing
/// (`docs/token-optimization/P0-3-skill清单按需投影-立项与侦察.md` §二,
/// `docs/ops/milestone-first-user.md`).
pub const ESSENTIAL_SKILLS_SAVINGS: &str = "15-25K token";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardingOptions {
    pub no_onboarding: bool,
    pub interactive: bool,
    /// `--resume` / `--continue` / `--load` / `--fork-session`: don't interrupt
    /// an explicit session restore with first-run prompts.
    pub resuming: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingPermissionMode {
    Default,
    Ask,
    Auto,
    AlwaysApprove,
}

impl OnboardingPermissionMode {
    pub const fn canonical(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::AlwaysApprove => "always-approve",
        }
    }
}

pub struct PermissionModeOption {
    pub label: &'static str,
    pub risk: &'static str,
    pub mode: OnboardingPermissionMode,
}

/// Four documented permission modes (`docs/user-guide/03-permissions.md` §1).
pub const PERMISSION_MODE_OPTIONS: [PermissionModeOption; 4] = [
    PermissionModeOption {
        label: "Default",
        risk: "按权限规则与提示逐项决定，未命中时询问。适用：日常默认。",
        mode: OnboardingPermissionMode::Default,
    },
    PermissionModeOption {
        label: "Ask",
        risk: "显式固定为每次询问。适用：审查不可信仓库/首次运行。",
        mode: OnboardingPermissionMode::Ask,
    },
    PermissionModeOption {
        label: "Auto",
        risk: "非快速路径工具交分类器判断，减少重复确认但保留自动拦截。",
        mode: OnboardingPermissionMode::Auto,
    },
    PermissionModeOption {
        label: "Always Approve（YOLO）",
        risk: "自动批准所有工具动作。仅限可信任务，高风险。",
        mode: OnboardingPermissionMode::AlwaysApprove,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardingStatus {
    pub skills_essential: bool,
    pub auto_compact_threshold_percent: u8,
}

/// Read the two statuses shown in step 2 from the effective TOML config.
/// Unset `[skills].mode` resolves to `essential`; `full` is the only other
/// canonical value (`SkillsConfig::mode_or_default`).
pub fn status_from_config(raw_config: &toml::Value) -> OnboardingStatus {
    let skills_mode = raw_config
        .get("skills")
        .and_then(|skills| skills.get("mode"))
        .and_then(|mode| mode.as_str());
    let skills_essential = !matches!(skills_mode, Some(mode) if mode.eq_ignore_ascii_case("full"));

    let env_threshold = std::env::var(AUTO_COMPACT_THRESHOLD_ENV)
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .filter(|value| (0..=100).contains(value))
        .map(|value| value as u8);
    let config_threshold = raw_config
        .get("session")
        .and_then(|session| session.get("auto_compact_threshold_percent"))
        .and_then(|value| value.as_integer())
        .and_then(|value| u8::try_from(value).ok())
        .filter(|value| *value <= 100);
    let auto_compact_threshold_percent = env_threshold
        .or(config_threshold)
        .unwrap_or(cf_shell::util::config::DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT);

    OnboardingStatus {
        skills_essential,
        auto_compact_threshold_percent,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardOutcome {
    Completed {
        permission_mode: OnboardingPermissionMode,
    },
    Skipped,
}

/// Parse a step-1 answer. Empty input accepts the documented default.
pub fn parse_permission_choice(input: &str) -> Option<OnboardingPermissionMode> {
    let normalized = input.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "" | "1" | "default" => Some(OnboardingPermissionMode::Default),
        "2" | "ask" => Some(OnboardingPermissionMode::Ask),
        "3" | "auto" => Some(OnboardingPermissionMode::Auto),
        "4" | "always-approve" | "always approve" | "yolo" => {
            Some(OnboardingPermissionMode::AlwaysApprove)
        }
        _ => None,
    }
}

fn is_skip_input(input: &str) -> bool {
    matches!(
        input.trim().to_ascii_lowercase().as_str(),
        "s" | "skip" | "q"
    )
}

fn prompt_line<R: BufRead, W: Write>(
    input: &mut R,
    out: &mut W,
    prompt: &str,
) -> std::io::Result<Option<String>> {
    write!(out, "{prompt}")?;
    out.flush()?;
    let mut line = String::new();
    let read = input.read_line(&mut line)?;
    if read == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

/// Pure, testable wizard loop. Only IO errors are returned; EOF / `s` skip.
pub fn run_wizard<R: BufRead, W: Write>(
    input: &mut R,
    out: &mut W,
    status: OnboardingStatus,
) -> std::io::Result<WizardOutcome> {
    writeln!(
        out,
        "QIDI Code 首次启动向导（2 步；回车接受默认值，输入 s 跳过）"
    )?;
    writeln!(
        out,
        "参考文档：docs/user-guide/00-quickstart.md、03-permissions.md、06-context-and-cost.md"
    )?;

    writeln!(out, "\nStep 1/2：选择权限模式（权限与批准模式）")?;
    for (index, option) in PERMISSION_MODE_OPTIONS.iter().enumerate() {
        writeln!(out, "  {}) {} — {}", index + 1, option.label, option.risk)?;
    }

    let permission_mode = loop {
        match prompt_line(
            input,
            out,
            "选择 1-4 [1]（回车使用 Default，输入 s 跳过）：",
        )? {
            None => return Ok(WizardOutcome::Skipped),
            Some(answer) if is_skip_input(&answer) => return Ok(WizardOutcome::Skipped),
            Some(answer) => match parse_permission_choice(&answer) {
                Some(mode) => break mode,
                None => writeln!(out, "无法识别的选择，请输入 1-4 或输入 s 跳过。")?,
            },
        }
    };

    writeln!(out, "\nStep 2/2：确认上下文压缩 / 精简技能列表状态")?;
    writeln!(
        out,
        "  上下文压缩：自动压缩已开启（阈值 {}%；也可在 TUI 内用 /compact 手动压缩）",
        status.auto_compact_threshold_percent
    )?;
    if status.skills_essential {
        writeln!(
            out,
            "  精简技能列表（默认 essential）：已开启 — 每会话约少用 {ESSENTIAL_SKILLS_SAVINGS}"
        )?;
    } else {
        writeln!(
            out,
            "  精简技能列表（默认 essential）：已关闭（[skills].mode = full）— 完整清单每会话约多占 {ESSENTIAL_SKILLS_SAVINGS}"
        )?;
    }

    loop {
        match prompt_line(input, out, "按回车确认并继续（输入 s 跳过）：")? {
            None => return Ok(WizardOutcome::Skipped),
            Some(answer) if is_skip_input(&answer) => return Ok(WizardOutcome::Skipped),
            Some(answer)
                if answer.is_empty()
                    || matches!(answer.to_ascii_lowercase().as_str(), "y" | "yes" | "ok") =>
            {
                break;
            }
            Some(_) => writeln!(out, "按回车确认并继续，或输入 s 跳过。")?,
        }
    }

    Ok(WizardOutcome::Completed { permission_mode })
}

/// `$QIDI_HOME/onboarding_state` (after `QIDI_HOME` resolution, default `~/.qidi`).
pub fn state_file_path(home: &Path) -> PathBuf {
    home.join(STATE_FILE_NAME)
}

fn legacy_state_file_path(home: &Path) -> PathBuf {
    home.join(LEGACY_STATE_FILE_NAME)
}

fn read_state_text(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn flag_line_key(line: &str) -> Option<&str> {
    line.split_once('=').map(|(key, _)| key.trim())
}

pub fn state_flag_set(home: &Path, key: &str) -> bool {
    let has_flag = |text: &str| {
        text.lines().any(|line| {
            line.split_once('=')
                .is_some_and(|(k, v)| k.trim() == key && v.trim() == "1")
        })
    };
    if let Ok(Some(text)) = read_state_text(&state_file_path(home))
        && has_flag(&text)
    {
        return true;
    }
    read_state_text(&legacy_state_file_path(home))
        .ok()
        .flatten()
        .is_some_and(|text| has_flag(&text))
}

/// Add (or replace) a `key=1` line in `$QIDI_HOME/state`, preserving unrelated lines.
pub fn mark_state_flag(home: &Path, key: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(home)?;
    let path = state_file_path(home);
    let existing = match read_state_text(&path) {
        Ok(Some(text)) => text,
        Ok(None) => read_state_text(&legacy_state_file_path(home))
            .ok()
            .flatten()
            .unwrap_or_default(),
        Err(_) => String::new(),
    };
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|line| flag_line_key(line) != Some(key))
        .map(str::to_owned)
        .collect();
    lines.push(format!("{key}=1"));
    let mut content = lines.join("\n");
    content.push('\n');
    std::fs::write(&path, content)
}

pub fn onboarding_seen(home: &Path) -> bool {
    state_flag_set(home, ONBOARDING_STATE_KEY)
}

pub fn mark_onboarding_seen(home: &Path) -> std::io::Result<()> {
    mark_state_flag(home, ONBOARDING_STATE_KEY)
}

pub fn next_steps_seen(home: &Path) -> bool {
    state_flag_set(home, NEXT_STEPS_STATE_KEY)
}

pub const NEXT_STEPS_TEXT: &str = "\n下一步建议（首次会话）：\n  - 快速开始：docs/user-guide/00-quickstart.md\n  - 本地自检：`qidi doctor --offline`（docs/user-guide/08-diagnose.md）\n  - 权限与沙箱：docs/user-guide/03-permissions.md、04-sandbox.md\n  - 上下文与成本：TUI 内 `/context`、`/compact`、`/usage`（docs/user-guide/06-context-and-cost.md）\n  - 完整文档：TUI 内输入 `/docs`\n";

/// Print the post-first-session next-step hints at most once per `$QIDI_HOME`.
pub fn maybe_print_next_steps(home: &Path, out: &mut impl Write) -> bool {
    if next_steps_seen(home) {
        return false;
    }
    if out.write_all(NEXT_STEPS_TEXT.as_bytes()).is_err() {
        return false;
    }
    if out.flush().is_err() {
        return false;
    }
    let _ = mark_state_flag(home, NEXT_STEPS_STATE_KEY);
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingAction {
    Prompt,
    MarkSeenSilently,
    Skip,
}

/// Pure acceptance rules for whether the wizard runs.
/// - seen -> never again;
/// - `--no-onboarding` on an interactive terminal closes it and records seen;
/// - non-TTY or an explicit resume never prompts and records nothing.
pub fn onboarding_action(seen: bool, options: OnboardingOptions) -> OnboardingAction {
    if seen {
        return OnboardingAction::Skip;
    }
    if options.no_onboarding {
        return if options.interactive {
            OnboardingAction::MarkSeenSilently
        } else {
            OnboardingAction::Skip
        };
    }
    if !options.interactive || options.resuming {
        return OnboardingAction::Skip;
    }
    OnboardingAction::Prompt
}

/// Post-session teardown hook for `app::run`: only writes the one-shot hint
/// when the restored terminal is still interactive.
pub fn maybe_print_next_steps_to_stderr() -> bool {
    use std::io::IsTerminal;
    if !std::io::stderr().is_terminal() {
        return false;
    }
    let home = cf_config::grok_home();
    let mut stderr = std::io::stderr();
    maybe_print_next_steps(&home, &mut stderr)
}

/// Top-level hook called from `app::run` before terminal init.
pub async fn maybe_run_onboarding(raw_config: &toml::Value, options: OnboardingOptions) {
    let home = cf_config::grok_home();
    match onboarding_action(onboarding_seen(&home), options) {
        OnboardingAction::Skip => {}
        OnboardingAction::MarkSeenSilently => {
            if let Err(error) = mark_onboarding_seen(&home) {
                tracing::warn!(%error, "failed to persist onboarding state");
            }
        }
        OnboardingAction::Prompt => {
            let status = status_from_config(raw_config);
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let mut input = stdin.lock();
            let mut out = stdout.lock();
            let outcome = run_wizard(&mut input, &mut out, status);
            let _ = out.flush();
            drop(out);
            drop(input);

            match outcome {
                Ok(WizardOutcome::Completed { permission_mode }) => {
                    let canonical = permission_mode.canonical();
                    if let Err(error) = cf_shell::util::config::update_config(|cfg| {
                        cfg.ui.permission_mode = Some(canonical.to_string());
                    })
                    .await
                    {
                        tracing::warn!(%error, mode = canonical, "failed to persist onboarding permission mode");
                        let mut stderr = std::io::stderr();
                        let _ = writeln!(
                            stderr,
                            "qidi: 未能保存权限模式 `{canonical}` 到配置：{error}"
                        );
                    }
                }
                Ok(WizardOutcome::Skipped) => {}
                Err(error) => {
                    tracing::warn!(%error, "onboarding wizard input failed; skipping");
                }
            }

            if let Err(error) = mark_onboarding_seen(&home) {
                tracing::warn!(%error, "failed to persist onboarding state");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tempfile::tempdir;

    fn default_status() -> OnboardingStatus {
        OnboardingStatus {
            skills_essential: true,
            auto_compact_threshold_percent: 85,
        }
    }

    fn run_script(input: &str, status: OnboardingStatus) -> (WizardOutcome, String) {
        let mut reader = Cursor::new(input.as_bytes());
        let mut output = Vec::new();
        let outcome = run_wizard(&mut reader, &mut output, status).expect("wizard io");
        (outcome, String::from_utf8(output).expect("utf8 output"))
    }

    #[test]
    fn cli_accepts_no_onboarding_flag() {
        use crate::app::cli::PagerArgs;
        use clap::Parser;
        let default = PagerArgs::try_parse_from(["qidi"]).expect("parse default");
        assert!(!default.no_onboarding);
        let skipped = PagerArgs::try_parse_from(["qidi", "--no-onboarding"]).expect("parse flag");
        assert!(skipped.no_onboarding);
    }

    fn options(no_onboarding: bool, interactive: bool, resuming: bool) -> OnboardingOptions {
        OnboardingOptions {
            no_onboarding,
            interactive,
            resuming,
        }
    }

    #[test]
    fn onboarding_gate_matches_acceptance_flows() {
        // Clean QIDI_HOME, interactive launch -> show the wizard.
        assert_eq!(
            onboarding_action(false, options(false, true, false)),
            OnboardingAction::Prompt
        );
        // Second launch after completion -> never shows again.
        assert_eq!(
            onboarding_action(true, options(false, true, false)),
            OnboardingAction::Skip
        );
        // `--no-onboarding` closes it and records seen.
        assert_eq!(
            onboarding_action(false, options(true, true, false)),
            OnboardingAction::MarkSeenSilently
        );
        // Non-interactive / resume prompts never run and never write state.
        assert_eq!(
            onboarding_action(false, options(false, false, false)),
            OnboardingAction::Skip
        );
        assert_eq!(
            onboarding_action(false, options(false, true, true)),
            OnboardingAction::Skip
        );
        assert_eq!(
            onboarding_action(false, options(true, false, false)),
            OnboardingAction::Skip
        );
    }

    #[test]
    fn default_enter_selects_default_and_copies_doc_wording() {
        let (outcome, text) = run_script("\n\n", default_status());
        assert_eq!(
            outcome,
            WizardOutcome::Completed {
                permission_mode: OnboardingPermissionMode::Default
            }
        );
        assert!(text.contains("按权限规则与提示逐项决定，未命中时询问"));
        assert!(text.contains("自动批准所有工具动作。仅限可信任务，高风险。"));
        assert!(text.contains("上下文压缩"));
        assert!(text.contains("精简技能列表"));
        assert!(text.contains("15-25K token"));
    }

    #[test]
    fn numeric_choices_map_to_canonical_modes() {
        for (input, expected) in [
            ("1\n\n", OnboardingPermissionMode::Default),
            ("2\n\n", OnboardingPermissionMode::Ask),
            ("3\n\n", OnboardingPermissionMode::Auto),
            ("4\n\n", OnboardingPermissionMode::AlwaysApprove),
        ] {
            let (outcome, _) = run_script(input, default_status());
            assert_eq!(
                outcome,
                WizardOutcome::Completed {
                    permission_mode: expected
                },
                "input {input:?}"
            );
        }
    }

    #[test]
    fn invalid_choice_reprompts_then_accepts() {
        let (outcome, text) = run_script("bogus\n3\n\n", default_status());
        assert_eq!(
            outcome,
            WizardOutcome::Completed {
                permission_mode: OnboardingPermissionMode::Auto
            }
        );
        assert!(text.contains("无法识别的选择"));
    }

    #[test]
    fn skip_or_eof_exits_without_completion() {
        assert_eq!(
            run_script("s\n", default_status()).0,
            WizardOutcome::Skipped
        );
        assert_eq!(
            run_script("2\ns\n", default_status()).0,
            WizardOutcome::Skipped
        );
        assert_eq!(run_script("", default_status()).0, WizardOutcome::Skipped);
    }

    #[test]
    fn full_skill_mode_reports_disabled_and_savings() {
        let status = OnboardingStatus {
            skills_essential: false,
            auto_compact_threshold_percent: 70,
        };
        let (_, text) = run_script("\n\n", status);
        assert!(text.contains("[skills].mode = full"));
        assert!(text.contains("每会话约多占 15-25K token"));
        assert!(text.contains("阈值 70%"));
    }

    #[test]
    fn status_from_config_defaults_to_essential_and_85() {
        let empty: toml::Value = toml::from_str("").expect("toml");
        let status = status_from_config(&empty);
        assert!(status.skills_essential);
        assert_eq!(status.auto_compact_threshold_percent, 85);

        let full: toml::Value = toml::from_str(
            "[skills]\nmode = \"full\"\n[session]\nauto_compact_threshold_percent = 70\n",
        )
        .expect("toml");
        let status = status_from_config(&full);
        assert!(!status.skills_essential);
        assert_eq!(status.auto_compact_threshold_percent, 70);
    }

    #[test]
    fn state_markers_roundtrip_and_preserve_other_lines() {
        let dir = tempdir().expect("tempdir");
        let home = dir.path();
        assert!(!onboarding_seen(home));
        assert!(!next_steps_seen(home));

        mark_onboarding_seen(home).expect("mark onboarding");
        assert!(onboarding_seen(home));
        mark_state_flag(home, "other_key").expect("mark other");
        mark_onboarding_seen(home).expect("mark onboarding again");
        let state = std::fs::read_to_string(state_file_path(home)).expect("read state");
        assert_eq!(
            state
                .lines()
                .filter(|line| *line == "onboarding_seen=1")
                .count(),
            1,
            "state:\n{state}"
        );
        assert!(state.contains("other_key=1"), "state:\n{state}");
    }

    #[test]
    fn state_directory_does_not_block_markers() {
        let dir = tempdir().expect("tempdir");
        let home = dir.path();
        // Reproduce a machine where ~/.qidi/state is a directory (e.g. uumit-agent).
        std::fs::create_dir_all(home.join("state")).expect("state dir");
        assert!(!onboarding_seen(home));
        mark_onboarding_seen(home).expect("mark onboarding with state directory present");
        assert!(onboarding_seen(home));
        assert!(home.join("onboarding_state").is_file());
    }

    #[test]
    fn legacy_state_file_is_still_read() {
        let dir = tempdir().expect("tempdir");
        let home = dir.path();
        std::fs::write(home.join("state"), "onboarding_seen=1\n").expect("legacy state");
        assert!(onboarding_seen(home));
    }

    #[test]
    fn next_steps_print_once_per_home() {
        let dir = tempdir().expect("tempdir");
        let home = dir.path();
        let mut first = Vec::new();
        assert!(maybe_print_next_steps(home, &mut first));
        let first_text = String::from_utf8(first).expect("utf8");
        assert!(first_text.contains("qidi doctor --offline"));
        assert!(first_text.contains("docs/user-guide/00-quickstart.md"));
        assert!(first_text.contains("/docs"));

        let mut second = Vec::new();
        assert!(!maybe_print_next_steps(home, &mut second));
        assert!(second.is_empty());
    }
}
