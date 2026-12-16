#![cfg(unix)]

#[path = "common/agent_serve.rs"]
mod agent_serve;

use std::time::Duration;

use agent_serve::{
    AgentServeHarness, TEST_SECRET, WsClient, session_update, wait_for_client_count,
};

#[tokio::test]
async fn attach_backpressure_evicts_slow_ws_without_blocking_fast_ws() {
    let mut harness = AgentServeHarness::start(1, Duration::from_millis(250)).await;
    let mut fast =
        WsClient::connect_initialized(&harness.ws_url, TEST_SECRET, &mut harness.leader.agent)
            .await;
    let mut slow =
        WsClient::connect_initialized(&harness.ws_url, TEST_SECRET, &mut harness.leader.agent)
            .await;
    let session_id = "session-ws-backpressure";
    fast.session_new(&mut harness.leader.agent, session_id)
        .await;
    slow.session_load(&mut harness.leader.agent, session_id)
        .await;
    wait_for_client_count(harness.leader.client_count.clone(), 3).await;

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
        harness
            .leader
            .agent
            .send(session_update(session_id, &"w".repeat(8192), seq));
        if seq % 32 == 0 {
            tokio::task::yield_now().await;
        }
    }

    let _fast = tokio::time::timeout(Duration::from_secs(10), fast_task)
        .await
        .expect("fast WS client timed out")
        .expect("fast WS client task panicked");
    slow.wait_closed().await;
    wait_for_client_count(harness.leader.client_count.clone(), 2).await;

    harness.shutdown().await;
}
