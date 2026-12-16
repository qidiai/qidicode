#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use cf_shell::leader::ClientCapabilities;
use leader_hub::{
    HubClient, TestLeader, interaction_request, interaction_resolved, session_update,
};

fn mobile() -> ClientCapabilities {
    ClientCapabilities {
        terminal: false,
        fs_read: false,
        fs_write: false,
        ..ClientCapabilities::default()
    }
}

async fn shared_session() -> (TestLeader, HubClient, HubClient, String) {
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
    let session_id = "session-interactions";
    first.session_new(&mut leader.agent, session_id).await;
    second.session_load(&mut leader.agent, session_id).await;
    (leader, first, second, session_id.to_string())
}

#[tokio::test]
async fn hub_02_permission_ask_and_plan_accept_any_client_first_answer_wins() {
    let (mut leader, mut first, mut second, session_id) = shared_session().await;

    for (method, tool_call_id, result) in [
        (
            "session/request_permission",
            "permission-1",
            serde_json::json!({ "outcome": { "outcome": "selected", "optionId": "allow-once" } }),
        ),
        (
            "x.ai/ask_user_question",
            "ask-1",
            serde_json::json!({ "answers": { "q1": ["a1"] } }),
        ),
        (
            "x.ai/exit_plan_mode",
            "plan-1",
            serde_json::json!({ "outcome": { "outcome": "selected", "optionId": "execute" } }),
        ),
    ] {
        let agent_request = interaction_request(method, &session_id, tool_call_id, tool_call_id);
        leader.agent.send(agent_request.clone());
        let first_copy = first.recv_method(method).await;
        let second_copy = second.recv_method(method).await;
        assert_eq!(first_copy["id"], tool_call_id);
        assert_eq!(second_copy, first_copy);

        let (responder, late_responder) = if method == "session/request_permission" {
            (&mut second, &mut first)
        } else {
            (&mut first, &mut second)
        };
        responder
            .send_value(serde_json::json!({
                "jsonrpc": "2.0",
                "id": first_copy["id"].clone(),
                "result": result
            }))
            .await;
        late_responder
            .send_value(serde_json::json!({
                "jsonrpc": "2.0",
                "id": first_copy["id"].clone(),
                "result": { "late": true }
            }))
            .await;
        let forwarded = leader.agent.recv().await;
        assert_eq!(forwarded["id"], tool_call_id);
        assert!(forwarded.get("result").is_some());
        leader.agent.assert_quiet().await;
    }

    first.cancel();
    second.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_03_late_joiner_replays_pending_interaction_after_live_buffer() {
    let mut leader = TestLeader::start().await;
    let mut first = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let session_id = "session-replay";
    first.session_new(&mut leader.agent, session_id).await;

    let pending = interaction_request(
        "session/request_permission",
        &session_id,
        "pending-permission",
        "agent-pending-permission",
    );
    leader.agent.send(pending.clone());
    first.recv_method("session/request_permission").await;

    let mut late = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let load_id = late
        .send_request(
            "session/load",
            serde_json::json!({
                "sessionId": session_id,
                "cwd": "/tmp/i2-hermetic",
                "mcpServers": []
            }),
        )
        .await;
    let load_request = leader.agent.recv_method("session/load").await;

    leader.agent.send(session_update(&session_id, "live-1", 10));
    leader.agent.send(session_update(&session_id, "live-2", 11));
    first.recv_method("session/update").await;
    first.recv_method("session/update").await;

    leader
        .agent
        .respond_result(&load_request, serde_json::json!({}));
    late.recv_response(load_id).await;
    let live_1 = late.recv_method("session/update").await;
    let live_2 = late.recv_method("session/update").await;
    assert_eq!(live_1["params"]["update"]["content"]["text"], "live-1");
    assert_eq!(live_2["params"]["update"]["content"]["text"], "live-2");
    let replayed = late.recv_method("session/request_permission").await;
    assert_eq!(replayed["id"], pending["id"]);
    assert_eq!(
        replayed["params"]["toolCall"]["toolCallId"],
        "pending-permission"
    );

    first.cancel();
    late.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_04_interaction_resolved_evicts_only_matching_request_and_is_idempotent() {
    let (mut leader, mut first, _second, session_id) = shared_session().await;
    leader.agent.send(interaction_request(
        "session/request_permission",
        &session_id,
        "keep-me",
        "agent-keep",
    ));
    leader.agent.send(interaction_request(
        "x.ai/ask_user_question",
        &session_id,
        "drop-me",
        "agent-drop",
    ));
    first.recv_method("session/request_permission").await;
    first.recv_method("x.ai/ask_user_question").await;

    leader
        .agent
        .send(interaction_resolved(&session_id, "drop-me"));
    leader
        .agent
        .send(interaction_resolved(&session_id, "drop-me"));
    first.recv_method("x.ai/session_notification").await;
    first.recv_method("x.ai/session_notification").await;

    let mut late = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    late.session_load(&mut leader.agent, &session_id).await;
    let replayed = late.recv_method("session/request_permission").await;
    assert_eq!(replayed["params"]["toolCall"]["toolCallId"], "keep-me");
    late.assert_quiet().await;

    first.cancel();
    late.cancel();
    leader.shutdown().await;
}
