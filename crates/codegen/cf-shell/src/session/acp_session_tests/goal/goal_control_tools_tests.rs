//! Integration tests for the goal-control channel (`create_goal` /
//! `get_goal` tools, spec 2026-12-21 T3 §2/§4):
//! `SessionActor::handle_goal_control` gates (harness / human-turn /
//! objective / no-clobber), snapshot serialization, the `GoalAutoEnter::Model`
//! no-deterministic-hook contract, the turn-end continuation hand-off, and
//! an end-to-end tool `run()` ack round-trip over the real Resource channel.
use super::support::*;
use super::*;
use cf_tools::implementations::qidi_build::goal_control::{
    GoalControlAck, GoalControlRequest,
};

const CN_OBJECTIVE: &str = "帮我把订单模块修复，并补齐测试直到全部通过";

/// Actor wired like `goal_auto_enter_tests::make_auto_enter_actor`:
/// `update_goal` registered (goal harness gate), replay drainer + gateway
/// capture spawned so `send_slash_command_output` flushes, goal mode on.
async fn make_goal_control_actor(
    policy: crate::agent::config::GoalAutoEnter,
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
    set_goal_harness_for_tests(&actor);
    let actor = std::sync::Arc::new(actor);
    goal_backoff_tests::spawn_replay_event_drainer(actor.clone(), event_rx);
    (actor, sent)
}

fn seed_user_turn(actor: &SessionActor, prompt_id: &str) {
    *actor.current_prompt_id.lock().unwrap() = Some(prompt_id.to_string());
}

async fn create_via_channel(
    actor: &SessionActor,
    objective: &str,
) -> GoalControlAck {
    actor.handle_goal_control(GoalControlRequest::Create {
        objective: objective.to_string(),
    })
    .await
}

async fn get_via_channel(actor: &SessionActor) -> GoalControlAck {
    actor.handle_goal_control(GoalControlRequest::Get).await
}

fn notification_text(n: &acp::SessionNotification) -> Option<String> {
    match &n.update {
        acp::SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
            acp::ContentBlock::Text(t) => Some(t.text.clone()),
            _ => None,
        },
        _ => None,
    }
}

async fn visible_texts(sent: &tokio::sync::Mutex<Vec<acp::SessionNotification>>) -> String {
    let guard = sent.lock().await;
    let mut out = String::new();
    for n in guard.iter() {
        if let Some(t) = notification_text(n) {
            out.push_str(&t);
            out.push('\n');
        }
    }
    out
}

// --- case 1: happy path create on a direct user turn ----------------------

#[tokio::test(flavor = "current_thread")]
async fn create_on_user_turn_succeeds_with_verbatim_chinese_objective() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            seed_user_turn(&actor, "user-prompt-1");
            let ack = create_via_channel(&actor, &format!("  {CN_OBJECTIVE}\n")).await;
            match ack {
                GoalControlAck::Created(snap) => {
                    assert_eq!(snap.objective, CN_OBJECTIVE, "objective kept verbatim (trim only)");
                    assert_eq!(snap.status, "active");
                    // A freshly created goal starts in Executing (the
                    // harness immediately drives it), same as the `/goal`
                    // builtin path — tracker.rs:947.
                    assert_eq!(snap.phase, "executing");
                    assert_eq!(snap.total_worker_rounds, 0);
                    assert_eq!(snap.total_verify_rounds, 0);
                    assert!(!snap.id.is_empty());
                }
                other => panic!("expected Created; got {other:?}"),
            }
            let tracker = actor.goal_tracker.lock();
            assert_eq!(
                tracker.status(),
                Some(crate::session::goal_tracker::GoalStatus::Active)
            );
            drop(tracker);
            let visible = visible_texts(&sent).await;
            assert!(
                visible.contains("已进入目标模式"),
                "visible notice must include 已进入目标模式"
            );
            assert!(visible.contains(CN_OBJECTIVE));
        })
        .await;
}

// --- case 2: synthetic / absent prompt id is refused -----------------------

#[tokio::test(flavor = "current_thread")]
async fn create_refused_for_synthetic_or_missing_prompt_id() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            for prompt_id in ["goal-summary-abc", "goal-classifier-nudge-1", "scheduler-fired-1"] {
                let (actor, _sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
                seed_user_turn(&actor, prompt_id);
                let ack = create_via_channel(&actor, CN_OBJECTIVE).await;
                match ack {
                    GoalControlAck::Rejected { kind, .. } => {
                        assert_eq!(kind, "goal_create_not_human_turn", "prompt_id={prompt_id}");
                    }
                    other => panic!("expected rejection for {prompt_id}; got {other:?}"),
                }
                assert_eq!(actor.goal_tracker.lock().status(), None);
            }
            // No turn in flight (None) is also refused.
            let (actor, _sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            let ack = create_via_channel(&actor, CN_OBJECTIVE).await;
            assert!(matches!(ack, GoalControlAck::Rejected { kind: "goal_create_not_human_turn", .. }));
            assert_eq!(actor.goal_tracker.lock().status(), None);
        })
        .await;
}

// --- case 3: no-clobber; Complete allows re-creation -----------------------

#[tokio::test(flavor = "current_thread")]
async fn create_refused_while_goal_unfinished_and_allowed_after_complete() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            seed_user_turn(&actor, "user-prompt-2");
            actor.goal_tracker.lock().create_goal(
                "existing-goal".to_string(),
                "既有目标".to_string(),
                None,
                0,
                "2026-01-01T00:00:00Z".to_string(),
                None,
            );
            for _ in 0..3 {
                let ack = create_via_channel(&actor, "新目标").await;
                match ack {
                    GoalControlAck::Rejected { kind, detail } => {
                        assert_eq!(kind, "goal_create_already_exists");
                        assert!(detail.contains("existing-goal") || detail.contains("既有目标"));
                        assert!(detail.contains("active"), "detail carries status: {detail}");
                    }
                    other => panic!("expected already_exists; got {other:?}"),
                }
                let snap = actor.goal_tracker.lock().snapshot().cloned().unwrap();
                assert_eq!(snap.objective, "既有目标", "原 objective 不被覆盖");
                assert_eq!(snap.goal_id, "existing-goal");
            }
            // Complete → re-create allowed.
            actor.goal_tracker.lock().complete();
            let ack = create_via_channel(&actor, "新目标").await;
            match ack {
                GoalControlAck::Created(snap) => {
                    assert_eq!(snap.objective, "新目标");
                    assert_eq!(snap.status, "active");
                    assert_ne!(snap.id, "existing-goal");
                }
                other => panic!("expected Created after Complete; got {other:?}"),
            }
            assert_eq!(
                actor.goal_tracker.lock().status(),
                Some(crate::session::goal_tracker::GoalStatus::Active)
            );
        })
        .await;
}

// --- case 4: harness disabled ----------------------------------------------

#[tokio::test(flavor = "current_thread")]
async fn create_refused_when_harness_disabled() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            // Harness flag off (toolset lacks goal tools).
            let (actor, _sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            actor.goal_harness_enabled.store(false, std::sync::atomic::Ordering::Relaxed);
            seed_user_turn(&actor, "user-prompt-3");
            let ack = create_via_channel(&actor, CN_OBJECTIVE).await;
            assert!(matches!(ack, GoalControlAck::Rejected { kind: "goal_control_harness_disabled", .. }));
            assert_eq!(actor.goal_tracker.lock().status(), None);
            // Master switch off — rebuild an actor whose `goal_enabled` is
            // false from the start (field is a plain bool, not a Cell).
            let (gateway_tx, _gateway_rx) =
                tokio::sync::mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let (persistence_tx, _persistence_rx) =
                tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
            let (mut actor2, _event_rx2) =
                create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
            *actor2.agent.borrow_mut() = test_agent_with_goal_tool().await;
            actor2.goal_enabled = false;
            set_goal_harness_for_tests(&actor2);
            seed_user_turn(&actor2, "user-prompt-4");
            let ack = create_via_channel(&actor2, CN_OBJECTIVE).await;
            assert!(matches!(ack, GoalControlAck::Rejected { kind: "goal_control_harness_disabled", .. }));
        })
        .await;
}

// --- case 5: Get — null and full snapshot -----------------------------------

#[tokio::test(flavor = "current_thread")]
async fn get_returns_null_without_goal_and_full_snapshot_with_goal() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            // No goal → Snapshot(None), even with no harness/user turn (read-only).
            match get_via_channel(&actor).await {
                GoalControlAck::Snapshot(None) => {}
                other => panic!("expected Snapshot(None); got {other:?}"),
            }
            actor.goal_tracker.lock().create_goal(
                "goal-read".to_string(),
                CN_OBJECTIVE.to_string(),
                None,
                0,
                "2026-01-01T00:00:00Z".to_string(),
                None,
            );
            match get_via_channel(&actor).await {
                GoalControlAck::Snapshot(Some(snap)) => {
                    assert_eq!(snap.id, "goal-read");
                    assert_eq!(snap.objective, CN_OBJECTIVE);
                    assert_eq!(snap.status, "active");
                    assert_eq!(snap.phase, "executing");
                    assert_eq!(snap.total_worker_rounds, 0);
                    assert_eq!(snap.total_verify_rounds, 0);
                    let tracker = actor.goal_tracker.lock();
                    let o = tracker.snapshot().unwrap();
                    assert_eq!(o.total_worker_rounds, snap.total_worker_rounds);
                    assert_eq!(o.total_verify_rounds, snap.total_verify_rounds);
                }
                other => panic!("expected Snapshot(Some(..)); got {other:?}"),
            }
        })
        .await;
}

// --- case 8 (part): Model policy — no deterministic hook, tool path works ----

#[tokio::test(flavor = "current_thread")]
async fn model_policy_fires_no_hook_but_tool_create_works() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) =
                make_goal_control_actor(crate::agent::config::GoalAutoEnter::Model).await;
            let blocks = vec![acp::ContentBlock::Text(acp::TextContent::new(
                "帮我把 quant-platform 的订单模块修复，并补齐测试，直到全部通过".to_string(),
            ))];
            let out = actor
                .maybe_auto_enter_goal_from_prompt("user-prompt-5", blocks)
                .await;
            assert_eq!(actor.goal_tracker.lock().status(), None, "Model 档不自动创建");
            assert_eq!(out.len(), 1, "blocks pass through untouched");
            seed_user_turn(&actor, "user-prompt-6");
            let ack = create_via_channel(&actor, CN_OBJECTIVE).await;
            let ok = matches!(&ack, GoalControlAck::Created(s) if s.status == "active");
            assert!(ok, "Model 档下 create_goal 工具路径仍可创建; got {ack:?}");
        })
        .await;
}

// --- case (spec §1): defensive objective validation -------------------------

#[tokio::test(flavor = "current_thread")]
async fn create_rejects_empty_or_oversized_objective_defensively() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            seed_user_turn(&actor, "user-prompt-7");
            let ack = create_via_channel(&actor, "   ").await;
            assert!(matches!(ack, GoalControlAck::Rejected { kind: "goal_create_invalid_objective", .. }));
            let long = "x".repeat(
                cf_tools::implementations::qidi_build::goal_control::GOAL_OBJECTIVE_MAX_CHARS + 1,
            );
            let ack = create_via_channel(&actor, &long).await;
            assert!(matches!(ack, GoalControlAck::Rejected { kind: "goal_create_invalid_objective", .. }));
            assert_eq!(actor.goal_tracker.lock().status(), None);
        })
        .await;
}

// --- turn-end continuation hand-off (spec §2 语义定稿) ----------------------

#[tokio::test(flavor = "current_thread")]
async fn created_goal_is_picked_up_by_turn_end_continuation() {
    use crate::sampling::ConversationItem;
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) = make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            seed_user_turn(&actor, "user-prompt-8");
            let ack = create_via_channel(&actor, CN_OBJECTIVE).await;
            assert!(matches!(ack, GoalControlAck::Created(..)));
            // Simulate the turn ending with an ordinary assistant reply.
            actor
                .chat_state_handle
                .push_assistant_response(ConversationItem::assistant("Working on it."));
            // The turn-end continuation path must enqueue a GoalSummary
            // directive carrying the objective (not just tracker=Active).
            actor.maybe_queue_goal_continuation().await;
            let state = actor.state.lock().await;
            let queued: Vec<_> = state
                .pending_inputs
                .iter()
                .filter(|i| matches!(i.origin, crate::session::PromptOrigin::GoalSummary))
                .collect();
            assert_eq!(queued.len(), 1, "exactly one GoalSummary continuation queued");
            let blocks = &queued[0].prompt_blocks;
            let text: String = blocks
                .iter()
                .filter_map(|b| match b {
                    acp::ContentBlock::Text(t) => Some(t.text.clone()),
                    _ => None,
                })
                .collect();
            assert!(
                text.contains(CN_OBJECTIVE),
                "continuation directive must embed the objective; got: {text}"
            );
            assert_eq!(
                actor.goal_tracker.lock().status(),
                Some(crate::session::goal_tracker::GoalStatus::Active)
            );
        })
        .await;
}

// --- case 6: end-to-end tool run() ack round-trip ----------------------------

/// Spawn the goal-control drainer exactly as `spawn_session_actor` does.
fn spawn_goal_control_drainer(actor: &std::sync::Arc<SessionActor>) {
    let drainer_session = actor.clone();
    let Some(mut rx) = actor.goal_control_rx.borrow_mut().take() else {
        unreachable!("test fixture must keep goal_control_rx");
    };
    tokio::task::spawn_local(async move {
        while let Some((req, ack_tx)) = rx.recv().await {
            let ack = drainer_session.handle_goal_control(req).await;
            let _ = ack_tx.send(ack);
        }
    });
}

fn tool_ctx_with_handle(
    handle: cf_tools::implementations::qidi_build::goal_control::GoalControlHandle,
) -> cf_tool_runtime::ToolCallContext {
    use cf_tools::types::resources::Resources;
    let mut resources = Resources::new();
    resources.insert(handle);
    let mut ctx = cf_tool_runtime::ToolCallContext::default();
    ctx.extensions.insert(resources.into_shared());
    ctx
}

fn tool_error_code(err: &cf_tool_runtime::ToolError) -> String {
    err.details
        .as_ref()
        .and_then(|d| d.get("code"))
        .and_then(|c| c.as_str())
        .unwrap_or_default()
        .to_string()
}

/// Drive `fut` while repeatedly yielding to the local executor so the
/// spawned drainer task gets scheduled (a `tokio::task::spawn_local`
/// task only runs when the current task awaits and yields). Without
/// this the tool's blocking ack await never observes the drainer.
async fn run_with_drainer_drive<T>(
    fut: impl std::future::Future<Output = T>,
) -> T {
    tokio::pin!(fut);
    loop {
        tokio::select! {
            biased;
            out = &mut fut => return out,
            _ = tokio::time::sleep(std::time::Duration::from_millis(5)) => {
                // Loop: keep yielding until the future completes. The
                // 5ms sleep gives the drainer task a real scheduling slot.
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn create_goal_tool_round_trip_returns_compact_json_summary() {
    use cf_tool_runtime::Tool;
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, sent) =
                make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            spawn_goal_control_drainer(&actor);
            // Give the spawned drainer task a scheduling chance to attach
            // to the channel before the tool's blocking send/await.
            tokio::task::yield_now().await;
            seed_user_turn(&actor, "user-prompt-9");
            let out = run_with_drainer_drive(async {
                cf_tools::implementations::qidi_build::CreateGoalTool
                    .run(
                        tool_ctx_with_handle(cf_tools::implementations::qidi_build::goal_control::GoalControlHandle(
                            actor.goal_control_tx.clone(),
                        )),
                        cf_tools::implementations::qidi_build::CreateGoalInput {
                            objective: CN_OBJECTIVE.to_string(),
                        },
                    )
                    .await
            })
            .await
            .expect("create_goal run() must succeed");
            assert!(out.success);
            let value: serde_json::Value =
                serde_json::from_str(&out.summary).expect("summary must be valid compact JSON");
            assert_eq!(value["ok"], serde_json::json!(true));
            assert_eq!(value["goal"]["objective"], CN_OBJECTIVE);
            assert_eq!(value["goal"]["status"], "active");
            assert!(value["hint"].as_str().unwrap().contains("update_goal(completed=true)"));
            assert!(visible_texts(&sent).await.contains("已进入目标模式"));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn get_goal_tool_round_trip_null_and_snapshot() {
    use cf_tool_runtime::Tool;
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) =
                make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
            spawn_goal_control_drainer(&actor);
            let out = run_with_drainer_drive(async {
                cf_tools::implementations::qidi_build::GetGoalTool
                    .run(
                        tool_ctx_with_handle(cf_tools::implementations::qidi_build::goal_control::GoalControlHandle(
                            actor.goal_control_tx.clone(),
                        )),
                        cf_tools::implementations::qidi_build::GetGoalInput {},
                    )
                    .await
            })
            .await
            .expect("get_goal run() must succeed without a goal");
            assert_eq!(out.summary, r#"{"goal":null}"#);
            actor.goal_tracker.lock().create_goal(
                "goal-e2e".to_string(),
                CN_OBJECTIVE.to_string(),
                None,
                0,
                "2026-01-01T00:00:00Z".to_string(),
                None,
            );
            let out = run_with_drainer_drive(async {
                cf_tools::implementations::qidi_build::GetGoalTool
                    .run(
                        tool_ctx_with_handle(cf_tools::implementations::qidi_build::goal_control::GoalControlHandle(
                            actor.goal_control_tx.clone(),
                        )),
                        cf_tools::implementations::qidi_build::GetGoalInput {},
                    )
                    .await
            })
            .await
            .expect("get_goal run() must succeed");
            let value: serde_json::Value =
                serde_json::from_str(&out.summary).expect("summary must be valid compact JSON");
            assert!(value.get("hint").is_none(), "get summary carries no hint");
            assert_eq!(value["goal"]["id"], "goal-e2e");
            assert_eq!(value["goal"]["objective"], CN_OBJECTIVE);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn create_goal_tool_run_rejects_when_handle_unregistered() {
    use cf_tool_runtime::Tool;
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            // Empty Resources (no SharedResources at all) → the runtime's
            // `missing_resources` gate fires before the tool body.
            let err = cf_tools::implementations::qidi_build::CreateGoalTool
                .run(
                    cf_tool_runtime::ToolCallContext::default(),
                    cf_tools::implementations::qidi_build::CreateGoalInput {
                        objective: CN_OBJECTIVE.to_string(),
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(tool_error_code(&err), "missing_resources");
            // SharedResources present but GoalControlHandle NOT registered →
            // the tool's own harness-disabled code.
            let ctx_no_handle = {
                use cf_tools::types::resources::Resources;
                let resources = Resources::new();
                let mut ctx = cf_tool_runtime::ToolCallContext::default();
                ctx.extensions.insert(resources.into_shared());
                ctx
            };
            let err = cf_tools::implementations::qidi_build::CreateGoalTool
                .run(
                    ctx_no_handle,
                    cf_tools::implementations::qidi_build::CreateGoalInput {
                        objective: CN_OBJECTIVE.to_string(),
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(tool_error_code(&err), "goal_control_harness_disabled");
            // Empty objective is rejected before the channel hop too.
            let err = cf_tools::implementations::qidi_build::CreateGoalTool
                .run(
                    cf_tool_runtime::ToolCallContext::default(),
                    cf_tools::implementations::qidi_build::CreateGoalInput {
                        objective: "  ".to_string(),
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(tool_error_code(&err), "goal_objective_empty");
        })
        .await;
}

// --- paused statuses also reject (no-clobber family) -------------------------

#[tokio::test(flavor = "current_thread")]
async fn create_refused_for_paused_and_blocked_goals() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            use crate::session::goal_tracker::GoalPauseReason;
            for (pause, wire) in [
                (GoalPauseReason::User, "user_paused"),
                (GoalPauseReason::BackOff, "back_off_paused"),
                (GoalPauseReason::Verification, "blocked"),
            ] {
                let (actor, _sent) =
                    make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
                seed_user_turn(&actor, "user-prompt-10");
                actor.goal_tracker.lock().create_goal(
                    "paused-goal".to_string(),
                    "既有目标".to_string(),
                    None,
                    0,
                    "2026-01-01T00:00:00Z".to_string(),
                    None,
                );
                actor.goal_tracker.lock().pause(pause);
                let ack = create_via_channel(&actor, "新目标").await;
                match ack {
                    GoalControlAck::Rejected { kind, detail } => {
                        assert_eq!(kind, "goal_create_already_exists");
                        assert!(
                            detail.contains(wire),
                            "detail carries wire status {wire}: {detail}"
                        );
                    }
                    other => panic!("expected already_exists for paused; got {other:?}"),
                }
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn create_refused_for_subagent_audience() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (actor, _sent) =
                make_goal_control_actor(crate::agent::config::GoalAutoEnter::Off).await;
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
            seed_user_turn(&actor, "user-prompt-sub");
            let ack = create_via_channel(&actor, CN_OBJECTIVE).await;
            match ack {
                GoalControlAck::Rejected { kind, .. } => {
                    assert_eq!(kind, "goal_create_not_primary_agent");
                }
                other => panic!("expected not_primary_agent rejection; got {other:?}"),
            }
            assert_eq!(actor.goal_tracker.lock().status(), None);
        })
        .await;
}
