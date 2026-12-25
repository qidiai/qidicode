//! Goal plan checklist → TodoWrite state / Plan notification sync tests.
//!
//! The goal detail panel's Progress section renders the session TodoWrite
//! state; the harness treats `plan.md`'s `## Task checklist` as the source of
//! truth. These tests drive the real `sync_plan_checklist_from_tracker()` on a
//! session actor and assert both the TodoState resource and the emitted ACP
//! Plan notification reflect the plan checkboxes.

use super::support::*;
use super::*;
use cf_tools::implementations::qidi_build::todo::{TodoState, TodoStatus};
use cf_tools::types::resources::State;

#[tokio::test(flavor = "current_thread")]
async fn plan_checklist_syncs_into_todo_state_and_plan_notification() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, gateway_rx) =
                tokio::sync::mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let sent = goal_backoff_tests::spawn_gateway_notification_capture(gateway_rx);
            let (persistence_tx, _persistence_rx) =
                tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
            let (mut actor, event_rx) =
                create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
            actor.goal_enabled = true;
            actor.goal_planner_enabled = true;
            let dir = tempfile::tempdir().expect("tempdir");
            let plan_path = dir.path().join("plan.md");
            std::fs::write(
                &plan_path,
                "# Plan\n\n## Task checklist\n- [x] audit\n- [ ] implement\n- [ ] verify\n\n## Notes\n- [ ] stray\n",
            )
            .expect("write plan");
            actor.goal_tracker.lock().create_goal(
                "g-plan-sync".to_string(),
                "objective".to_string(),
                None,
                0,
                chrono::Utc::now().to_rfc3339(),
                None,
            );
            {
                let mut tracker = actor.goal_tracker.lock();
                let o = tracker.snapshot_mut().expect("orchestration");
                o.plan_file = Some(plan_path.clone());
            }
            let actor = std::sync::Arc::new(actor);
            goal_backoff_tests::spawn_replay_event_drainer(actor.clone(), event_rx);

            actor.sync_plan_checklist_from_tracker().await;

            let bridge = actor.agent.borrow().tool_bridge().clone();
            let state = bridge
                .read_resource::<State<TodoState>>()
                .await
                .expect("TodoState resource must be updated");
            let items: Vec<(String, TodoStatus)> = state
                .0
                .todo_items()
                .map(|t| (t.content.clone(), t.status))
                .collect();
            assert_eq!(
                items,
                vec![
                    ("audit".to_string(), TodoStatus::Completed),
                    ("implement".to_string(), TodoStatus::Pending),
                    ("verify".to_string(), TodoStatus::Pending),
                ],
                "TodoWrite state mirrors the plan Task checklist (not Notes)"
            );

            // Let the replay drainer + gateway capture task run.
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let plan_notifs: Vec<Vec<acp::PlanEntryStatus>> = sent
                .lock()
                .await
                .iter()
                .filter_map(|n| match &n.update {
                    acp::SessionUpdate::Plan(p) => Some(
                        p.entries
                            .iter()
                            .map(|e| e.status.clone())
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                })
                .collect();
            assert!(
                plan_notifs.iter().any(|s| {
                    s == &vec![
                        acp::PlanEntryStatus::Completed,
                        acp::PlanEntryStatus::Pending,
                        acp::PlanEntryStatus::Pending,
                    ]
                }),
                "a Plan notification with the synced statuses must be emitted; got {plan_notifs:?}"
            );

            // Flip another checkbox in plan.md, re-sync, and confirm the
            // panel-facing state follows the plan in real time.
            std::fs::write(
                &plan_path,
                "# Plan\n\n## Task checklist\n- [x] audit\n- [x] implement\n- [ ] verify\n",
            )
            .expect("update plan");
            actor.sync_plan_checklist_from_tracker().await;
            let state = bridge
                .read_resource::<State<TodoState>>()
                .await
                .expect("TodoState resource updated");
            let statuses: Vec<TodoStatus> = state
                .0
                .todo_items()
                .map(|t| t.status.clone())
                .collect();
            assert_eq!(
                statuses,
                vec![
                    TodoStatus::Completed,
                    TodoStatus::Completed,
                    TodoStatus::Pending,
                ],
                "re-sync reflects the flipped checkbox"
            );
        })
        .await;
}
