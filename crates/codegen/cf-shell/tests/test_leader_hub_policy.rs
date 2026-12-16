#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use cf_shell::leader::ClientCapabilities;
use leader_hub::{
    HubClient, TestLeader, connect_raw, mobile_capabilities_none, raw_session_load, session_update,
    test_policy, wait_for_client_count,
};

fn mobile() -> ClientCapabilities {
    ClientCapabilities {
        terminal: false,
        fs_read: false,
        fs_write: false,
        yolo_mode: false,
        auto_mode: false,
        default_model: None,
        ..ClientCapabilities::default()
    }
}

#[tokio::test]
async fn hub_08_mobile_attachment_does_not_override_leader_owned_policy() {
    let mut leader = TestLeader::start().await;
    let mut policy_owner = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "policy-owner",
        ClientCapabilities {
            yolo_mode: true,
            auto_mode: true,
            default_model: Some("leader-owned-model".into()),
            terminal: true,
            fs_read: true,
            fs_write: true,
            ..ClientCapabilities::default()
        },
        &mut leader.agent,
    )
    .await;
    let session_id = "session-policy";
    policy_owner
        .session_new(&mut leader.agent, session_id)
        .await;
    let first_new = leader.agent.received();
    let first_new = first_new
        .iter()
        .rev()
        .find(|value| {
            value.get("method").and_then(serde_json::Value::as_str) == Some("session/new")
        })
        .expect("session/new reached agent");
    assert_eq!(first_new["params"]["_meta"]["yoloMode"], true);
    assert_eq!(first_new["params"]["_meta"]["autoMode"], true);
    assert_eq!(
        first_new["params"]["_meta"]["modelId"],
        "leader-owned-model"
    );
    assert_eq!(first_new["params"]["_meta"]["clientTerminal"], true);

    let mut mobile_client = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    mobile_client
        .session_load(&mut leader.agent, session_id)
        .await;
    let load = leader.agent.received();
    let load = load
        .iter()
        .rev()
        .find(|value| {
            value.get("method").and_then(serde_json::Value::as_str) == Some("session/load")
        })
        .expect("session/load reached agent");
    assert!(
        load["params"]
            .get("_meta")
            .is_none_or(|meta| meta.get("yoloMode").is_none())
    );
    assert!(
        load["params"]
            .get("_meta")
            .is_none_or(|meta| meta.get("autoMode").is_none())
    );
    assert!(
        load["params"]
            .get("_meta")
            .is_none_or(|meta| meta.get("modelId").is_none())
    );

    policy_owner
        .session_new(&mut leader.agent, "session-policy-second")
        .await;
    let second_new = leader.agent.received();
    let second_new = second_new
        .iter()
        .rev()
        .find(|value| {
            value.get("method").and_then(serde_json::Value::as_str) == Some("session/new")
        })
        .expect("second session/new reached agent");
    assert_eq!(second_new["params"]["_meta"]["yoloMode"], true);
    assert_eq!(second_new["params"]["_meta"]["autoMode"], true);
    assert_eq!(
        second_new["params"]["_meta"]["modelId"],
        "leader-owned-model"
    );

    policy_owner.cancel();
    mobile_client.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_08_mobile_registration_capabilities_are_independent_per_client() {
    let mut leader = TestLeader::start().await;
    let mut mobile_client = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    mobile_client
        .session_new(&mut leader.agent, "session-mobile-policy")
        .await;
    let request = leader.agent.received();
    let request = request
        .iter()
        .rev()
        .find(|value| {
            value.get("method").and_then(serde_json::Value::as_str) == Some("session/new")
        })
        .expect("session/new reached agent");
    let meta = &request["params"]["_meta"];
    assert_eq!(meta["clientTerminal"], false);
    assert_eq!(meta["clientFsRead"], false);
    assert_eq!(meta["clientFsWrite"], false);
    assert!(meta.get("yoloMode").is_none());
    assert!(meta.get("autoMode").is_none());
    assert!(meta.get("modelId").is_none());

    mobile_client.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_09_slow_client_is_evicted_without_loss_to_fast_client() {
    let mut leader = TestLeader::start().await;
    let mut fast = HubClient::connect_with_policy(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        test_policy(8192, 8192),
    )
    .await;
    fast.initialize(&mut leader.agent, true, mobile_capabilities_none())
        .await;
    let session_id = "session-backpressure";
    fast.session_new(&mut leader.agent, session_id).await;

    let (mut slow, _slow_id) =
        connect_raw(leader.socket_path.clone(), "qidi-mobile", mobile()).await;
    raw_session_load(&mut slow, &mut leader.agent, 1, session_id).await;
    wait_for_client_count(leader.client_count.clone(), 2).await;

    const UPDATES: u64 = 2048;
    let fast_task = tokio::spawn(async move {
        for seq in 1..=UPDATES {
            let update = fast.recv_method("session/update").await;
            assert_eq!(update["params"]["sessionId"], session_id);
            assert_eq!(update["params"]["update"]["seq"], seq);
        }
        fast
    });

    for seq in 1..=UPDATES {
        leader
            .agent
            .send(session_update(session_id, &"x".repeat(2048), seq));
        if seq % 128 == 0 {
            tokio::task::yield_now().await;
        }
    }
    let fast = tokio::time::timeout(std::time::Duration::from_secs(10), fast_task)
        .await
        .expect("fast client timed out")
        .expect("fast client task panicked");
    wait_for_client_count(leader.client_count.clone(), 1).await;
    leader.agent.assert_quiet().await;

    fast.cancel();
    drop(slow);
    leader.shutdown().await;
}
