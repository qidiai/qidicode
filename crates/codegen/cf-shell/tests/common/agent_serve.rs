//! Hermetic `qidi agent serve --attach` harness for I2 Workstream C.
//!
//! Compile dependencies: Workstream A's bounded leader client and
//! `session_hub_v1`, plus Workstream B's `agent::ws_adapter` module and
//! `LeaderAttachment`/`run_ws_adapter` exports. No production file is changed
//! here; the fake agent and leader run entirely in-process.

#![allow(dead_code)]

#[path = "leader_hub.rs"]
mod leader_hub;

pub use leader_hub::{
    FakeAgent, TestLeader, fixture, mobile_capabilities_all, session_update, wait_for_client_count,
};

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Duration;

use cf_shell::agent::ServerConfig;
use cf_shell::agent::ws_adapter::{LeaderAttachment, run_ws_adapter};
use cf_shell::leader::ClientCapabilities;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

use leader_hub::{TEST_TIMEOUT, is_response_for, test_policy};

pub const TEST_SECRET: &str = "i2-hermetic-secret-0123456789abcdef";

pub struct AgentServeHarness {
    pub leader: TestLeader,
    pub bind_addr: SocketAddr,
    pub ws_url: String,
    /// Directory holding this harness's (empty) device token table.
    ///
    /// An explicit temp path keeps the harness away from the operator's real
    /// `<QIDI_HOME>/agent_devices.json`; `test_device_auth.rs` owns the device
    /// authentication cases.
    _device_store: TempDir,
    task: JoinHandle<anyhow::Result<()>>,
}

impl AgentServeHarness {
    pub async fn start(channel_capacity: usize, write_timeout: Duration) -> Self {
        let leader = TestLeader::start().await;
        Self::start_with_leader(leader, channel_capacity, write_timeout).await
    }

    pub async fn start_with_leader(
        leader: TestLeader,
        channel_capacity: usize,
        write_timeout: Duration,
    ) -> Self {
        let bind_addr = free_port().await;
        let device_store = TempDir::new().expect("device store temp dir");
        let config = ServerConfig {
            bind_addr,
            secret: TEST_SECRET.to_string(),
            device_store_path: device_store.path().join("agent_devices.json"),
            pairing_store_path: device_store.path().join("agent_pairing.json"),
            allow_legacy_secret: true,
            allowed_origins: Vec::new(),
            max_connections: 16,
            channel_capacity,
            write_timeout,
            pong_timeout: Duration::from_secs(5),
        };
        let attachment = LeaderAttachment {
            socket_path: leader.socket_path.clone(),
            client_policy: test_policy(512, 512),
        };
        let mut task = tokio::spawn(run_ws_adapter(config, attachment));
        wait_ready(&mut task, bind_addr).await;
        Self {
            leader,
            bind_addr,
            ws_url: format!("ws://{bind_addr}/ws"),
            _device_store: device_store,
            task,
        }
    }

    pub async fn shutdown(mut self) {
        self.task.abort();
        let _ = timeout(TEST_TIMEOUT, &mut self.task).await;
        self.leader.shutdown().await;
    }
}

pub async fn free_port() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("reserve loopback port");
    listener.local_addr().expect("loopback local addr")
}

pub async fn wait_ready(task: &mut JoinHandle<anyhow::Result<()>>, addr: SocketAddr) {
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    loop {
        if task.is_finished() {
            panic!("WS adapter task finished before readiness at {addr}");
        }
        match probe_ready(addr).await {
            Ok(true) => return,
            Ok(false) | Err(_) => {}
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "WS adapter /ready timed out at {addr}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn probe_ready(addr: SocketAddr) -> std::io::Result<bool> {
    let mut stream = TcpStream::connect(addr).await?;
    stream
        .write_all(
            format!("GET /ready HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await?;
    let mut response = Vec::new();
    timeout(Duration::from_secs(1), stream.read_to_end(&mut response))
        .await
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::TimedOut, error))??;
    let text = String::from_utf8_lossy(&response);
    Ok(text.starts_with("HTTP/1.1 200") && text.contains("\"status\":\"ready\""))
}

pub struct WsClient {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pending: VecDeque<Value>,
    next_id: u64,
}

impl WsClient {
    pub async fn connect(url: &str, secret: &str) -> Self {
        let separator = if url.contains('?') { '&' } else { '?' };
        let url = format!("{url}{separator}server-key={secret}");
        let (socket, _response) = timeout(TEST_TIMEOUT, tokio_tungstenite::connect_async(url))
            .await
            .expect("WS connect timed out")
            .expect("WS connect failed");
        Self {
            socket,
            pending: VecDeque::new(),
            next_id: 1,
        }
    }

    pub async fn send_value(&mut self, message: Value) {
        self.socket
            .send(Message::Text(message.to_string().into()))
            .await
            .expect("WS send failed");
    }

    pub async fn send_request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send_value(json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params
        }))
        .await;
        id
    }

    pub async fn recv(&mut self) -> Value {
        if let Some(value) = self.pending.pop_front() {
            return value;
        }
        loop {
            let message = timeout(TEST_TIMEOUT, self.socket.next())
                .await
                .expect("WS receive timed out")
                .expect("WS stream ended");
            match message.expect("WS read error") {
                Message::Text(text) => {
                    return serde_json::from_str(text.as_str())
                        .unwrap_or_else(|error| panic!("invalid WS JSON {text:?}: {error}"));
                }
                Message::Ping(payload) => {
                    self.socket
                        .send(Message::Pong(payload))
                        .await
                        .expect("WS pong failed");
                }
                Message::Close(frame) => panic!("WS closed while awaiting a message: {frame:?}"),
                other => panic!("unexpected WS message: {other:?}"),
            }
        }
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
            panic!("unexpected buffered WS input: {:?}", self.pending);
        }
        match timeout(Duration::from_millis(120), self.socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => panic!("unexpected WS text: {text}"),
            Ok(Some(Ok(Message::Ping(payload)))) => {
                self.socket
                    .send(Message::Pong(payload))
                    .await
                    .expect("WS pong failed");
            }
            Ok(Some(Ok(Message::Close(frame)))) => panic!("WS closed unexpectedly: {frame:?}"),
            Ok(Some(Err(error))) => panic!("WS read error: {error}"),
            Ok(None) | Ok(Some(Ok(_))) | Err(_) => {}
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
        request["params"]["_meta"]["clientIdentifier"] = json!("qidi-mobile");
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

    pub async fn connect_initialized(url: &str, secret: &str, agent: &mut FakeAgent) -> Self {
        let mut client = Self::connect(url, secret).await;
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

    pub async fn wait_closed(&mut self) {
        let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
        loop {
            let remaining = deadline
                .checked_duration_since(tokio::time::Instant::now())
                .expect("WS close timed out");
            let message = timeout(remaining, self.socket.next())
                .await
                .expect("WS close timed out");
            let Some(message) = message else {
                return;
            };
            let message = match message {
                Ok(message) => message,
                Err(tokio_tungstenite::tungstenite::Error::Protocol(
                    tokio_tungstenite::tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                )) => return,
                Err(error) => {
                    panic!("WS read error while waiting for close: {error:?}");
                }
            };
            match message {
                Message::Close(_) => return,
                Message::Ping(payload) => {
                    self.socket
                        .send(Message::Pong(payload))
                        .await
                        .expect("WS pong failed");
                }
                Message::Text(_) => {}
                other => panic!("unexpected WS message while waiting for close: {other:?}"),
            }
        }
    }
}

pub fn mobile_registration() -> ClientCapabilities {
    ClientCapabilities {
        terminal: false,
        fs_read: false,
        fs_write: false,
        ..ClientCapabilities::default()
    }
}
