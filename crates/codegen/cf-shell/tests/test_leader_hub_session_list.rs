#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use cf_shell::leader::ClientCapabilities;
use leader_hub::{HubClient, TestLeader, mobile_capabilities_all, mobile_capabilities_none};
use serde_json::json;

fn mobile() -> ClientCapabilities {
    ClientCapabilities {
        terminal: false,
        fs_read: false,
        fs_write: false,
        ..ClientCapabilities::default()
    }
}

async fn connect_mobile(leader: &mut TestLeader, capabilities: serde_json::Value) -> HubClient {
    let mut client = HubClient::connect(leader.socket_path.clone(), "qidi-mobile", mobile()).await;
    client
        .initialize(&mut leader.agent, true, capabilities)
        .await;
    client
}

#[tokio::test]
async fn session_list_disabled_denies_list_and_search_without_agent_forwarding() {
    let mut leader = TestLeader::start().await;
    let mut client = connect_mobile(&mut leader, mobile_capabilities_none()).await;

    for method in ["x.ai/session/list", "x.ai/session/search"] {
        let request_id = client.send_request(method, json!({})).await;
        let response = client.recv_response(request_id).await;

        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["id"], request_id);
        assert_eq!(response["error"]["code"], -32601);
        assert!(response.get("result").is_none());
    }

    leader.agent.assert_quiet().await;
    assert_eq!(leader.agent.count_method("x.ai/session/list"), 0);
    assert_eq!(leader.agent.count_method("x.ai/session/search"), 0);

    client.cancel();
    leader.shutdown().await;
}

#[tokio::test]
async fn session_list_enabled_forwards_and_routes_responses_by_json_rpc_id() {
    let mut leader = TestLeader::start().await;
    let mut first = connect_mobile(&mut leader, mobile_capabilities_all()).await;
    let mut second = connect_mobile(&mut leader, mobile_capabilities_all()).await;

    let first_id = first
        .send_request("x.ai/session/list", json!({ "limit": 7 }))
        .await;
    let first_request = leader.agent.recv_method("x.ai/session/list").await;
    assert_eq!(first_request["params"]["limit"], 7);
    assert!(first_request["id"].is_string());

    let second_id = second
        .send_request("x.ai/session/search", json!({ "query": "needle" }))
        .await;
    let second_request = leader.agent.recv_method("x.ai/session/search").await;
    assert_eq!(second_request["params"]["query"], "needle");
    assert!(second_request["id"].is_string());

    assert_eq!(first_id, second_id);
    assert_ne!(first_request["id"], second_request["id"]);

    leader
        .agent
        .respond_result(&second_request, json!({ "owner": "second-search" }));
    let second_response = second.recv_response(second_id).await;
    assert_eq!(second_response["id"], second_id);
    assert_eq!(second_response["result"]["owner"], "second-search");
    first.assert_quiet().await;
    second.assert_quiet().await;

    leader
        .agent
        .respond_result(&first_request, json!({ "owner": "first-list" }));
    let first_response = first.recv_response(first_id).await;
    assert_eq!(first_response["id"], first_id);
    assert_eq!(first_response["result"]["owner"], "first-list");
    first.assert_quiet().await;
    second.assert_quiet().await;
    leader.agent.assert_quiet().await;

    first.cancel();
    second.cancel();
    leader.shutdown().await;
}
