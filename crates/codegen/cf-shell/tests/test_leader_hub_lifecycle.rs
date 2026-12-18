#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use std::time::Duration;

use cf_shell::leader::ClientCapabilities;
use leader_hub::{
    HubClient, TestLeader, fixture, interaction_request, mobile_capabilities_all, session_update,
    wait_for_client_count,
};

fn mobile() -> ClientCapabilities {
    ClientCapabilities {
        terminal: false,
        fs_read: false,
        fs_write: false,
        ..ClientCapabilities::default()
    }
}

fn terminal_capable() -> ClientCapabilities {
    ClientCapabilities {
        terminal: true,
        ..ClientCapabilities::default()
    }
}

#[tokio::test]
async fn hub_05_driver_transfer_selects_lowest_capable_client_id() {
    let mut leader = TestLeader::start().await;
    let mut old_driver = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "transfer-old",
        terminal_capable(),
        &mut leader.agent,
    )
    .await;
    let mut capable_low = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "transfer-capable-low",
        terminal_capable(),
        &mut leader.agent,
    )
    .await;
    let mut capable_high = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "transfer-capable-high",
        terminal_capable(),
        &mut leader.agent,
    )
    .await;
    let mut incapable = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let session_id = "session-transfer";
    old_driver.session_new(&mut leader.agent, session_id).await;
    capable_low
        .session_load(&mut leader.agent, session_id)
        .await;
    capable_high
        .session_load(&mut leader.agent, session_id)
        .await;
    incapable.session_load(&mut leader.agent, session_id).await;
    assert!(capable_low.client_id() < capable_high.client_id());

    old_driver.cancel();
    wait_for_client_count(leader.client_count.clone(), 3).await;
    leader.agent.send(interaction_request(
        "terminal/create",
        &session_id,
        "terminal-transfer",
        "agent-terminal-transfer",
    ));
    capable_low.recv_method("terminal/create").await;
    capable_high.assert_quiet().await;
    incapable.assert_quiet().await;

    capable_low.cancel();
    capable_high.cancel();
    wait_for_client_count(leader.client_count.clone(), 1).await;
    leader.agent.send(interaction_request(
        "terminal/create",
        &session_id,
        "terminal-no-driver",
        "agent-terminal-no-driver",
    ));
    let method_not_found = leader.agent.recv().await;
    assert_eq!(method_not_found["id"], "agent-terminal-no-driver");
    assert_eq!(method_not_found["error"]["code"], -32601);
    incapable.assert_quiet().await;

    incapable.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_06_initialize_is_global_once_auth_and_per_client_patches_are_stable() {
    let mut leader = TestLeader::start().await;
    let mut first = HubClient::connect(
        leader.socket_path.clone(),
        "init-first",
        ClientCapabilities {
            default_model: Some("model-first".into()),
            ..ClientCapabilities::default()
        },
    )
    .await;
    let mut second = HubClient::connect(
        leader.socket_path.clone(),
        "init-second",
        ClientCapabilities {
            default_model: Some("model-second".into()),
            ..ClientCapabilities::default()
        },
    )
    .await;
    let mut third = HubClient::connect(
        leader.socket_path.clone(),
        "init-third",
        ClientCapabilities {
            default_model: Some("model-third".into()),
            ..ClientCapabilities::default()
        },
    )
    .await;

    for (client, id, mcp_apps) in [
        (&mut first, 101_u64, true),
        (&mut second, 102_u64, false),
        (&mut third, 103_u64, true),
    ] {
        let mut request = fixture("initialize_request.json");
        request["id"] = serde_json::json!(id);
        request["params"]["_meta"]["clientIdentifier"] = serde_json::json!(client.client_type);
        request["params"]["_meta"]["mcpApps"] = serde_json::json!(mcp_apps);
        request["params"]["_meta"]["qidiMobile"]["capabilities"] = mobile_capabilities_all();
        client.send_value(request).await;
    }

    let forwarded = leader.agent.recv_method("initialize").await;
    assert!(forwarded["params"]["_meta"]["clientIdentifier"].is_string());
    leader.agent.assert_quiet().await;
    leader.agent.respond_result(
        &forwarded,
        fixture("initialize_response.json")["result"].clone(),
    );

    let first_response = first.recv_response(101).await;
    let second_response = second.recv_response(102).await;
    let third_response = third.recv_response(103).await;
    for (response, model, mcp_apps) in [
        (first_response, "model-first", true),
        (second_response, "model-second", false),
        (third_response, "model-third", true),
    ] {
        assert_eq!(
            response["result"]["meta"]["modelState"]["currentModelId"],
            model
        );
        assert_eq!(response["result"]["meta"]["mcpApps"], mcp_apps);
        assert_eq!(
            response["result"]["authMethods"],
            fixture("initialize_response.json")["result"]["authMethods"]
        );
    }

    for client in [&mut first, &mut second, &mut third] {
        let id = client
            .send_request(
                "authenticate",
                serde_json::json!({ "methodId": "xai.api_key" }),
            )
            .await;
        let request = leader.agent.recv_method("authenticate").await;
        leader.agent.respond_result(&request, serde_json::json!({}));
        client.recv_response(id).await;
    }
    assert_eq!(leader.agent.count_method("initialize"), 1);
    assert_eq!(leader.agent.count_method("authenticate"), 3);

    first.cancel();
    second.cancel();
    third.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_07_detach_is_local_and_terminal_close_is_driver_only_forwarded_once() {
    let mut leader = TestLeader::start().await;
    let mut driver = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "close-driver",
        terminal_capable(),
        &mut leader.agent,
    )
    .await;
    let mut mobile_subscriber = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let mut next_driver = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "close-next-driver",
        terminal_capable(),
        &mut leader.agent,
    )
    .await;
    assert!(mobile_subscriber.client_id() < next_driver.client_id());

    let session_id = "session-close";
    driver.session_new(&mut leader.agent, session_id).await;
    mobile_subscriber
        .session_load(&mut leader.agent, session_id)
        .await;
    next_driver
        .session_load(&mut leader.agent, session_id)
        .await;

    let denied_id = mobile_subscriber
        .send_request(
            "x.ai/session/close",
            serde_json::json!({ "sessionId": session_id }),
        )
        .await;
    let denied = mobile_subscriber.recv_response(denied_id).await;
    assert_eq!(denied["error"]["code"], -32601);
    leader.agent.assert_quiet().await;

    let detach_id = driver
        .send_request(
            "x.ai/session/detach",
            serde_json::json!({ "sessionId": session_id }),
        )
        .await;
    let detached = driver.recv_response(detach_id).await;
    assert_eq!(detached["result"]["success"], true);
    leader.agent.assert_quiet().await;

    for detached_client in [&mut driver, &mut mobile_subscriber] {
        let close_id = detached_client
            .send_request(
                "x.ai/session/close",
                serde_json::json!({ "sessionId": session_id }),
            )
            .await;
        let denied = detached_client.recv_response(close_id).await;
        assert_eq!(denied["error"]["code"], -32601);
    }
    leader.agent.assert_quiet().await;

    let close_id = next_driver
        .send_request(
            "x.ai/session/close",
            serde_json::json!({ "sessionId": session_id }),
        )
        .await;
    let close_request = leader.agent.recv_method("x.ai/session/close").await;
    leader.agent.respond_result(
        &close_request,
        fixture("terminal_close_response.json")["result"].clone(),
    );
    let closed = next_driver.recv_response(close_id).await;
    assert_eq!(closed["result"], serde_json::json!({}));
    assert_eq!(leader.agent.count_method("x.ai/session/close"), 1);
    assert_eq!(leader.agent.count_method("x.ai/session/detach"), 0);
    assert_eq!(
        leader.agent.count_method("_x.ai/internal/evict_sessions"),
        0
    );

    driver.cancel();
    mobile_subscriber.cancel();
    next_driver.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_07_last_subscriber_detach_evicts_once_and_duplicate_is_idempotent() {
    let mut leader = TestLeader::start().await;
    let mut only = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let session_id = "session-evict";
    only.session_new(&mut leader.agent, session_id).await;

    for attempt in 0..2 {
        let request_id = only
            .send_request(
                "x.ai/session/detach",
                serde_json::json!({ "sessionId": session_id }),
            )
            .await;
        let response = only.recv_response(request_id).await;
        assert_eq!(response["result"]["success"], true);
        if attempt == 0 {
            let evict = leader
                .agent
                .recv_method("_x.ai/internal/evict_sessions")
                .await;
            assert_eq!(
                evict["params"]["sessionIds"],
                serde_json::json!([session_id])
            );
        }
    }
    leader.agent.assert_quiet().await;

    only.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn hub_10_reconnect_and_in_flight_load_preserve_live_notification_order() {
    let mut leader = TestLeader::start().await;
    let mut first = HubClient::connect_initialized(
        leader.socket_path.clone(),
        "qidi-mobile",
        mobile(),
        &mut leader.agent,
    )
    .await;
    let session_id = "session-live-load";
    first.session_new(&mut leader.agent, session_id).await;

    for (seq, text) in [(20_u64, "during-load-20"), (30_u64, "during-load-30")] {
        let mut loading = HubClient::connect_initialized(
            leader.socket_path.clone(),
            "qidi-mobile",
            mobile(),
            &mut leader.agent,
        )
        .await;
        let load_id = loading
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
        leader.agent.send(session_update(&session_id, text, seq));
        first.recv_method("session/update").await;
        leader
            .agent
            .respond_result(&load_request, serde_json::json!({}));
        loading.recv_response(load_id).await;
        let live = loading.recv_method("session/update").await;
        assert_eq!(live["params"]["update"]["seq"], seq);
        assert_eq!(live["params"]["update"]["content"]["text"], text);
        loading.cancel();
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    first.cancel();
    leader.shutdown().await;
}
