//! `/usage` -- show credit usage or open billing management page.

use crate::app::actions::Action;
use crate::slash::command::{AppCtx, ArgItem, CommandExecCtx, CommandResult, SlashCommand};

/// Show coding credit usage, the current session's cost summary, or manage
/// billing.
///
/// `/usage`          -- show current credit usage
/// `/usage show`     -- same as above
/// `/usage session`  -- scrollback-only cost summary for the active session
/// `/usage manage`   -- open billing management page in browser
pub struct UsageCommand;

impl SlashCommand for UsageCommand {
    fn name(&self) -> &str {
        "usage"
    }

    /// `/cost` is the minimal-mode name for the same credit-usage summary:
    /// it commits a usage/cost system block rather than opening a
    /// pane, so it's an alias rather than a separate command.
    fn aliases(&self) -> &[&str] {
        &["cost"]
    }

    fn description(&self) -> &str {
        "View credit usage, session cost, or manage billing"
    }

    fn usage(&self) -> &str {
        "/usage [show|session|manage]"
    }

    fn takes_args(&self) -> bool {
        true
    }

    fn arg_placeholder(&self) -> Option<&str> {
        Some("show | session | manage")
    }

    fn suggest_args(&self, _ctx: &AppCtx, _args_query: &str) -> Option<Vec<ArgItem>> {
        Some(vec![
            ArgItem {
                display: "show".to_string(),
                match_text: "show".to_string(),
                insert_text: "show".to_string(),
                description: "View credit usage".to_string(),
            },
            ArgItem {
                display: "session".to_string(),
                match_text: "session".to_string(),
                insert_text: "session".to_string(),
                description: "Show this session's cost summary".to_string(),
            },
            ArgItem {
                display: "manage".to_string(),
                match_text: "manage".to_string(),
                insert_text: "manage".to_string(),
                description: "Open billing management page".to_string(),
            },
        ])
    }

    fn run(&self, _ctx: &mut CommandExecCtx, args: &str) -> CommandResult {
        let arg = args.trim();
        match arg {
            "" | "show" => CommandResult::Action(Action::ShowUsage),
            "session" => CommandResult::Action(Action::ShowSessionCost),
            "manage" => {
                CommandResult::Action(Action::OpenUrl("https://qidiai.ltd/?_s=usage".to_string()))
            }
            _ => CommandResult::Error(format!(
                "Unknown argument: {arg}. Use /usage show, /usage session or /usage manage"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::model_state::ModelState;
    use crate::slash::registry::CommandRegistry;

    static DEFAULT_BUNDLE_STATE: crate::app::bundle::BundleState =
        crate::app::bundle::BundleState {
            has_cache: false,
            version: String::new(),
            personas: Vec::new(),
            roles: Vec::new(),
            agents: Vec::new(),
            skills: Vec::new(),
            persona_details: Vec::new(),
            role_details: Vec::new(),
        };

    fn make_ctx(models: &ModelState) -> CommandExecCtx<'_> {
        CommandExecCtx {
            models,
            session_id: None,
            bundle_state: &DEFAULT_BUNDLE_STATE,
            screen_mode: crate::app::ScreenMode::Inline,
            pager_state: crate::settings::PagerLocalSnapshot::default(),
        }
    }

    fn run_usage(args: &str) -> CommandResult {
        let models = ModelState::default();
        let mut ctx = make_ctx(&models);
        UsageCommand.run(&mut ctx, args)
    }

    /// `/usage session` must resolve to an Action — never a Message or a
    /// PassThrough (which would send text to the model).
    #[test]
    fn usage_session_returns_show_session_cost_action() {
        assert!(matches!(
            run_usage("session"),
            CommandResult::Action(Action::ShowSessionCost)
        ));
    }

    /// `/cost` is an alias of `/usage`; `/cost session` must resolve to the
    /// same Action through the shared command, not a separate implementation.
    #[test]
    fn cost_alias_session_returns_show_session_cost_action() {
        let registry = CommandRegistry::new(crate::slash::commands::builtin_commands());
        let cost = registry.get("cost").expect("/cost alias must resolve");
        assert_eq!(cost.name(), "usage");
        let models = ModelState::default();
        let mut ctx = make_ctx(&models);
        assert!(matches!(
            cost.run(&mut ctx, "session"),
            CommandResult::Action(Action::ShowSessionCost)
        ));
    }

    #[test]
    fn usage_session_with_surrounding_whitespace() {
        assert!(matches!(
            run_usage("  session  "),
            CommandResult::Action(Action::ShowSessionCost)
        ));
    }

    /// The pre-existing show/manage branches stay intact.
    #[test]
    fn usage_show_and_manage_unchanged() {
        assert!(matches!(
            run_usage("show"),
            CommandResult::Action(Action::ShowUsage)
        ));
        match run_usage("manage") {
            CommandResult::Action(Action::OpenUrl(url)) => {
                assert_eq!(url, "https://qidiai.ltd/?_s=usage");
            }
            other => panic!("expected Action(OpenUrl), got {other:?}"),
        }
    }

    /// Unknown args still fail with a message, and the message names the
    /// three supported arguments.
    #[test]
    fn usage_unknown_argument_is_an_error() {
        match run_usage("bogus") {
            CommandResult::Error(msg) => {
                assert!(msg.contains("session"), "got: {msg}");
                assert!(msg.contains("show"), "got: {msg}");
                assert!(msg.contains("manage"), "got: {msg}");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    /// Suggestions advertise all three arguments in display order.
    #[test]
    fn usage_suggest_args_returns_three_items() {
        let models = ModelState::default();
        let ctx = AppCtx {
            models: &models,
            cwd: std::path::Path::new("."),
            has_session_announcements: false,
            screen_mode: crate::app::ScreenMode::Fullscreen,
        };
        let items = UsageCommand
            .suggest_args(&ctx, "")
            .expect("should have suggestions");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].insert_text, "show");
        assert_eq!(items[1].insert_text, "session");
        assert_eq!(items[2].insert_text, "manage");
        assert_eq!(UsageCommand.arg_placeholder(), Some("show | session | manage"));
    }
}
