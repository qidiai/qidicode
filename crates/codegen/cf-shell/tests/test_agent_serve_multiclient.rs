#![cfg(unix)]

#[path = "common/agent_serve.rs"]
mod agent_serve;

use std::time::Duration;

use cf_shell::leader::{LeaderLock, protocol::LEADER_PROTOCOL_VERSION};
use cf_test_support::env::EnvGuard;
use serde_json::json;
use tempfile::TempDir;

use agent_serve::{
    AgentServeHarness, TEST_SECRET, TestLeader, WsClient, session_update, wait_for_client_count,
};

#[tokio::test]
#[serial_test::serial]
async fn ws_01_two_real_ws_clients_share_session_with_distinct_leader_ids() {
    let mut harness = AgentServeHarness::start(64, Duration::from_secs(1)).await;
    let mut first =
        WsClient::connect_initialized(&harness.ws_url, TEST_SECRET, &mut harness.leader.agent)
            .await;
    let mut second =
        WsClient::connect_initialized(&harness.ws_url, TEST_SECRET, &mut harness.leader.agent)
            .await;
    wait_for_client_count(harness.leader.client_count.clone(), 3).await;
    let session_id = "session-ws-shared";
    first
        .session_new(&mut harness.leader.agent, session_id)
        .await;
    second
        .session_load(&mut harness.leader.agent, session_id)
        .await;

    harness
        .leader
        .agent
        .send(session_update(session_id, "shared-over-ws", 1));
    let first_update = first.recv_method("session/update").await;
    let second_update = second.recv_method("session/update").await;
    assert_eq!(first_update, second_update);

    first
        .send_value(json!({ "jsonrpc": "2.0", "id": 1, "method": "test/ws-first", "params": {} }))
        .await;
    second
        .send_value(json!({ "jsonrpc": "2.0", "id": 1, "method": "test/ws-second", "params": {} }))
        .await;
    let first_request = harness.leader.agent.recv_method("test/ws-first").await;
    let second_request = harness.leader.agent.recv_method("test/ws-second").await;
    assert_ne!(first_request["id"], second_request["id"]);
    assert_eq!(
        harness
            .leader
            .agent
            .received()
            .iter()
            .filter(|value| {
                value.get("method").and_then(serde_json::Value::as_str) == Some("initialize")
            })
            .count(),
        1
    );
    assert_eq!(LEADER_PROTOCOL_VERSION, 1);

    harness.shutdown().await;
}

#[tokio::test]
#[serial_test::serial]
async fn ws_02_leader_disconnect_closes_ws_client() {
    let mut harness = AgentServeHarness::start(64, Duration::from_secs(1)).await;
    let mut client =
        WsClient::connect_initialized(&harness.ws_url, TEST_SECRET, &mut harness.leader.agent)
            .await;

    harness.leader.request_shutdown();
    client.wait_closed().await;
    harness.shutdown().await;
}

#[tokio::test]
#[serial_test::serial]
async fn ws_03_attach_does_not_change_leader_lock_or_pid() {
    let temp = TempDir::new().expect("attach temp dir");
    let socket_path = temp.path().join("leader.sock");
    let _home = EnvGuard::set("QIDI_HOME", temp.path());
    let _socket = EnvGuard::set("QIDI_LEADER_SOCKET", &socket_path);

    let mut leader_lock = LeaderLock::new("ws://i2-attach.invalid");
    assert!(leader_lock.try_acquire().expect("acquire test leader lock"));
    leader_lock.write_pid().expect("write test leader pid");
    let lock_path = leader_lock.lock_path().clone();
    let mut sidecar = lock_path.as_os_str().to_os_string();
    sidecar.push(".pid");
    let sidecar = std::path::PathBuf::from(sidecar);
    std::fs::write(&sidecar, "424242\n").expect("write sentinel pid");

    let leader = TestLeader::start_at(socket_path).await;
    let harness = AgentServeHarness::start_with_leader(leader, 64, Duration::from_secs(1)).await;
    assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), "424242\n");
    assert!(leader_lock.is_held());
    let mut contender = LeaderLock::new("ws://i2-attach.invalid");
    assert!(!contender.try_acquire().expect("probe leader lock"));

    harness.shutdown().await;
    assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), "424242\n");
    assert!(leader_lock.is_held());
}
