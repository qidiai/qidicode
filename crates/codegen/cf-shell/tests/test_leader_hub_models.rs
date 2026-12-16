#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use agent_client_protocol::SessionId;
use cf_shell::extensions::notification::{SessionNotification, SessionUpdate};
use cf_shell::leader::ClientCapabilities;
use leader_hub::{HubClient, TestLeader};
use serde_json::{Value, json};

fn mobile() -> ClientCapabilities {
    ClientCapabilities {
        terminal: false,
        fs_read: false,
        fs_write: false,
        ..ClientCapabilities::default()
    }
}

async fn three_session_subscribers() -> (TestLeader, HubClient, HubClient, HubClient, String) {
    let mut leader = TestLeader::start().await;
    let mut first = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let mut second = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let mut isolated = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;

    let shared_session = "session-shared-model";
    first.session_new(&mut leader.agent, shared_session).await;
    second.session_load(&mut leader.agent, shared_session).await;
    isolated
        .session_new(&mut leader.agent, "session-isolated-model")
        .await;

    (leader, first, second, isolated, shared_session.to_string())
}

fn model_changed(session_id: &str, model_id: &str, reasoning_effort: Option<&str>) -> Value {
    let notification = SessionNotification {
        session_id: SessionId::new(session_id),
        update: SessionUpdate::ModelChanged {
            model_id: model_id.to_string(),
            reasoning_effort: reasoning_effort.map(str::to_string),
        },
        meta: None,
    };
    serde_json::to_value(notification).expect("serialize ModelChanged notification")
}

fn assert_model_changed(message: &Value, session_id: &str, model_id: &str, effort: &str) {
    assert_eq!(message["method"], "x.ai/session_notification");
    assert_eq!(message["params"]["sessionId"], session_id);
    assert_eq!(
        message["params"]["update"]["sessionUpdate"],
        "model_changed"
    );
    assert_eq!(message["params"]["update"]["model_id"], model_id);
    assert_eq!(message["params"]["update"]["reasoning_effort"], effort);
}

#[tokio::test]
async fn model_change_broadcasts_reasoning_effort_to_shared_session_subscribers_only() {
    let (mut leader, mut first, mut second, mut isolated, shared_session) =
        three_session_subscribers().await;
    let request_id = first
        .send_request(
            "session/set_model",
            json!({
                "sessionId": shared_session,
                "modelId": "grok-4",
                "_meta": { "reasoningEffort": "high" }
            }),
        )
        .await;

    let forwarded = leader.agent.recv_method("session/set_model").await;
    assert_eq!(forwarded["params"]["sessionId"], shared_session);
    assert_eq!(forwarded["params"]["modelId"], "grok-4");
    assert_eq!(forwarded["params"]["_meta"]["reasoningEffort"], "high");

    let notification = model_changed(&shared_session, "grok-4", Some("high"));
    leader.agent.send(json!({
        "jsonrpc": "2.0",
        "method": "x.ai/session_notification",
        "params": notification
    }));
    leader
        .agent
        .respond_result(&forwarded, json!({ "meta": { "model": "grok-4" } }));

    let first_notification = first.recv_method("x.ai/session_notification").await;
    let second_notification = second.recv_method("x.ai/session_notification").await;
    assert_model_changed(&first_notification, &shared_session, "grok-4", "high");
    assert_eq!(first_notification, second_notification);
    assert!(
        first_notification["params"]["update"]
            .get("reasoningEffort")
            .is_none()
    );
    assert!(
        second_notification["params"]["update"]
            .get("reasoningEffort")
            .is_none()
    );
    assert_eq!(first.recv_response(request_id).await["id"], request_id);

    isolated.assert_quiet().await;
    second.assert_quiet().await;
    first.assert_quiet().await;
    leader.agent.assert_quiet().await;

    first.cancel();
    second.cancel();
    isolated.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn failed_model_change_does_not_broadcast_model_changed() {
    let (mut leader, mut first, mut second, mut isolated, shared_session) =
        three_session_subscribers().await;
    let request_id = first
        .send_request(
            "session/set_model",
            json!({
                "sessionId": shared_session,
                "modelId": "not-an-allowed-model",
                "_meta": { "reasoningEffort": "high" }
            }),
        )
        .await;

    let forwarded = leader.agent.recv_method("session/set_model").await;
    assert_eq!(forwarded["params"]["sessionId"], shared_session);
    assert_eq!(forwarded["params"]["modelId"], "not-an-allowed-model");
    assert_eq!(forwarded["params"]["_meta"]["reasoningEffort"], "high");
    leader
        .agent
        .respond_error(&forwarded, -32602, "model is not allowed");

    let response = first.recv_response(request_id).await;
    assert_eq!(response["id"], request_id);
    assert_eq!(response["error"]["code"], -32602);
    assert_eq!(response["error"]["message"], "model is not allowed");
    assert!(response.get("result").is_none());

    first.assert_quiet().await;
    second.assert_quiet().await;
    isolated.assert_quiet().await;
    leader.agent.assert_quiet().await;

    first.cancel();
    second.cancel();
    isolated.cancel();
    leader.shutdown().await;
}
