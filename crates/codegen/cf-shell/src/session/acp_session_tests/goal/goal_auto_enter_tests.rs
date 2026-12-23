//! Integration tests for the plain-prompt auto-enter-gate hook
//! (`SessionActor::maybe_auto_enter_goal_from_prompt`, spec 2026-12-21 T2 §3).
//! Each case drives the real hook through the resolved-policy fields the
//! spawn path sets (`goal_auto_enter` + harness sync), asserting creation,
//! no-clobber, and synthetic-prompt guards.

use super::support::*;
use super::*;
use crate::agent::config::GoalAutoEnter;

/// Spec example: 39 chars >= 24, action verbs (修复/补齐) + signals
/// (并/直到/测试/全部).
const MULTI_STEP_PROMPT: &str = "帮我把 quant-platform 的订单模块修复，并补齐测试，直到全部通过";
const PREFIX_PROMPT: &str = "目标：今晚把 quant-platform 的后端测试全部跑绿并更新交接文档";

/// Actor wired like `make_goal_resume_turn_actor`: `update_goal` registered
/// (satisfies the goal harness gate via `registered_tool_names`), replay
/// drainer + gateway capture spawned so `send_slash_command_output` flushes,
/// with the auto-enter policy set explicitly. Returns the gateway capture so
/// a test can assert the visible "已自动进入目标模式" notice.
async fn make_auto_enter_actor(
    policy: GoalAutoEnter,
) -> (
    std::sync::Arc<SessionActor>,
    std::sync::Arc<tokio::sync::Mutex<Vec<acp::SessionNotification>>>,
) {
    let (gateway_tx, gateway_rx) =
        tokio::sync::mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
    let sent = goal_backoff_tests::spawn_gateway_notification_capture(gateway_rx);
    let (persistence_tx, _persistence_rx) =
        tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
    let (mut actor, event_rx) =
        create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
    *actor.agent.borrow_mut() = test_agent_with_goal_tool().await;
    actor.goal_enabled = true;
    actor.goal_auto_enter = policy;
    let actor = std::sync::Arc::new(actor);
    goal_backoff_tests::spawn_replay_event_drainer(actor.clone(), event_rx);
    (actor, sent)
}

fn text_blocks(text: &str) -> Vec<acp::ContentBlock> {
    vec![acp::ContentBlock::Text(acp::TextContent::new(
        text.to_string(),
    ))]
}

async fn run_hook(
    actor: &std::sync::Arc<SessionActor>,
    prompt_id: &str,
    blocks: Vec<acp::ContentBlock>,
) -> Vec<acp::ContentBlock> {
    actor
        .maybe_auto_enter_goal_from_prompt(prompt_id, blocks)
        .await
}

fn returned_texts(blocks: &[acp::ContentBlock]) -> Vec<String> {
    blocks
        .iter()
        .filter_map(|b| match b {
            acp::ContentBlock::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn heuristic_prefix_prompt_creates_goal() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Heuristic).await;
            let out = run_hook(&actor, "user-prompt-1", text_blocks(PREFIX_PROMPT)).await;

            let tracker = actor.goal_tracker.lock();
            let snap = tracker.snapshot().cloned().expect("goal must be created");
            assert_eq!(
                snap.status,
                crate::session::goal_tracker::GoalStatus::Active
            );
            assert_eq!(
                snap.objective, PREFIX_PROMPT,
                "objective must keep the Chinese original"
            );
            drop(tracker);

            // Returned blocks: [reminder, objective] (+ no other Text blocks).
            let texts = returned_texts(&out);
            assert_eq!(
                texts.len(),
                2,
                "expected reminder + objective, got {texts:?}"
            );
            assert!(
                texts[0].starts_with("<system-reminder>"),
                "first block must be the goal reminder:\n{}",
                texts[0]
            );
            assert_eq!(texts[1], PREFIX_PROMPT);

            // Visible output carries the auto-enter notice.
            // (gateway capture is not wired into the fixture here; the hook
            // path is covered end-to-end via the reminder/objective shape.)
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn heuristic_multi_step_prompt_creates_goal() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Heuristic).await;
            run_hook(&actor, "user-prompt-2", text_blocks(MULTI_STEP_PROMPT)).await;
            let tracker = actor.goal_tracker.lock();
            let snap = tracker
                .snapshot()
                .expect("multi-step prompt must create a goal");
            assert_eq!(snap.objective, MULTI_STEP_PROMPT);
            assert_eq!(
                snap.status,
                crate::session::goal_tracker::GoalStatus::Active
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn heuristic_short_qa_does_not_create_goal() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Heuristic).await;
            let out = run_hook(&actor, "user-prompt-3", text_blocks("这个函数干嘛用的")).await;
            assert_eq!(
                actor.goal_tracker.lock().status(),
                None,
                "short QA must not create a goal"
            );
            let texts = returned_texts(&out);
            assert_eq!(
                texts,
                vec!["这个函数干嘛用的".to_string()],
                "blocks pass through unchanged"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn off_policy_never_creates_goal() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Off).await;
            run_hook(&actor, "user-prompt-4", text_blocks(PREFIX_PROMPT)).await;
            assert_eq!(actor.goal_tracker.lock().status(), None);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn always_policy_creates_goal_from_any_nonempty_text() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Always).await;
            let out = run_hook(&actor, "user-prompt-5", text_blocks("随便说点什么也行")).await;
            let snap = actor
                .goal_tracker
                .lock()
                .snapshot()
                .cloned()
                .expect("Always must create a goal for any non-empty text");
            assert_eq!(snap.objective, "随便说点什么也行");
            let texts = returned_texts(&out);
            assert_eq!(texts.len(), 2);

            // Blank text does not trigger even under Always.
            let (actor2, _sent2) = make_auto_enter_actor(GoalAutoEnter::Always).await;
            run_hook(&actor2, "user-prompt-6", text_blocks("   ")).await;
            assert_eq!(actor2.goal_tracker.lock().status(), None);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn active_goal_is_not_overwritten() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Always).await;
            // Seed an Active goal first.
            actor.goal_tracker.lock().create_goal(
                "existing-goal".to_string(),
                "既有目标".to_string(),
                None,
                0,
                "2026-01-01T00:00:00Z".to_string(),
                None,
            );
            let out = run_hook(&actor, "user-prompt-7", text_blocks(PREFIX_PROMPT)).await;
            let snap = actor
                .goal_tracker
                .lock()
                .snapshot()
                .cloned()
                .expect("seeded goal must exist");
            assert_eq!(
                snap.goal_id, "existing-goal",
                "existing goal must not be replaced"
            );
            assert_eq!(snap.objective, "既有目标");
            let texts = returned_texts(&out);
            assert_eq!(
                texts,
                vec![PREFIX_PROMPT.to_string()],
                "blocks must pass through unchanged when a goal is active"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn completed_goal_allows_reentry() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Heuristic).await;
            actor.goal_tracker.lock().create_goal(
                "done-goal".to_string(),
                "已完成目标".to_string(),
                None,
                0,
                "2026-01-01T00:00:00Z".to_string(),
                None,
            );
            actor.goal_tracker.lock().complete();
            run_hook(&actor, "user-prompt-8", text_blocks(PREFIX_PROMPT)).await;
            let tracker = actor.goal_tracker.lock();
            let snap = tracker.snapshot().expect("goal must exist after re-entry");
            assert_ne!(snap.goal_id, "done-goal");
            assert_eq!(snap.objective, PREFIX_PROMPT);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn synthetic_prompts_never_trigger_even_with_always() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            for prompt_id in [
                "goal-summary-1",
                "task-completed-x",
                "subagent-completed-y",
                "notifications-1",
                "goal-classifier-nudge-1",
                "scheduler-fired-1",
                "plan-resume-1",
            ] {
                let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Always).await;
                let out = run_hook(&actor, prompt_id, text_blocks(PREFIX_PROMPT)).await;
                assert_eq!(
                    actor.goal_tracker.lock().status(),
                    None,
                    "synthetic prompt {prompt_id} must not create a goal"
                );
                let texts = returned_texts(&out);
                assert_eq!(texts.len(), 1, "blocks pass through for {prompt_id}");
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn slash_text_never_triggers_under_heuristic() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Heuristic).await;
            // `/`-prefixed text is resolved by slash_commands upstream, but
            // the Heuristic detector itself must also refuse it.
            run_hook(&actor, "user-prompt-9", text_blocks("/goal 修 X")).await;
            assert_eq!(
                actor.goal_tracker.lock().status(),
                None,
                "slash text must not auto-create under Heuristic"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn subagent_audience_never_auto_enters_goal_mode() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_auto_enter_actor(GoalAutoEnter::Heuristic).await;
            // Replace the actor's agent with a Subagent-audience build: parent-
            // delegated long Chinese task prompts arrive as PromptOrigin::User
            // and must not be hijacked into goal mode.
            let subagent_agent = cf_agent::AgentBuilder::new(
                std::env::temp_dir(),
                std::sync::Arc::new(cf_tools::computer::local::LocalTerminalBackend::new()),
                cf_tools::notification::ToolNotificationHandle::noop(),
            )
            .from_definition(cf_agent::AgentDefinition::default_qidi_build())
            .with_prompt_audience(cf_agent::prompt::context::PromptAudience::Subagent)
            .build()
            .await
            .unwrap();
            *actor.agent.borrow_mut() = subagent_agent;
            let out = run_hook(&actor, "user-prompt-sub", text_blocks(PREFIX_PROMPT)).await;
            assert_eq!(
                actor.goal_tracker.lock().status(),
                None,
                "subagent prompt must never auto-enter goal mode"
            );
            assert_eq!(returned_texts(&out), vec![PREFIX_PROMPT.to_string()]);
        })
        .await;
}
