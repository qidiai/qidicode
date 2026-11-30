//! Compaction cost-event tests (child of `cost_events_compaction`).
//!
//! Split alongside the emitter code: the schema, event id, estimate usage,
//! parent/round linkage, the terminal-state contract (real ok/error outcome,
//! measured duration, sha256 receipt) and the fail-closed rules (missing task
//! id, empty request/observation identity) are tested next to their
//! definition.

use super::*;
use crate::sampling::{ApiBackend, Client, ConversationItem};
use crate::session::acp_session::payload_accounting::{
    CompactionCostContext, CompactionCostGuard, CompactionCostOutcome,
};
use crate::session::helpers::session_compact::generate_session_compact;
use agent_client_protocol as acp;
use cf_sampler::SamplerConfig;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

fn sorted_keys(event: &serde_json::Value) -> Vec<&str> {
    let mut keys = event
        .as_object()
        .expect("event must be an object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    keys.sort_unstable();
    keys
}

fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// One settled `ok` compaction: a 17ms request whose summary is the receipt
/// (hashed into the event, never stored raw).
fn event(
    task_id: Option<&str>,
    request_id: &str,
    observation_id: &str,
    parent_request_id: Option<&str>,
) -> serde_json::Value {
    compaction_detail_event(
        "s",
        task_id,
        request_id,
        observation_id,
        parent_request_id,
        Some(4321),
        CostOutcome::Ok,
        17,
        b"<summary>conversation summary</summary>",
        5,
    )
    .expect("valid identities must build an event")
}

/// One schema for every compaction request: only the identity linkage
/// (`request_id` / `observation_id` / `parent_request_id` /
/// `interaction_round_id`) and the terminal-state fields (`outcome` /
/// `duration_ms` / `receipt_hash`) vary.
#[test]
fn compaction_event_matches_contract() {
    let event = event(Some("t"), "compact-abc", "obs-1", None);

    assert_eq!(event["event"], DETAIL_EVENT);
    assert_eq!(DETAIL_EVENT, "harness.task.cost.detail");
    assert_eq!(event["schema_version"], 1);
    assert_eq!(event["event_id"], "compaction:obs-1:5");
    assert_eq!(event["session_id"], "s");
    assert_eq!(event["task_id"], "t");
    assert_eq!(event["request_id"], "compact-abc");
    assert_eq!(event["observation_id"], "obs-1");

    // Phase/outcome: the request ran to completion and succeeded — the
    // outcome is the real terminal state, not a pre-request judgement.
    assert_eq!(event["phase"], "compaction");
    assert_eq!(event["outcome"], CostOutcome::Ok.as_str());
    assert_eq!(event["outcome"], "ok");

    // Terminal-state timing/receipt: a measured non-negative duration and
    // sha256(summary bytes); the summary itself never enters the payload.
    assert_eq!(event["duration_ms"], 17);
    assert_eq!(
        event["receipt_hash"],
        serde_json::json!(sha256_hex(b"<summary>conversation summary</summary>"))
    );

    // A compaction is neither a tool call nor a retried request.
    assert_eq!(event["retry_of"], serde_json::Value::Null);
    assert_eq!(event["retry_index"], serde_json::Value::Null);
    assert_eq!(event["attempt_index"], serde_json::Value::Null);

    // Estimate accounting: the payload-tap section estimate is the only
    // usage figure; cached/output stay null (raw-stream path, no provider
    // usage join).
    assert_eq!(event["usage_source"], "estimate");
    assert_eq!(
        event["request_usage"],
        serde_json::json!({
            "input_tokens": 4321,
            "cached_input_tokens": null,
            "output_tokens": null,
            "total_tokens": 4321,
        })
    );

    // Tool fields all null: a compaction is not a tool call.
    assert_eq!(event["tool_call_id"], serde_json::Value::Null);
    assert_eq!(event["tool_name"], serde_json::Value::Null);

    // Ids, the closed vocabularies and hashes only — no prompt, summary,
    // error text or secrets anywhere in the payload.
    assert_eq!(
        sorted_keys(&event),
        vec![
            "attempt_index",
            "duration_ms",
            "event",
            "event_id",
            "interaction_round_id",
            "observation_id",
            "outcome",
            "parent_request_id",
            "phase",
            "receipt_hash",
            "request_id",
            "request_usage",
            "retry_index",
            "retry_of",
            "schema_version",
            "sequence",
            "session_id",
            "task_id",
            "tool_call_id",
            "tool_name",
            "usage_source",
        ]
    );
}

/// Without a parent request the compaction opens no interaction round.
#[test]
fn missing_parent_leaves_round_null() {
    let event = event(Some("t"), "compact-abc", "obs-1", None);
    assert_eq!(event["parent_request_id"], serde_json::Value::Null);
    assert_eq!(event["interaction_round_id"], serde_json::Value::Null);
}

/// With a parent request the compaction joins that request's round, using
/// the same `round:<request_id>` key the sampler events carry.
#[test]
fn parent_request_joins_its_round() {
    let event = event(Some("t"), "compact-abc", "obs-1", Some("req-parent"));
    assert_eq!(event["parent_request_id"], "req-parent");
    assert_eq!(event["interaction_round_id"], "round:req-parent");
    assert_eq!(interaction_round_id("req-parent"), "round:req-parent");
}

/// The estimate travels into input/total untouched, including zero.
#[test]
fn estimate_tokens_feed_input_and_total() {
    for est in [0u64, 1, 12_345] {
        let event = compaction_detail_event(
            "s",
            Some("t"),
            "r",
            "o",
            None,
            Some(est),
            CostOutcome::Ok,
            3,
            b"receipt",
            1,
        )
        .expect("valid identities must build an event");
        assert_eq!(event["request_usage"]["input_tokens"], est);
        assert_eq!(event["request_usage"]["total_tokens"], est);
        assert_eq!(
            event["request_usage"]["cached_input_tokens"],
            serde_json::Value::Null
        );
        assert_eq!(
            event["request_usage"]["output_tokens"],
            serde_json::Value::Null
        );
    }
}

/// A failed compaction after stream establishment carries its real terminal
/// state: `outcome=error` with the failure text hashed as the receipt, and the
/// estimate is retained because the request was sent. Failures before stream
/// establishment instead carry null usage.
#[test]
fn error_compaction_carries_the_real_terminal_state() {
    let failure = b"compact failed: stream idle timeout after 30s (12 chars received)";
    let event = compaction_detail_event(
        "s",
        Some("t"),
        "compact-abc",
        "obs-1",
        Some("req-parent"),
        Some(4321),
        CostOutcome::Error,
        30_000,
        failure,
        5,
    )
    .expect("valid identities must build an event");

    assert_eq!(event["outcome"], CostOutcome::Error.as_str());
    assert_eq!(event["outcome"], "error");
    assert_eq!(event["duration_ms"], 30_000);
    assert_eq!(
        event["receipt_hash"],
        serde_json::json!(sha256_hex(failure))
    );

    // The failure path keeps every other contract field: same phase, same
    // estimate accounting, same round linkage.
    assert_eq!(event["phase"], "compaction");
    assert_eq!(event["usage_source"], "estimate");
    assert_eq!(event["request_usage"]["input_tokens"], 4321);
    assert_eq!(event["request_usage"]["total_tokens"], 4321);
    assert_eq!(event["parent_request_id"], "req-parent");
    assert_eq!(event["interaction_round_id"], "round:req-parent");
}

/// The event carries ids and hashes only: neither the summary (ok) nor the
/// failure text (error) appears anywhere in the rendered payload.
#[test]
fn receipt_text_never_enters_the_event() {
    let events = [
        compaction_detail_event(
            "s",
            Some("t"),
            "r",
            "o",
            None,
            Some(1),
            CostOutcome::Ok,
            1,
            b"<summary>secret summary body</summary>",
            1,
        ),
        compaction_detail_event(
            "s",
            Some("t"),
            "r",
            "o",
            None,
            Some(1),
            CostOutcome::Error,
            1,
            b"compact failed: upstream leaked-detail",
            1,
        ),
    ];
    for event in events {
        let event = event.expect("valid identities must build an event");
        let rendered = serde_json::to_string(&event).expect("event must render");
        assert!(!rendered.contains("secret summary body"));
        assert!(!rendered.contains("leaked-detail"));
    }
}

/// Every event the builder produces carries a measured non-negative
/// `duration_ms` and a 64-hex `receipt_hash`: the legacy null-duration /
/// null-receipt shape is no longer buildable.
#[test]
fn builder_never_produces_the_legacy_null_shape() {
    for outcome in [CostOutcome::Ok, CostOutcome::Error] {
        for duration_ms in [0u64, 1, 12_345] {
            let event = compaction_detail_event(
                "s",
                Some("t"),
                "r",
                "o",
                None,
                Some(7),
                outcome,
                duration_ms,
                b"receipt",
                1,
            )
            .expect("valid identities must build an event");
            assert!(
                event["duration_ms"].is_u64(),
                "duration_ms must be a non-negative integer"
            );
            assert_eq!(event["duration_ms"], duration_ms);
            let hash = event["receipt_hash"]
                .as_str()
                .expect("receipt_hash must be a string");
            assert_eq!(hash, sha256_hex(b"receipt"));
            assert_eq!(hash.len(), 64);
        }
    }
}

/// Fail-closed: without the current task id no event is built, so the
/// compaction request is never misattributed to the session alone.
#[test]
fn missing_task_id_builds_no_event() {
    assert!(
        compaction_detail_event(
            "session-only",
            None,
            "compact-abc",
            "obs-1",
            None,
            Some(10),
            CostOutcome::Ok,
            1,
            b"receipt",
            1
        )
        .is_none()
    );
    assert!(
        compaction_detail_event(
            "session-only",
            None,
            "compact-abc",
            "obs-1",
            Some("p"),
            Some(10),
            CostOutcome::Error,
            1,
            b"receipt",
            1
        )
        .is_none()
    );
}

/// Fail-closed: an empty request or observation identity is refused rather
/// than emitting a ledger row that cannot be correlated.
#[test]
fn empty_identities_build_no_event() {
    assert!(
        compaction_detail_event(
            "s",
            Some("t"),
            "",
            "obs-1",
            None,
            Some(10),
            CostOutcome::Ok,
            1,
            b"receipt",
            1
        )
        .is_none()
    );
    assert!(
        compaction_detail_event(
            "s",
            Some("t"),
            "compact-abc",
            "",
            None,
            Some(10),
            CostOutcome::Error,
            1,
            b"receipt",
            1
        )
        .is_none()
    );
    assert!(
        compaction_detail_event(
            "s",
            Some("t"),
            "",
            "",
            None,
            Some(10),
            CostOutcome::Ok,
            1,
            b"receipt",
            1
        )
        .is_none()
    );
}

fn compaction_cost_session_id(label: &str) -> String {
    format!("t4-{label}-{}", uuid::Uuid::new_v4())
}

fn compaction_cost_events(session_id: &str) -> Vec<serde_json::Value> {
    let bytes = cf_telemetry::unified_log::snapshot_session_log(session_id)
        .expect("compaction cost event must be present in the unified log");
    let text = String::from_utf8(bytes).expect("unified log must be UTF-8 JSONL");
    text.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|entry| {
            entry["msg"].as_str() == Some(DETAIL_EVENT)
                && entry["ctx"]["phase"].as_str() == Some("compaction")
        })
        .map(|entry| entry["ctx"].clone())
        .collect()
}

fn assert_null_compaction_usage(event: &serde_json::Value) {
    assert_eq!(event["usage_source"], serde_json::Value::Null);
    assert_eq!(
        event["request_usage"],
        serde_json::json!({
            "input_tokens": null,
            "cached_input_tokens": null,
            "output_tokens": null,
            "total_tokens": null,
        })
    );
}

fn assert_estimate_compaction_usage(event: &serde_json::Value) {
    assert_eq!(event["usage_source"], "estimate");
    let input = event["request_usage"]["input_tokens"]
        .as_u64()
        .expect("established stream must carry an estimate");
    assert_eq!(event["request_usage"]["total_tokens"], input);
    assert_eq!(
        event["request_usage"]["cached_input_tokens"],
        serde_json::Value::Null
    );
    assert_eq!(
        event["request_usage"]["output_tokens"],
        serde_json::Value::Null
    );
}

fn compaction_cost_config(base_url: &str) -> SamplerConfig {
    SamplerConfig {
        api_key: Some("test-api-key".to_string()),
        base_url: base_url.to_string(),
        model: "test-model".to_string(),
        api_backend: ApiBackend::ChatCompletions,
        context_window: 256_000,
        ..Default::default()
    }
}

fn compaction_cost_history() -> Vec<ConversationItem> {
    vec![
        ConversationItem::system("You are a helpful assistant."),
        ConversationItem::user("Summarize the conversation so far."),
    ]
}

fn compaction_cost_context() -> CompactionCostContext {
    CompactionCostContext {
        task_id: Some("test-task".to_string()),
        parent_request_id: Some("req-parent".to_string()),
        cost_aggregator: None,
    }
}

fn new_compaction_cost_guard(session_id: &str) -> CompactionCostGuard {
    CompactionCostGuard::new(
        session_id,
        &compaction_cost_context(),
        "compact-test",
        "obs-test",
        std::time::Instant::now(),
    )
}

async fn spawn_compaction_cost_server(app: axum::Router) -> (String, oneshot::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{addr}/v1"), shutdown_tx)
}

#[tokio::test]
async fn compaction_cost_future_drop_before_stream_is_cancelled_with_null_usage() {
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(|| async { std::future::pending::<axum::http::StatusCode>().await }),
    );
    let (base_url, shutdown_tx) = spawn_compaction_cost_server(app).await;
    let config = compaction_cost_config(&base_url);
    let client = Client::new(config.clone()).unwrap();
    let session_id = compaction_cost_session_id("cancel-pre-stream");
    let context = compaction_cost_context();
    let mut future = Box::pin(generate_session_compact(
        compaction_cost_history(),
        vec![],
        vec![],
        client,
        acp::SessionId::new(session_id.clone()),
        &context,
        &config,
        std::time::Duration::from_secs(30),
        0,
    ));

    // Poll once so the async body creates its guard and reaches the first
    // request await, then drop the still-unsettled outer future.
    tokio::select! {
        biased;
        _ = &mut future => panic!("pending server must not settle the compaction"),
        _ = tokio::task::yield_now() => {}
    }
    drop(future);

    let events = compaction_cost_events(&session_id);
    assert_eq!(events.len(), 1, "drop must emit exactly one terminal event");
    assert_eq!(events[0]["outcome"], "cancelled");
    assert_null_compaction_usage(&events[0]);
    assert_eq!(
        events[0]["receipt_hash"],
        serde_json::json!(format!("{:x}", Sha256::digest(b"cancelled")))
    );
    let _ = shutdown_tx.send(());
}

#[tokio::test]
async fn compaction_cost_chat_completions_future_drop_after_stream_keeps_entrance_estimate() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (response_written_tx, mut response_written_rx) = oneshot::channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = socket.read(&mut buf).await.unwrap();
            assert!(read > 0, "client closed before sending request headers");
            request.extend_from_slice(&buf[..read]);
        }

        let chunk = serde_json::json!({
            "id": "chatcmpl-test",
            "object": "chat.completion.chunk",
            "created": 1234567890,
            "model": "test-model",
            "choices": [{
                "index": 0,
                "delta": { "role": "assistant", "content": "<summary>partial</summary>" },
                "finish_reason": null,
            }],
        });
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\ndata: {chunk}\n\n"
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.flush().await.unwrap();
        let _ = response_written_tx.send(());

        // Keep the SSE response open and pending until the test drops the
        // compaction future and shuts the server down.
        let _ = shutdown_rx.await;
    });

    let config = compaction_cost_config(&format!("http://{addr}/v1"));
    let client = Client::new(config.clone()).unwrap();
    let session_id = compaction_cost_session_id("cancel-chat-after-stream");
    let context = compaction_cost_context();
    let history = compaction_cost_history();
    let expected_estimate =
        crate::session::acp_session::payload_accounting::observe_compaction_request(
            &history,
            &[],
            &[],
            &session_id,
            Some(config.model.as_str()),
            "compact-expected",
        );
    let mut future = Box::pin(generate_session_compact(
        history,
        vec![],
        vec![],
        client,
        acp::SessionId::new(session_id.clone()),
        &context,
        &config,
        std::time::Duration::from_secs(30),
        0,
    ));

    // Start the request and keep polling it until the server has flushed a
    // real SSE response containing one valid ChatCompletions chunk.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            tokio::select! {
                biased;
                _ = &mut future => panic!("compaction settled before the SSE response"),
                result = &mut response_written_rx => {
                    break result.expect("server task dropped before writing the SSE response");
                }
                _ = tokio::task::yield_now() => {}
            }
        }
    })
    .await
    .expect("server did not write the SSE response");

    // Drive the client future until it has consumed the response headers and
    // established the stream. The server keeps the body pending, so the outer
    // future must remain unsettled.
    for _ in 0..128 {
        tokio::select! {
            biased;
            _ = &mut future => panic!("pending SSE stream settled early"),
            _ = tokio::task::yield_now() => {}
        }
    }
    drop(future);

    let events = compaction_cost_events(&session_id);
    assert_eq!(events.len(), 1, "drop must emit exactly one terminal event");
    assert_eq!(events[0]["outcome"], "cancelled");
    assert_estimate_compaction_usage(&events[0]);
    assert_eq!(
        events[0]["request_usage"]["input_tokens"], expected_estimate,
        "cancelled post-stream event must keep the entrance estimate"
    );
    assert_eq!(
        events[0]["request_usage"]["total_tokens"], expected_estimate,
        "cancelled post-stream event must keep the entrance estimate"
    );
    assert_eq!(
        events[0]["receipt_hash"],
        serde_json::json!(format!("{:x}", Sha256::digest(b"cancelled")))
    );

    let _ = shutdown_tx.send(());
    server.await.unwrap();
}

#[tokio::test]
async fn compaction_cost_connection_failure_is_error_with_null_usage() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let config = compaction_cost_config(&format!("http://{addr}/v1"));
    let client = Client::new(config.clone()).unwrap();
    let session_id = compaction_cost_session_id("error-pre-stream");
    let context = compaction_cost_context();

    let result = generate_session_compact(
        compaction_cost_history(),
        vec![],
        vec![],
        client,
        acp::SessionId::new(session_id.clone()),
        &context,
        &config,
        std::time::Duration::from_secs(30),
        0,
    )
    .await;
    assert!(
        result.is_err(),
        "closed listener must fail before streaming"
    );

    let events = compaction_cost_events(&session_id);
    assert_eq!(
        events.len(),
        1,
        "failure must emit exactly one terminal event"
    );
    assert_eq!(events[0]["outcome"], "error");
    assert_null_compaction_usage(&events[0]);
}

#[test]
fn compaction_cost_drop_after_stream_keeps_estimate() {
    let session_id = compaction_cost_session_id("cancel-post-stream");
    {
        let mut guard = new_compaction_cost_guard(&session_id);
        guard.stream_established(77);
    }

    let events = compaction_cost_events(&session_id);
    assert_eq!(events.len(), 1, "drop must emit exactly one terminal event");
    assert_eq!(events[0]["outcome"], "cancelled");
    assert_estimate_compaction_usage(&events[0]);
    assert_eq!(events[0]["request_usage"]["input_tokens"], 77);
}

#[test]
fn compaction_cost_error_after_stream_keeps_estimate() {
    let session_id = compaction_cost_session_id("error-post-stream");
    let mut guard = new_compaction_cost_guard(&session_id);
    guard.stream_established(88);
    guard.finish(CompactionCostOutcome::Error, b"stream failed");

    let events = compaction_cost_events(&session_id);
    assert_eq!(
        events.len(),
        1,
        "finish must emit exactly one terminal event"
    );
    assert_eq!(events[0]["outcome"], "error");
    assert_estimate_compaction_usage(&events[0]);
    assert_eq!(events[0]["request_usage"]["input_tokens"], 88);
}

#[test]
fn compaction_cost_finish_disarms_drop_and_emits_once() {
    let session_id = compaction_cost_session_id("ok-once");
    let mut guard = new_compaction_cost_guard(&session_id);
    guard.stream_established(99);
    guard.finish(CompactionCostOutcome::Ok, b"summary");

    let events = compaction_cost_events(&session_id);
    assert_eq!(events.len(), 1, "settled request must emit exactly once");
    assert_eq!(events[0]["outcome"], "ok");
    assert_estimate_compaction_usage(&events[0]);
    assert_eq!(events[0]["request_usage"]["input_tokens"], 99);
}
