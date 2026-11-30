//! Phase 1 cost-observability live probe (in-repo, reproducible).
//!
//! Drives the real `qidi` binary over ACP stdio against the mock inference
//! server, runs one prompt turn, then queries `x.ai/session/cost_summary`
//! through the same connection and asserts that the answer is the closed
//! `harness.task.cost.summary` ctx object for that session and carries no
//! prompt text.
//!
//! This is the committed form of the one-off probe recorded under
//! `docs/fix-plans/evidence/2026-11-30-phase1-cost-observability/`.
//!
//! `#[ignore]`d by default because it spawns the product binary. The binary is
//! resolved by `cf_test_support::grok_binary()`: `QIDI_BINARY` when set, else
//! `CARGO_BIN_EXE_qidi`, else a locally built debug `qidi` (auto-built when
//! missing). No path is hard-coded here.
//!
//! Run:
//!
//! ```bash
//! QIDI_BINARY=<path-to-qidi> cargo test -p cf-shell --test phase1_live_probe -- --ignored --nocapture
//! ```

use std::future::Future;
use std::time::Duration;

use cf_test_support::*;

/// Run an async test body inside a `LocalSet` (required by ACP's `!Send` futures).
async fn with_local_set<F, Fut>(f: F)
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = ()>,
{
    tokio::task::LocalSet::new().run_until(f()).await;
}

/// The Phase 1 query under test: must match the top-level ACP route in
/// `agent/mvp_agent/acp_agent.rs` and the handler table in
/// `extensions/session_admin.rs`.
const COST_SUMMARY_METHOD: &str = "x.ai/session/cost_summary";

/// Unified-log event name the handler answers with; also the ctx `event` key.
const SUMMARY_EVENT: &str = "harness.task.cost.summary";

/// The prompt text doubles as the privacy canary: it must reach the mock
/// inference server and must never reach the cost summary.
const PROMPT_TEXT: &str = "say hello";

/// initialize → session/new → prompt → ext_method `x.ai/session/cost_summary`.
#[tokio::test]
#[ignore] // spawns the product binary; run with --ignored (see module docs)
async fn phase1_live_cost_summary_probe() {
    with_local_set(|| async {
        // Resolved up front so the evidence line names the exact binary under
        // test (and a bad `QIDI_BINARY` fails here, with a clear message,
        // rather than inside the spawn).
        let binary = grok_binary();
        println!("PHASE1_LIVE_PROBE_BINARY={}", binary.display());

        let server = MockInferenceServer::start()
            .await
            .expect("start mock inference server");
        let workdir = git_workdir();
        let client = GrokStdioClient::spawn(&server, workdir.path()).await;

        // initialize → authenticate → session/new
        client.initialize_with_timeout().await;
        let session_id = client.create_session_with_timeout(workdir.path()).await;
        assert!(!session_id.0.is_empty(), "session id must be non-empty");

        // One real prompt turn: the sampler feeds the actor's cost aggregator,
        // which is exactly what the summary snapshots.
        client
            .prompt_with_timeout(&session_id, PROMPT_TEXT)
            .await
            .unwrap_or_else(|e| {
                panic!(
                    "prompt failed: {e:?}\nrequest log:\n{}\nstderr:\n{}",
                    server.request_log_summary(),
                    stderr_tail(&client.stderr(), 1200)
                )
            });
        assert!(
            server.request_count() > 0,
            "the prompt must reach the mock inference server\nrequest log:\n{}",
            server.request_log_summary()
        );

        // ext_method `x.ai/session/cost_summary` on the live session.
        let response = tokio::time::timeout(
            Duration::from_secs(20),
            client.ext_method(
                COST_SUMMARY_METHOD,
                serde_json::json!({ "sessionId": session_id.0.as_ref() }),
            ),
        )
        .await
        .unwrap_or_else(|_| {
            panic!(
                "{COST_SUMMARY_METHOD} timed out\nstderr:\n{}",
                stderr_tail(&client.stderr(), 1200)
            )
        })
        .unwrap_or_else(|e| {
            panic!(
                "{COST_SUMMARY_METHOD} failed: {e:?}\nstderr:\n{}",
                stderr_tail(&client.stderr(), 1200)
            )
        });

        // The handler answers with the summary ctx object verbatim
        // (`to_raw_response(&summary)`), so the wire text is the evidence.
        let raw = response.0.get().to_owned();
        println!("COST_SUMMARY_RESPONSE={raw}");
        let summary: serde_json::Value = serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("cost summary must be JSON: {e}\nraw: {raw}"));

        // Attribution: the answer is this session's summary event.
        assert_eq!(summary["event"], serde_json::json!(SUMMARY_EVENT));
        assert_eq!(summary["session_id"], serde_json::json!(session_id.0.as_ref()));
        assert_eq!(summary["phase"], serde_json::json!("system"));
        assert_eq!(summary["outcome"], serde_json::json!("ok"));

        // The prompt turn was recorded.
        let interaction_rounds = summary["interaction_rounds"].as_u64().unwrap_or_else(|| {
            panic!("interaction_rounds must be a u64, got: {summary}")
        });
        assert!(
            interaction_rounds >= 1,
            "one prompt turn must produce at least one interaction round, got {interaction_rounds}\nsummary: {summary}"
        );

        // Closed shape: tool / token / inference / subagent fields must exist.
        for field in [
            "tool_calls_proposed",
            "tool_calls_denied",
            "tool_calls_completed",
            "tool_success_rate",
            "token_usage",
            "inference",
            "includes_subagents",
        ] {
            assert!(
                summary.get(field).is_some(),
                "cost summary is missing field `{field}`\nsummary: {summary}"
            );
        }
        assert!(
            summary["token_usage"].is_object(),
            "token_usage must be an object, got: {}",
            summary["token_usage"]
        );
        assert!(
            summary["inference"].is_object(),
            "inference must be an object, got: {}",
            summary["inference"]
        );
        assert_eq!(
            summary["includes_subagents"],
            serde_json::json!(false),
            "a single-actor probe has no subagents to roll up"
        );

        // Privacy: the prompt text never enters the summary.
        assert!(
            !raw.contains(PROMPT_TEXT),
            "cost summary leaked the prompt text `{PROMPT_TEXT}`\nsummary: {summary}"
        );
    })
    .await;
}
