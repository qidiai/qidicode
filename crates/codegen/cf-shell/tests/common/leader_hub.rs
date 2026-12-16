//! Hermetic multi-client leader harness for I2 Workstream C.
//!
//! Production dependencies: Workstream A must expose `BoundedLeaderClient`,
//! `LeaderClientPolicy`, and `LeaderCapabilities::session_hub_v1`. The harness
//! itself uses only in-process channels, a temporary Unix socket, and static ACP
//! fixtures; it never contacts an inference service or any external network.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Duration;

use cf_shell::agent::activity::AgentActivity;
use cf_shell::leader::protocol::{ClientMessage, ServerMessage, read_message, write_message};
use cf_shell::leader::{
    BoundedLeaderClient, ClientCapabilities, ClientMode, LeaderClient, LeaderClientPolicy,
    LeaderServerControlState, LeaderServerMetadata, ShutdownReason, listener_is_ready,
    run_leader_server,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::UnixStream;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

pub const TEST_TIMEOUT: Duration = Duration::from_secs(5);
pub const QUIET_WINDOW: Duration = Duration::from_millis(120);

pub fn test_policy(inbound_capacity: usize, outbound_capacity: usize) -> LeaderClientPolicy {
    LeaderClientPolicy {
        inbound_capacity,
        outbound_capacity,
        write_timeout: Duration::from_secs(2),
    }
}

pub fn fixture(name: &str) -> Value {
    let text = match name {
        "initialize_request.json" => include_str!("../fixtures/leader_hub/initialize_request.json"),
        "initialize_response.json" => {
            include_str!("../fixtures/leader_hub/initialize_response.json")
        }
        "session_new_response.json" => {
            include_str!("../fixtures/leader_hub/session_new_response.json")
        }
        "session_load_response.json" => {
            include_str!("../fixtures/leader_hub/session_load_response.json")
        }
        "session_update.json" => include_str!("../fixtures/leader_hub/session_update.json"),
        "permission_request.json" => include_str!("../fixtures/leader_hub/permission_request.json"),
        "ask_user_request.json" => include_str!("../fixtures/leader_hub/ask_user_request.json"),
        "exit_plan_mode_request.json" => {
            include_str!("../fixtures/leader_hub/exit_plan_mode_request.json")
        }
        "interaction_resolved.json" => {
            include_str!("../fixtures/leader_hub/interaction_resolved.json")
        }
        "detach_response.json" => include_str!("../fixtures/leader_hub/detach_response.json"),
        "terminal_close_response.json" => {
            include_str!("../fixtures/leader_hub/terminal_close_response.json")
        }
        "evict_sessions.json" => include_str!("../fixtures/leader_hub/evict_sessions.json"),
        other => panic!("unknown leader-hub fixture: {other}"),
    };
    serde_json::from_str(text).unwrap_or_else(|error| panic!("invalid fixture {name}: {error}"))
}

pub fn mobile_capabilities_all() -> Value {
    json!({
        "planMode": true,
        "askUserQuestion": true,
        "interject": true,
        "modelSwitch": true,
        "sessionList": true
    })
}

pub fn mobile_capabilities_none() -> Value {
    json!({
        "planMode": false,
        "askUserQuestion": false,
        "interject": false,
        "modelSwitch": false,
        "sessionList": false
    })
}

pub fn session_update(session_id: &str, text: &str, seq: u64) -> Value {
    let mut value = fixture("session_update.json");
    value["params"]["sessionId"] = json!(session_id);
    value["params"]["update"]["seq"] = json!(seq);
    value["params"]["update"]["content"]["text"] = json!(text);
    value
}

pub fn interaction_request(
    method: &str,
    session_id: &str,
    tool_call_id: &str,
    request_id: &str,
) -> Value {
    let mut value = match method {
        "session/request_permission" => fixture("permission_request.json"),
        "x.ai/ask_user_question" => fixture("ask_user_request.json"),
        "x.ai/exit_plan_mode" => fixture("exit_plan_mode_request.json"),
        "terminal/create" | "fs/read_text_file" => serde_json::json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": method,
            "params": {
                "sessionId": session_id,
                "toolCall": { "toolCallId": tool_call_id }
            }
        }),
        other => panic!("unsupported reverse-request method: {other}"),
    };
    value["id"] = json!(request_id);
    value["params"]["sessionId"] = json!(session_id);
    value["params"]["toolCall"]["toolCallId"] = json!(tool_call_id);
    value
}

pub fn interaction_resolved(session_id: &str, tool_call_id: &str) -> Value {
    let mut value = fixture("interaction_resolved.json");
    value["params"]["sessionId"] = json!(session_id);
    value["params"]["update"]["tool_call_id"] = json!(tool_call_id);
    value
}

pub fn is_response_for(message: &Value, id: u64) -> bool {
    message.get("id").and_then(Value::as_u64) == Some(id)
        && (message.get("result").is_some() || message.get("error").is_some())
}

pub struct FakeAgent {
    to_agent_rx: mpsc::UnboundedReceiver<String>,
    from_agent_tx: mpsc::UnboundedSender<String>,
    received: Arc<Mutex<Vec<Value>>>,
}

impl FakeAgent {
    pub async fn recv(&mut self) -> Value {
        let payload = timeout(TEST_TIMEOUT, self.to_agent_rx.recv())
            .await
            .expect("timed out waiting for agent input")
            .expect("agent input channel closed");
        let value: Value = serde_json::from_str(&payload)
            .unwrap_or_else(|error| panic!("agent received invalid JSON {payload:?}: {error}"));
        self.received.lock().unwrap().push(value.clone());
        value
    }

    pub async fn recv_method(&mut self, method: &str) -> Value {
        loop {
            let value = self.recv().await;
            if value.get("method").and_then(Value::as_str) == Some(method) {
                return value;
            }
        }
    }

    pub fn send(&self, message: Value) {
        self.from_agent_tx
            .send(message.to_string())
            .expect("agent output channel closed");
    }

    pub fn respond_result(&self, request: &Value, result: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": request.get("id").cloned().unwrap_or(Value::Null),
            "result": result
        }));
    }

    pub fn respond_error(&self, request: &Value, code: i64, message: &str) {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": request.get("id").cloned().unwrap_or(Value::Null),
            "error": { "code": code, "message": message }
        }));
    }

    pub fn received(&self) -> Vec<Value> {
        self.received.lock().unwrap().clone()
    }

    pub fn count_method(&self, method: &str) -> usize {
        self.received()
            .iter()
            .filter(|value| value.get("method").and_then(Value::as_str) == Some(method))
            .count()
    }

    pub async fn assert_quiet(&mut self) {
        match timeout(QUIET_WINDOW, self.to_agent_rx.recv()).await {
            Ok(Some(payload)) => panic!("unexpected agent input: {payload}"),
            Ok(None) => panic!("agent input channel closed unexpectedly"),
            Err(_) => {}
        }
    }
}

pub struct TestLeader {
    pub socket_path: PathBuf,
    pub agent: FakeAgent,
    pub client_count: Arc<AtomicUsize>,
    cancel: CancellationToken,
    task: JoinHandle<Result<(), cf_shell::leader::ServerError>>,
    _temp: Option<TempDir>,
}

impl TestLeader {
    pub async fn start() -> Self {
        let temp = TempDir::new().expect("create leader temp dir");
        Self::start_with_temp(temp.path().join("leader.sock"), Some(temp)).await
    }

    pub async fn start_at(socket_path: PathBuf) -> Self {
        Self::start_with_temp(socket_path, None).await
    }

    async fn start_with_temp(socket_path: PathBuf, temp: Option<TempDir>) -> Self {
        let (acp_tx, to_agent_rx) = mpsc::unbounded_channel();
        let (from_agent_tx, response_rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let client_count = Arc::new(AtomicUsize::new(0));
        let agent_busy = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = watch::channel(true);
        let (shutdown_tx, _) = watch::channel(ShutdownReason::Manual);
        let (relay_demand_tx, _) = watch::channel(false);
        let control_state = LeaderServerControlState::new(LeaderServerMetadata {
            pid: std::process::id(),
            socket_path: socket_path.clone(),
            lock_path: socket_path.with_extension("lock"),
            ws_url_suffix: String::new(),
            leader_binary_version: env!("CARGO_PKG_VERSION").to_string(),
        });

        let server_socket = socket_path.clone();
        let server_cancel = cancel.clone();
        let server_client_count = client_count.clone();
        let task = tokio::spawn(async move {
            run_leader_server(
                server_socket,
                acp_tx,
                response_rx,
                server_cancel,
                true,
                server_client_count,
                agent_busy,
                AgentActivity::default(),
                ready_rx,
                relay_demand_tx,
                shutdown_tx,
                None,
                control_state,
            )
            .await
        });

        let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
        while !listener_is_ready(&socket_path) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "leader socket did not become ready: {}",
                socket_path.display()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        drop(ready_tx);
        Self {
            socket_path,
            agent: FakeAgent {
                to_agent_rx,
                from_agent_tx,
                received: Arc::new(Mutex::new(Vec::new())),
            },
            client_count,
            cancel,
            task,
            _temp: temp,
        }
    }

    pub fn request_shutdown(&self) {
        self.cancel.cancel();
    }

    pub async fn shutdown(mut self) {
        self.cancel.cancel();
        let result = timeout(TEST_TIMEOUT, &mut self.task)
            .await
            .expect("leader shutdown timed out")
            .expect("leader task panicked");
        result.expect("leader server returned an error");
    }
}

pub struct HubClient {
    pub inner: BoundedLeaderClient,
    pub client_type: String,
    pending: VecDeque<Value>,
    next_id: u64,
}

impl HubClient {
    pub async fn connect(
        socket_path: PathBuf,
        client_type: &str,
        capabilities: ClientCapabilities,
    ) -> Self {
        Self::connect_with_policy(
            socket_path,
            client_type,
            capabilities,
            test_policy(512, 512),
        )
        .await
    }

    pub async fn connect_with_policy(
        socket_path: PathBuf,
        client_type: &str,
        capabilities: ClientCapabilities,
        policy: LeaderClientPolicy,
    ) -> Self {
        let inner = LeaderClient::connect_bounded(
            socket_path,
            client_type,
            ClientMode::Stdio,
            capabilities,
            policy,
        )
        .await
        .expect("bounded leader connect failed");
        Self {
            inner,
            client_type: client_type.to_string(),
            pending: VecDeque::new(),
            next_id: 1,
        }
    }

    pub fn client_id(&self) -> u64 {
        self.inner.registration().client_id
    }

    pub async fn send_value(&self, message: Value) {
        self.inner
            .send(message.to_string())
            .await
            .expect("bounded leader send failed");
    }

    pub async fn send_request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send_value(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await;
        id
    }

    pub async fn notify(&self, method: &str, params: Value) {
        self.send_value(json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }))
        .await;
    }

    pub async fn recv(&mut self) -> Value {
        if let Some(value) = self.pending.pop_front() {
            return value;
        }
        let payload = timeout(TEST_TIMEOUT, self.inner.recv())
            .await
            .expect("timed out waiting for leader client input")
            .expect("leader client disconnected");
        serde_json::from_str(&payload)
            .unwrap_or_else(|error| panic!("client received invalid JSON {payload:?}: {error}"))
    }

    pub async fn recv_response(&mut self, id: u64) -> Value {
        loop {
            let message = self.recv().await;
            if is_response_for(&message, id) {
                return message;
            }
            self.pending.push_front(message);
        }
    }

    pub async fn recv_method(&mut self, method: &str) -> Value {
        loop {
            let message = self.recv().await;
            if message.get("method").and_then(Value::as_str) == Some(method) {
                return message;
            }
            self.pending.push_front(message);
        }
    }

    pub async fn assert_quiet(&mut self) {
        if !self.pending.is_empty() {
            panic!("unexpected buffered client input: {:?}", self.pending);
        }
        match timeout(QUIET_WINDOW, self.inner.recv()).await {
            Ok(Some(payload)) => panic!("unexpected client input: {payload}"),
            Ok(None) => panic!("client disconnected unexpectedly"),
            Err(_) => {}
        }
    }

    pub async fn initialize(
        &mut self,
        agent: &mut FakeAgent,
        mcp_apps: bool,
        mobile_capabilities: Value,
    ) -> Value {
        let mut request = fixture("initialize_request.json");
        request["id"] = json!(self.next_id);
        request["params"]["_meta"]["clientIdentifier"] = json!(self.client_type);
        request["params"]["_meta"]["mcpApps"] = json!(mcp_apps);
        request["params"]["_meta"]["qidiMobile"]["capabilities"] = mobile_capabilities;
        let id = self.next_id;
        self.next_id += 1;
        self.send_value(request).await;

        loop {
            tokio::select! {
                request = agent.recv() => {
                    if request.get("method").and_then(Value::as_str) != Some("initialize") {
                        panic!("expected initialize at agent, got {request}");
                    }
                    agent.respond_result(&request, fixture("initialize_response.json")["result"].clone());
                    return self.recv_response(id).await;
                }
                message = self.recv() => {
                    if is_response_for(&message, id) {
                        return message;
                    }
                    self.pending.push_front(message);
                    tokio::task::yield_now().await;
                }
            }
        }
    }

    pub async fn connect_initialized(
        socket_path: PathBuf,
        client_type: &str,
        capabilities: ClientCapabilities,
        agent: &mut FakeAgent,
    ) -> Self {
        let mut client = Self::connect(socket_path, client_type, capabilities).await;
        client
            .initialize(agent, true, mobile_capabilities_all())
            .await;
        client
    }

    pub async fn session_new(&mut self, agent: &mut FakeAgent, session_id: &str) -> Value {
        let id = self
            .send_request(
                "session/new",
                json!({ "cwd": "/tmp/i2-hermetic", "mcpServers": [] }),
            )
            .await;
        let request = agent.recv_method("session/new").await;
        let mut response = fixture("session_new_response.json");
        response["result"]["sessionId"] = json!(session_id);
        agent.respond_result(&request, response["result"].clone());
        self.recv_response(id).await
    }

    pub async fn session_load(&mut self, agent: &mut FakeAgent, session_id: &str) -> Value {
        let id = self
            .send_request(
                "session/load",
                json!({ "sessionId": session_id, "cwd": "/tmp/i2-hermetic", "mcpServers": [] }),
            )
            .await;
        let request = agent.recv_method("session/load").await;
        agent.respond_result(
            &request,
            fixture("session_load_response.json")["result"].clone(),
        );
        self.recv_response(id).await
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

pub async fn connect_raw(
    socket_path: PathBuf,
    client_type: &str,
    capabilities: ClientCapabilities,
) -> (UnixStream, u64) {
    let mut stream = UnixStream::connect(socket_path)
        .await
        .expect("raw Unix connect failed");
    write_message(
        &mut stream,
        &ClientMessage::Register {
            client_type: client_type.to_string(),
            mode: ClientMode::Stdio,
            capabilities,
        },
    )
    .await
    .expect("raw registration write failed");
    let response: ServerMessage = read_message(&mut stream)
        .await
        .expect("raw registration read failed");
    match response {
        ServerMessage::Registered { client_id, .. } => (stream, client_id),
        other => panic!("expected Registered, got {other:?}"),
    }
}

pub async fn raw_session_load(
    stream: &mut UnixStream,
    agent: &mut FakeAgent,
    request_id: u64,
    session_id: &str,
) {
    write_message(
        stream,
        &ClientMessage::Acp {
            payload: json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "method": "session/load",
                "params": { "sessionId": session_id, "cwd": "/tmp/i2-hermetic", "mcpServers": [] }
            })
            .to_string(),
        },
    )
    .await
    .expect("raw session/load write failed");
    let request = agent.recv_method("session/load").await;
    agent.respond_result(
        &request,
        fixture("session_load_response.json")["result"].clone(),
    );
    let response: ServerMessage = read_message(stream)
        .await
        .expect("raw session/load response read failed");
    match response {
        ServerMessage::Acp { payload } => {
            let value: Value = serde_json::from_str(&payload).expect("raw ACP response JSON");
            assert!(
                is_response_for(&value, request_id),
                "unexpected raw response: {value}"
            );
        }
        other => panic!("expected raw ACP response, got {other:?}"),
    }
}

pub async fn read_raw_acp(stream: &mut UnixStream) -> Value {
    let message: ServerMessage = read_message(stream).await.expect("raw ACP read failed");
    match message {
        ServerMessage::Acp { payload } => serde_json::from_str(&payload).expect("raw ACP JSON"),
        other => panic!("expected raw ACP message, got {other:?}"),
    }
}

pub async fn wait_for_client_count(count: Arc<AtomicUsize>, expected: usize) {
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    while count.load(std::sync::atomic::Ordering::SeqCst) != expected {
        assert!(
            tokio::time::Instant::now() < deadline,
            "client count did not reach {expected}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
