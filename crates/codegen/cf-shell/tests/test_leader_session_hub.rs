#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cf_shell::leader::protocol::{ClientMessage, ServerMessage, read_message, write_message};
use cf_shell::leader::{
    BoundedLeaderClient, ClientCapabilities, ClientId, ClientMode, InitializeCoordinator,
    InitializeRoute, LeaderClient, LeaderClientPolicy, ServerHandle, SessionHub, listener_is_ready,
    spawn_leader_server,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::timeout;

const TIMEOUT: Duration = Duration::from_secs(3);

struct TestLeader {
    _temp: TempDir,
    socket_path: PathBuf,
    handle: ServerHandle,
}

impl Drop for TestLeader {
    fn drop(&mut self) {
        self.handle.cancel.cancel();
    }
}

impl TestLeader {
    async fn start() -> Self {
        let temp = TempDir::new().unwrap();
        let socket_path = temp.path().join("leader.sock");
        let handle = spawn_leader_server(socket_path.clone()).await.unwrap();
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while !listener_is_ready(&socket_path) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "leader socket not ready"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Self {
            _temp: temp,
            socket_path,
            handle,
        }
    }

    async fn next_agent(&mut self) -> Value {
        let payload = timeout(TIMEOUT, self.handle.acp_rx.recv())
            .await
            .expect("timed out waiting for agent input")
            .expect("agent input closed");
        serde_json::from_str(&payload).expect("agent input must be JSON")
    }

    async fn assert_agent_quiet(&mut self) {
        match timeout(Duration::from_millis(80), self.handle.acp_rx.recv()).await {
            Err(_) => {}
            Ok(Some(payload)) => panic!("unexpected agent input: {payload}"),
            Ok(None) => panic!("agent input closed unexpectedly"),
        }
    }
}

async fn connect(socket_path: PathBuf, client_type: &str) -> BoundedLeaderClient {
    LeaderClient::connect_bounded(
        socket_path,
        client_type,
        ClientMode::Stdio,
        ClientCapabilities::default(),
        LeaderClientPolicy {
            inbound_capacity: 256,
            outbound_capacity: 256,
            write_timeout: Duration::from_secs(2),
        },
    )
    .await
    .expect("bounded leader connect")
}

async fn recv(client: &mut BoundedLeaderClient) -> Value {
    let payload = timeout(TIMEOUT, client.recv())
        .await
        .expect("timed out waiting for client input")
        .expect("client disconnected");
    serde_json::from_str(&payload).expect("client input must be JSON")
}

async fn send(client: &BoundedLeaderClient, value: Value) {
    client
        .send(value.to_string())
        .await
        .expect("bounded client send");
}

#[test]
fn session_hub_elects_lowest_capable_driver_and_detach_is_idempotent() {
    let mut hub = SessionHub::default();
    hub.register_client(ClientId(10), false);
    hub.register_client(ClientId(20), true);
    hub.register_client(ClientId(30), true);
    for id in [10, 20, 30] {
        hub.subscribe(ClientId(id), "session");
    }
    assert_eq!(hub.driver("session"), Some(ClientId(20)));

    hub.register_client(ClientId(15), true);
    hub.subscribe(ClientId(15), "session");
    assert_eq!(
        hub.driver("session"),
        Some(ClientId(20)),
        "a capable existing driver is retained"
    );

    let transferred = hub.detach(ClientId(20), "session");
    assert_eq!(transferred.evicted_sessions, Vec::<String>::new());
    assert_eq!(hub.driver("session"), Some(ClientId(15)));
    assert_eq!(
        hub.detach(ClientId(15), "session").evicted_sessions.len(),
        0
    );
    assert_eq!(hub.driver("session"), Some(ClientId(30)));
    assert_eq!(
        hub.detach(ClientId(30), "session").evicted_sessions.len(),
        0
    );
    assert_eq!(hub.driver("session"), None);

    let evicted = hub.detach(ClientId(10), "session");
    assert_eq!(evicted.evicted_sessions, vec!["session".to_string()]);
    assert!(
        hub.detach(ClientId(10), "session")
            .evicted_sessions
            .is_empty(),
        "duplicate detach must not evict twice"
    );
}

#[test]
fn rejected_interaction_drops_pending_and_tombstones_response_until_close() {
    let mut hub = SessionHub::default();
    let request_id = json!("agent-ask");
    let payload: Arc<str> = Arc::from(
        r#"{"jsonrpc":"2.0","id":"agent-ask","method":"x.ai/ask_user_question","params":{"sessionId":"session-filter","toolCallId":"tool-ask","questions":[]}}"#,
    );
    hub.cache_interaction_with_id("session-filter", "tool-ask", Some(&request_id), payload);
    assert_eq!(hub.pending_interactions("session-filter").len(), 1);

    hub.reject_interaction_with_id("session-filter", "tool-ask", Some(&request_id));
    assert!(hub.pending_interactions("session-filter").is_empty());
    assert!(hub.has_interaction_response(&request_id));
    assert!(
        !hub.claim_interaction_response(&request_id),
        "rejected interaction responses must already be marked handled"
    );

    hub.close_session("session-filter");
    assert!(!hub.has_interaction_response(&request_id));
}

#[test]
fn initialize_coordinator_caches_only_success_and_patches_each_client() {
    let mut coordinator = InitializeCoordinator::default();
    assert_eq!(
        coordinator.route(ClientId(1), json!(11), "1|11", Some("model-a".into()), true,),
        InitializeRoute::Forward
    );
    assert_eq!(
        coordinator.route(
            ClientId(2),
            json!(12),
            "2|12",
            Some("model-b".into()),
            false,
        ),
        InitializeRoute::Wait
    );

    let mut failure = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "error": { "code": -32000, "message": "try again" }
    });
    let failed = coordinator.complete(&mut failure, "1|11").unwrap();
    assert_eq!(failed.len(), 2);
    assert!(!coordinator.has_cached_success());

    assert_eq!(
        coordinator.route(
            ClientId(3),
            json!(13),
            "3|13",
            Some("model-c".into()),
            false,
        ),
        InitializeRoute::Forward
    );
    let mut success = json!({
        "jsonrpc": "2.0",
        "id": 13,
        "result": {
            "authMethods": [],
            "meta": { "mcpApps": true, "modelState": { "currentModelId": "global" } }
        }
    });
    let succeeded = coordinator.complete(&mut success, "3|13").unwrap();
    assert_eq!(succeeded.len(), 1);
    assert!(coordinator.has_cached_success());

    let InitializeRoute::Replay(replay) = coordinator.route(
        ClientId(4),
        json!(14),
        "4|14",
        Some("model-d".into()),
        false,
    ) else {
        panic!("expected cached replay");
    };
    let replay: Value = serde_json::from_str(&replay).unwrap();
    assert_eq!(replay["id"], 14);
    assert_eq!(
        replay["result"]["meta"]["modelState"]["currentModelId"],
        "model-d"
    );
    assert_eq!(replay["result"]["meta"]["mcpApps"], false);
}

#[tokio::test]
async fn session_hub_v1_is_advertised_to_bounded_clients() {
    let leader = TestLeader::start().await;
    let client = connect(leader.socket_path.clone(), "qidi-mobile").await;
    assert!(client.registration().supports_session_hub());
    client.cancel();
}

#[tokio::test]
async fn initialize_retry_after_error_still_injects_client_identifier() {
    let mut leader = TestLeader::start().await;
    let mut client = connect(leader.socket_path.clone(), "qidi-mobile-retry").await;

    send(
        &client,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "_meta": { "mcpApps": false }
            }
        }),
    )
    .await;
    let first = leader.next_agent().await;
    assert_eq!(first["method"], "initialize");
    assert_eq!(
        first["params"]["_meta"]["clientIdentifier"],
        "qidi-mobile-retry"
    );
    leader
        .handle
        .response_tx
        .send(
            json!({
                "jsonrpc": "2.0",
                "id": first["id"],
                "error": { "code": -32000, "message": "temporary initialize failure" }
            })
            .to_string(),
        )
        .unwrap();
    let failure = recv(&mut client).await;
    assert_eq!(failure["id"], 1);
    assert_eq!(failure["error"]["code"], -32000);

    send(
        &client,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "_meta": { "mcpApps": false }
            }
        }),
    )
    .await;
    let retry = leader.next_agent().await;
    assert_eq!(retry["method"], "initialize");
    assert_eq!(
        retry["params"]["_meta"]["clientIdentifier"], "qidi-mobile-retry",
        "failed initialize must not suppress identity injection on retry"
    );
    leader
        .handle
        .response_tx
        .send(
            json!({
                "jsonrpc": "2.0",
                "id": retry["id"],
                "result": { "protocolVersion": 1, "authMethods": [], "meta": { "mcpApps": false } }
            })
            .to_string(),
        )
        .unwrap();
    let success = recv(&mut client).await;
    assert_eq!(success["id"], 2);
    assert!(success.get("result").is_some());
    leader.assert_agent_quiet().await;

    client.cancel();
}

#[tokio::test]
async fn mobile_filter_rejects_requests_and_unsupported_interaction_does_not_hang() {
    let mut leader = TestLeader::start().await;
    let mut mobile = connect(leader.socket_path.clone(), "qidi-mobile").await;
    send(
        &mobile,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "_meta": {
                    "mcpApps": false,
                    "qidiMobile": {
                        "capabilities": {
                            "planMode": false,
                            "askUserQuestion": false,
                            "interject": false,
                            "modelSwitch": true,
                            "sessionList": true
                        }
                    }
                }
            }
        }),
    )
    .await;
    let init = leader.next_agent().await;
    leader
        .handle
        .response_tx
        .send(
            json!({
                "jsonrpc": "2.0",
                "id": init["id"],
                "result": { "protocolVersion": 1, "authMethods": [], "meta": { "mcpApps": true } }
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(recv(&mut mobile).await["id"], 1);

    send(
        &mobile,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "session/new",
            "params": { "cwd": "/tmp", "mcpServers": [] }
        }),
    )
    .await;
    let new_session = leader.next_agent().await;
    leader
        .handle
        .response_tx
        .send(
            json!({
                "jsonrpc": "2.0",
                "id": new_session["id"],
                "result": { "sessionId": "session-filter" }
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(recv(&mut mobile).await["id"], 2);

    send(
        &mobile,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "x.ai/ask_user_question",
            "params": { "sessionId": "session-filter", "questions": [] }
        }),
    )
    .await;
    let rejected = recv(&mut mobile).await;
    assert_eq!(rejected["id"], 3);
    assert_eq!(rejected["error"]["code"], -32601);
    leader.assert_agent_quiet().await;

    send(
        &mobile,
        json!({
            "jsonrpc": "2.0",
            "method": "x.ai/session/interjection",
            "params": { "sessionId": "session-filter" }
        }),
    )
    .await;
    leader.assert_agent_quiet().await;

    leader
        .handle
        .response_tx
        .send(
            json!({
                "jsonrpc": "2.0",
                "id": "agent-ask",
                "method": "x.ai/ask_user_question",
                "params": {
                    "sessionId": "session-filter",
                    "toolCallId": "tool-ask",
                    "questions": []
                }
            })
            .to_string(),
        )
        .unwrap();
    let method_not_found = leader.next_agent().await;
    assert_eq!(method_not_found["id"], "agent-ask");
    assert_eq!(method_not_found["error"]["code"], -32601);
    assert!(
        timeout(Duration::from_millis(80), mobile.recv())
            .await
            .is_err(),
        "unsupported interaction must not reach the mobile subscriber"
    );

    let mut desktop = connect(leader.socket_path.clone(), "grok-tui").await;
    send(
        &desktop,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "session/load",
            "params": { "sessionId": "session-filter", "cwd": "/tmp", "mcpServers": [] }
        }),
    )
    .await;
    let load = leader.next_agent().await;
    assert_eq!(load["method"], "session/load");
    leader
        .handle
        .response_tx
        .send(
            json!({
                "jsonrpc": "2.0",
                "id": load["id"],
                "result": {}
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(recv(&mut desktop).await["id"], 4);
    assert!(
        timeout(Duration::from_millis(80), desktop.recv())
            .await
            .is_err(),
        "rejected interaction must not replay to a later capable client"
    );

    send(
        &desktop,
        json!({
            "jsonrpc": "2.0",
            "id": "agent-ask",
            "result": { "answers": [] }
        }),
    )
    .await;
    leader.assert_agent_quiet().await;

    desktop.cancel();
    mobile.cancel();
}

#[tokio::test]
async fn detach_evicts_once_and_terminal_close_is_driver_only() {
    let mut leader = TestLeader::start().await;
    let mut first = connect(leader.socket_path.clone(), "first").await;
    let mut second = connect(leader.socket_path.clone(), "second").await;

    for (client, id, session_id) in [
        (&first, 1_u64, "session-close"),
        (&second, 2_u64, "session-close"),
    ] {
        send(
            client,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "session/load",
                "params": { "sessionId": session_id, "cwd": "/tmp", "mcpServers": [] }
            }),
        )
        .await;
        let request = leader.next_agent().await;
        leader
            .handle
            .response_tx
            .send(
                json!({
                    "jsonrpc": "2.0",
                    "id": request["id"],
                    "result": {}
                })
                .to_string(),
            )
            .unwrap();
    }
    assert_eq!(recv(&mut first).await["id"], 1);
    assert_eq!(recv(&mut second).await["id"], 2);

    send(
        &second,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "x.ai/session/close",
            "params": { "sessionId": "session-close" }
        }),
    )
    .await;
    let denied = recv(&mut second).await;
    assert_eq!(denied["error"]["code"], -32601);
    leader.assert_agent_quiet().await;

    send(
        &first,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "x.ai/session/detach",
            "params": { "sessionId": "session-close" }
        }),
    )
    .await;
    assert_eq!(recv(&mut first).await["result"]["success"], true);
    leader.assert_agent_quiet().await;

    send(
        &second,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "x.ai/session/close",
            "params": { "sessionId": "session-close" }
        }),
    )
    .await;
    let close = leader.next_agent().await;
    assert_eq!(close["method"], "x.ai/session/close");
    leader
        .handle
        .response_tx
        .send(
            json!({
                "jsonrpc": "2.0",
                "id": close["id"],
                "result": {}
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(recv(&mut second).await["id"], 5);

    first.cancel();
    second.cancel();
}

#[tokio::test]
async fn raw_registration_advertises_session_hub_capability() {
    let leader = TestLeader::start().await;
    let stream = tokio::net::UnixStream::connect(&leader.socket_path)
        .await
        .unwrap();
    let (mut reader, mut writer) = tokio::io::split(stream);
    write_message(
        &mut writer,
        &ClientMessage::Register {
            client_type: "raw".into(),
            mode: ClientMode::Stdio,
            capabilities: ClientCapabilities::default(),
        },
    )
    .await
    .unwrap();
    let registered: ServerMessage = read_message(&mut reader).await.unwrap();
    assert!(matches!(
        registered,
        ServerMessage::Registered {
            leader_capabilities: Some(capabilities),
            ..
        } if capabilities.session_hub_v1
    ));
}
