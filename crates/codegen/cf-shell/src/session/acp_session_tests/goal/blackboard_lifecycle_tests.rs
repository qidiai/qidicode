//! Goal-private blackboard lifecycle tests: creation, isolation, resume
//! preservation, completion cleanup, and global-memory isolation.

use super::support::*;
use super::*;
use cf_tools::implementations::qidi_build::blackboard::{
    BLACKBOARD_DIR_NAME, BlackboardHandle, BlackboardKind, BlackboardStatus, BlackboardStore,
    BlackboardWriteInput, main_access,
};
use std::path::PathBuf;

fn goal_blackboard_root(verifier_id: &str) -> PathBuf {
    crate::session::goal_tracker::goal_scratch_root(verifier_id).join(BLACKBOARD_DIR_NAME)
}

fn write_input(key: &str, body: &str) -> BlackboardWriteInput {
    BlackboardWriteInput {
        key: key.to_string(),
        kind: BlackboardKind::Finding,
        status: BlackboardStatus::Open,
        body: body.to_string(),
        refs: Vec::new(),
    }
}

fn create_tracker_goal(
    session_dir: &std::path::Path,
    goal_id: &str,
) -> (crate::session::goal_tracker::GoalTracker, String) {
    let mut tracker = crate::session::goal_tracker::GoalTracker::new(session_dir.to_path_buf());
    tracker.create_goal(
        goal_id.to_string(),
        "test goal".to_string(),
        None,
        0,
        chrono::Utc::now().to_rfc3339(),
        None,
    );
    let verifier_id = tracker
        .snapshot()
        .expect("goal snapshot")
        .verifier_id
        .clone();
    (tracker, verifier_id)
}

fn memory_snapshot() -> Option<Vec<PathBuf>> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    let mem = home.join(".qidi").join("memory");
    if !mem.is_dir() {
        return None;
    }
    let mut out = Vec::new();
    let mut stack = vec![mem];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out.sort();
    Some(out)
}

#[test]
fn new_goal_gets_empty_blackboard_and_complete_removes_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut tracker, verifier_id) = create_tracker_goal(dir.path(), "g-complete");
    let root = goal_blackboard_root(&verifier_id);
    let store = BlackboardStore::new(&root);
    store.init().expect("init blackboard");
    assert!(store.main_state().expect("state").is_empty(), "new goal blackboard is empty");

    store
        .write_entry("main", "main", &write_input("k", "v"))
        .expect("write");
    assert!(!store.main_state().expect("state").is_empty(), "entry present before complete");
    assert!(root.exists(), "blackboard dir exists while active");

    assert!(tracker.complete(), "complete transition applied");
    assert!(!root.exists(), "complete must remove blackboard with scratch root");
    assert!(
        !crate::session::goal_tracker::goal_scratch_root(&verifier_id).exists(),
        "scratch root removed"
    );
}

#[test]
fn two_goals_have_isolated_blackboards() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_t1, v1) = create_tracker_goal(dir.path(), "g-1");
    let (_t2, v2) = create_tracker_goal(dir.path(), "g-2");
    assert_ne!(v1, v2, "each goal gets its own verifier id");
    let r1 = goal_blackboard_root(&v1);
    let r2 = goal_blackboard_root(&v2);
    assert_ne!(r1, r2, "distinct blackboard roots");
    let s1 = BlackboardStore::new(&r1);
    let s2 = BlackboardStore::new(&r2);
    s1.init().expect("init 1");
    s2.init().expect("init 2");
    s1.write_entry("main", "main", &write_input("only-1", "x"))
        .expect("write 1");
    assert!(s2.main_state().expect("state 2").is_empty(), "goal 2 cannot see goal 1 entries");
}

#[test]
fn resume_keeps_existing_blackboard_content() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_tracker, verifier_id) = create_tracker_goal(dir.path(), "g-resume");
    let root = goal_blackboard_root(&verifier_id);
    let store = BlackboardStore::new(&root);
    store.init().expect("init");
    store
        .write_entry("main", "main", &write_input("keep", "value"))
        .expect("write");
    // Simulate a resume: restore snapshot (which calls ensure_goal_scratch_root)
    // and re-init the blackboard.
    store.init().expect("re-init on resume");
    let state = store.main_state().expect("state");
    assert_eq!(state["keep"].body, "value", "resume preserves blackboard content");
}

#[test]
fn blackboard_writes_do_not_touch_global_memory() {
    let before = memory_snapshot();
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut tracker, verifier_id) = create_tracker_goal(dir.path(), "g-memory");
    let root = goal_blackboard_root(&verifier_id);
    let store = BlackboardStore::new(&root);
    store.init().expect("init");
    store
        .write_entry("main", "main", &write_input("marker-key", "marker-body"))
        .expect("write");
    assert!(tracker.complete(), "complete");
    let after = memory_snapshot();
    match (before, after) {
        (Some(b), Some(a)) => assert_eq!(b, a, "blackboard must not create files under ~/.qidi/memory"),
        _ => { /* no global memory dir on this machine: nothing to pollute */ }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn session_actor_sync_sets_and_clears_blackboard_access() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, gateway_rx) =
                tokio::sync::mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let _sent = goal_backoff_tests::spawn_gateway_notification_capture(gateway_rx);
            let (persistence_tx, _persistence_rx) =
                tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
            let (mut actor, event_rx) =
                create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
            *actor.agent.borrow_mut() = test_agent_with_goal_tool().await;
            actor.goal_enabled = true;
            let handle = BlackboardHandle::default();
            actor.tool_context.blackboard = Some(handle.clone());
            let actor = std::sync::Arc::new(actor);
            goal_backoff_tests::spawn_replay_event_drainer(actor.clone(), event_rx);

            // Before any goal: access is None.
            actor.sync_blackboard_access();
            assert!(handle.get().is_none(), "no goal => no blackboard access");

            // Create goal directly on the tracker, then sync.
            actor.goal_tracker.lock().create_goal(
                "g-actor".to_string(),
                "objective".to_string(),
                None,
                0,
                chrono::Utc::now().to_rfc3339(),
                None,
            );
            actor.sync_blackboard_access();
            let access = handle.get().expect("active goal must expose main access");
            assert!(access.is_main(), "main role");
            assert!(access.root.ends_with(BLACKBOARD_DIR_NAME), "blackboard dir");
            assert!(access.root.is_dir(), "blackboard directory created");
            assert!(
                BlackboardStore::new(&access.root).main_state().expect("state").is_empty(),
                "new goal blackboard starts empty"
            );

            // Complete -> access cleared and directory removed.
            assert!(actor.goal_tracker.lock().complete(), "complete");
            actor.sync_blackboard_access();
            assert!(handle.get().is_none(), "completed goal clears blackboard access");
            assert!(!access.root.exists(), "completed goal removes blackboard dir");
        })
        .await;
}

#[test]
fn verifier_prompt_includes_blackboard_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join(BLACKBOARD_DIR_NAME);
    let store = BlackboardStore::new(&root);
    store.init().expect("init");
    store
        .write_entry("main", "main", &write_input("impl/evidence", "screenshot at /tmp/x.png"))
        .expect("write");
    let mut prompt = crate::session::goal_planner::RoleRenderedPrompt {
        primary: "verify the goal".to_string(),
        fallback: "verify fallback".to_string(),
    };
    crate::session::goal_classifier::append_blackboard_index(&root, &mut prompt);
    assert!(prompt.primary.contains("impl/evidence"), "primary prompt has index: {}", prompt.primary);
    assert!(prompt.fallback.contains("impl/evidence"), "fallback prompt has index: {}", prompt.fallback);
    assert!(prompt.primary.contains("<goal-blackboard>"), "blackboard block present");
}

#[tokio::test(flavor = "current_thread")]
async fn subagent_handle_survives_spawn_sync_and_writes_through_tool_bridge() {
    use cf_tools::implementations::qidi_build::blackboard::{
        BlackboardListTool, BlackboardMergeTool, BlackboardReadTool, BlackboardSearchTool,
        BlackboardWriteTool, subagent_access,
    };
    use cf_tools::registry::types::ToolConfig;

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let dir = tempfile::tempdir().expect("tempdir");
            let root = dir.path().join(BLACKBOARD_DIR_NAME);
            let store = BlackboardStore::new(&root);
            store.init().expect("init");
            store.create_branch("sub-real", "sub-real").expect("branch");

            // --- Child session path: spawn_session_actor calls
            // sync_blackboard_access() for every session, including subagents
            // whose GoalTracker has no orchestration.
            let (gateway_tx, gateway_rx) =
                tokio::sync::mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let _sent = goal_backoff_tests::spawn_gateway_notification_capture(gateway_rx);
            let (persistence_tx, _persistence_rx) =
                tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
            let (mut child_actor, _event_rx) =
                create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
            let child_handle = BlackboardHandle::new(Some(subagent_access(
                &root, "g1", "sub-real",
            )));
            child_actor.tool_context.blackboard = Some(child_handle.clone());
            let child_agent = test_agent_with_tools(vec![
                ToolConfig::for_tool::<BlackboardWriteTool>(),
                ToolConfig::for_tool::<BlackboardReadTool>(),
                ToolConfig::for_tool::<BlackboardListTool>(),
                ToolConfig::for_tool::<BlackboardSearchTool>(),
            ])
            .await;
            child_agent
                .tool_bridge()
                .update_resource(child_handle.clone())
                .await;
            *child_actor.agent.borrow_mut() = child_agent;
            child_actor.goal_enabled = true;
            let child_actor = std::sync::Arc::new(child_actor);

            // The real sync call that previously wiped the child's handle.
            child_actor.sync_blackboard_access();
            let kept = child_handle
                .get()
                .expect("subagent branch handle must survive sync_blackboard_access");
            assert_eq!(kept.branch_id(), "sub-real", "branch access preserved");
            assert!(!kept.is_main(), "still subagent role");

            // Per-turn defs projection must expose the blackboard tools while
            // the branch handle is active.
            let defs = child_actor.prepare_tool_definitions_inner().await;
            let names: Vec<&str> = defs.iter().map(|d| d.function.name.as_str()).collect();
            assert!(
                names.iter().any(|n| n.ends_with("blackboard_write")),
                "child defs must include blackboard_write: {names:?}"
            );

            // Drive the real tool path (ToolBridge::call) to write the branch.
            let bridge = child_actor.agent.borrow().tool_bridge().clone();
            let out = bridge
                .call(
                    "blackboard_write",
                    serde_json::json!({
                        "key": "child/finding",
                        "kind": "finding",
                        "status": "open",
                        "body": "written by child session",
                        "refs": []
                    }),
                    "call-child-1",
                )
                .await
                .expect("child blackboard_write through tool bridge");
            assert!(
                out.prompt_text.contains("child/finding")
                    && out.prompt_text.contains("sub-real"),
                "child tool result carries branch entry: {}",
                out.prompt_text
            );
            let branch_state = store.branch_state("sub-real").expect("branch state");
            assert_eq!(
                branch_state["child/finding"].body,
                "written by child session",
                "entry landed on the child branch"
            );

            // Parent merges through the real blackboard_merge tool path.
            let parent_handle = BlackboardHandle::new(Some(main_access(&root, "g1")));
            let parent_agent =
                test_agent_with_tools(vec![ToolConfig::for_tool::<BlackboardMergeTool>()]).await;
            parent_agent
                .tool_bridge()
                .update_resource(parent_handle.clone())
                .await;
            let out = parent_agent
                .tool_bridge()
                .call(
                    "blackboard_merge",
                    serde_json::json!({"branch": "sub-real"}),
                    "call-parent-merge",
                )
                .await
                .expect("parent blackboard_merge through tool bridge");
            assert!(
                out.prompt_text.contains("child/finding"),
                "merge tool result lists merged key: {}",
                out.prompt_text
            );
            let main_state = store.main_state().expect("main state");
            assert_eq!(
                main_state["child/finding"].body,
                "written by child session",
                "child write merged back into main through the real tool path"
            );
        })
        .await;
}
