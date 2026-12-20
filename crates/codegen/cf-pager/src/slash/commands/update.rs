//! `/update` — apply a pending update and restart (same flow as Ctrl+U).

use crate::app::actions::Action;
use crate::slash::command::{CommandExecCtx, CommandResult, SlashCommand};

pub struct UpdateCommand;

impl SlashCommand for UpdateCommand {
    fn name(&self) -> &str {
        "update"
    }

    fn description(&self) -> &str {
        "Install the available update and restart"
    }

    fn usage(&self) -> &str {
        "/update"
    }

    fn run(&self, _ctx: &mut CommandExecCtx, _args: &str) -> CommandResult {
        CommandResult::Action(Action::QuitForUpdate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::model_state::ModelState;
    use crate::app::ScreenMode;
    use crate::app::bundle::BundleState;
    use crate::settings::PagerLocalSnapshot;

    static EMPTY_BUNDLE: BundleState = BundleState {
        has_cache: false,
        version: String::new(),
        personas: Vec::new(),
        roles: Vec::new(),
        agents: Vec::new(),
        skills: Vec::new(),
        persona_details: Vec::new(),
        role_details: Vec::new(),
    };

    #[test]
    fn update_command_requests_quit_for_update() {
        let models = ModelState::default();
        let mut ctx = CommandExecCtx {
            models: &models,
            session_id: None,
            bundle_state: &EMPTY_BUNDLE,
            screen_mode: ScreenMode::Inline,
            pager_state: PagerLocalSnapshot::default(),
        };
        let result = UpdateCommand.run(&mut ctx, "");
        assert!(matches!(
            result,
            CommandResult::Action(Action::QuitForUpdate)
        ));
        assert_eq!(UpdateCommand.name(), "update");
        assert_eq!(UpdateCommand.usage(), "/update");
    }
}
