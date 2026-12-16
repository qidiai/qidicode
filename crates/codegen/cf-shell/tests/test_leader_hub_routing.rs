#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use cf_shell::leader::ClientCapabilities;
use leader_hub::{HubClient, TestLeader, interaction_request, session_update};

fn terminal_capable() -> ClientCapabilities {
    ClientCapabilities {
        terminal: true,
        ..ClientCapabilities::default()
    }
}

fn mobile_capabilities() -> ClientCapabilities {
    ClientCapabilities {
        terminal: false,
        fs_read: false,
        fs_write: false,
        ..ClientCapabilities::default()
    }
}

async fn two_subscribers() -> (TestLeader, HubClient, HubClient, String) {
    let mut leader = TestLeader::start().await;
    let mut first = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "routing-driver",
        terminal_capable(),
        &mut leader.agent,
    )
    .await;
    let mut second = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile_capabilities(),
        &mut leader.agent,
    )
    .await;
    let session_id = "session-shared";
    first.session_new(&mut leader.agent, session_id).await;
    second.session_load(&mut leader.agent, session_id).await;
    (leader, first, second, session_id.to_string())
}

#[tokio::test]
async fn hub_01_broadcast_is_scoped_to_session_subscribers() {
    let (mut leader, mut first, mut second, shared) = two_subscribers().await;
    let isolated = "session-isolated";
    second.session_new(&mut leader.agent, isolated).await;

    leader.agent.send(session_update(&shared, "shared-only", 1));
    let first_update = first.recv_method("session/update").await;
    let second_update = second.recv_method("session/update").await;
    assert_eq!(first_update["params"]["sessionId"], shared);
    assert_eq!(second_update["params"]["sessionId"], shared);
    assert_eq!(first_update, second_update);

    leader
        .agent
        .send(session_update(isolated, "isolated-only", 2));
    second.recv_method("session/update").await;
    first.assert_quiet().await;

    first.cancel();
    second.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_01_driver_only_reverse_request_never_reaches_subscriber() {
    let (leader, mut driver, mut subscriber, session_id) = two_subscribers().await;
    leader.agent.send(interaction_request(
        "terminal/create",
        &session_id,
        "terminal-1",
        "agent-terminal-1",
    ));

    let request = driver.recv_method("terminal/create").await;
    assert_eq!(request["id"], "agent-terminal-1");
    subscriber.assert_quiet().await;

    driver.cancel();
    subscriber.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_01_duplicate_client_request_ids_are_namespaced_and_restored() {
    let mut leader = TestLeader::start().await;
    let mut first = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile_capabilities(),
        &mut leader.agent,
    )
    .await;
    let mut second = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile_capabilities(),
        &mut leader.agent,
    )
    .await;

    first
        .send_value(serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "test/first", "params": {}
        }))
        .await;
    second
        .send_value(serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "test/second", "params": {}
        }))
        .await;

    let first_request = leader.agent.recv_method("test/first").await;
    let second_request = leader.agent.recv_method("test/second").await;
    let first_namespaced = first_request["id"].as_str().expect("namespaced id");
    let second_namespaced = second_request["id"].as_str().expect("namespaced id");
    assert_ne!(first_namespaced, second_namespaced);

    leader
        .agent
        .respond_result(&second_request, serde_json::json!({ "owner": "second" }));
    leader
        .agent
        .respond_result(&first_request, serde_json::json!({ "owner": "first" }));

    assert_eq!(first.recv_response(1).await["result"]["owner"], "first");
    assert_eq!(second.recv_response(1).await["result"]["owner"], "second");

    first.cancel();
    second.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_01_non_interaction_reverse_request_is_driver_only() {
    let (leader, mut driver, mut subscriber, session_id) = two_subscribers().await;
    leader.agent.send(serde_json::json!({
        "jsonrpc": "2.0",
        "id": "agent-fs-1",
        "method": "fs/read_text_file",
        "params": { "sessionId": session_id, "path": "/tmp/i2-hermetic/file.txt" }
    }));

    driver.recv_method("fs/read_text_file").await;
    subscriber.assert_quiet().await;

    driver.cancel();
    subscriber.cancel();
    leader.shutdown().await;
}
