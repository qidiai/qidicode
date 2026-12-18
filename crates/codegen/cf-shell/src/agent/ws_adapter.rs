//! Leader-attached WebSocket transport.
//!
//! Attach mode is deliberately a transport only: it never takes the leader
//! lock, creates an [`MvpAgent`](crate::agent::MvpAgent), or spawns a leader.
//! Every authenticated WebSocket gets its own bounded leader client so request
//! IDs, subscriptions and disconnect handling remain isolated per phone.

use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::agent::server::{
    KEEPALIVE_INTERVAL_SECS, MAX_BUFFER_SIZE, ServerConfig, WsBackend, WsServerState, WsTransport,
    normalize_mobile_ext_frame,
};
use crate::agent::server_backpressure::PongWatchdog;
use crate::leader::{
    BoundedLeaderClient, ClientCapabilities, ClientMode, DisconnectReason, LeaderClient,
    LeaderClientPolicy, LeaderRegistration,
};

const MOBILE_CLIENT_TYPE: &str = "qidi-mobile";
const MOBILE_CLIENT_MODE: ClientMode = ClientMode::Stdio;

/// Leader connection and per-socket client policy for attached serve.
pub struct LeaderAttachment {
    pub socket_path: PathBuf,
    pub client_policy: LeaderClientPolicy,
}

/// Run `qidi agent serve --attach`.
///
/// A long-lived control registration proves that the existing leader
/// advertises `session_hub_v1`, drives `/ready`, and keeps the adapter's leader
/// connection alive. Data WebSockets never share that registration.
pub async fn run_ws_adapter(
    config: ServerConfig,
    attachment: LeaderAttachment,
) -> anyhow::Result<()> {
    let transport = WsTransport::new(config.clone())?;
    if transport.is_shutdown() {
        return Ok(());
    }

    let shutdown = transport.shutdown().clone();
    let ready = Arc::new(AtomicBool::new(false));
    let control = tokio::select! {
        biased;
        _ = shutdown.cancelled() => return Ok(()),
        result = LeaderClient::connect(
            attachment.socket_path.clone(),
            "qidi-mobile-serve-control",
            ClientMode::Stdio,
            ClientCapabilities::default(),
        ) => result.map_err(|error| anyhow::anyhow!(
            "serve --attach: cannot connect to existing leader at {}: {error}",
            attachment.socket_path.display()
        ))?,
    };
    if let Err(error) = ensure_session_hub_v1(control.registration()) {
        control.cancel();
        return Err(error);
    }
    ready.store(true, Ordering::SeqCst);
    info!(
        socket = %attachment.socket_path.display(),
        "Attached to session-hub leader; /ready is 200"
    );

    let mut control_disconnect = control.disconnect_reason();
    let control_task: JoinHandle<()> = {
        let shutdown = shutdown.clone();
        let ready = ready.clone();
        tokio::spawn(async move {
            let mut control = control;
            // The control client has an unbounded ACP queue. Continuously drain
            // unsolicited traffic so machine-wide/version-mismatch messages
            // cannot accumulate while this registration only supervises ready.
            let reason = loop {
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break None,
                    reason = wait_for_disconnect(&mut control_disconnect) => break Some(reason),
                    message = control.recv() => {
                        if message.is_none() {
                            warn!("Leader control registration ACP stream ended");
                            break Some(DisconnectReason::ConnectionLost);
                        }
                    }
                }
            };
            // Shutdown closes only this adapter-owned registration. It never
            // sends a leader stop command or touches the leader's lock/PID.
            control.cancel();
            ready.store(false, Ordering::SeqCst);
            if let Some(reason) = reason {
                warn!(
                    ?reason,
                    "Leader control registration disconnected; stopping attached WebSocket transport"
                );
                shutdown.cancel();
            }
        })
    };

    let listener = match tokio::net::TcpListener::bind(config.bind_addr).await {
        Ok(listener) => listener,
        Err(error) => {
            shutdown.cancel();
            let _ = control_task.await;
            return Err(error.into());
        }
    };

    let backend = AttachBackend {
        attachment: Arc::new(attachment),
    };
    let result = transport.serve(listener, ready, backend).await;
    // Also releases the control registration when the listener exits with an
    // error rather than through the normal shutdown token.
    shutdown.cancel();
    let _ = control_task.await;
    result
}

fn ensure_session_hub_v1(registration: &LeaderRegistration) -> anyhow::Result<()> {
    let capabilities = registration.leader_capabilities.as_ref().ok_or_else(|| {
        anyhow::anyhow!(
            "serve --attach: existing leader does not advertise capabilities; session_hub_v1 is required"
        )
    })?;
    if !capabilities.session_hub_v1 {
        anyhow::bail!(
            "serve --attach: existing leader does not advertise session_hub_v1; upgrade the leader before attaching"
        );
    }
    Ok(())
}

struct AttachBackend {
    attachment: Arc<LeaderAttachment>,
}

impl WsBackend for AttachBackend {
    fn handle_connection<'a>(
        &'a self,
        ws: WebSocket,
        state: Arc<WsServerState>,
        peer_addr: SocketAddr,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(handle_attach_connection(
            ws,
            state,
            peer_addr,
            self.attachment.clone(),
        ))
    }
}

/// Data clients are pure ACP transports. In particular, do not copy launch
/// policy into registration: yolo/auto/model belong to the machine leader.
fn mobile_client_capabilities() -> ClientCapabilities {
    ClientCapabilities {
        yolo_mode: false,
        auto_mode: false,
        default_model: None,
        client_version: None,
        code_nav_enabled: false,
        terminal: false,
        fs_read: false,
        fs_write: false,
    }
}

fn client_policy(attachment: &LeaderAttachment) -> LeaderClientPolicy {
    // Rebuild instead of requiring `LeaderClientPolicy: Clone`; the frozen API
    // only promises the three fields, and each WebSocket owns an independent
    // policy value.
    LeaderClientPolicy {
        inbound_capacity: attachment.client_policy.inbound_capacity,
        outbound_capacity: attachment.client_policy.outbound_capacity,
        write_timeout: attachment.client_policy.write_timeout,
    }
}

async fn handle_attach_connection(
    ws: WebSocket,
    state: Arc<WsServerState>,
    peer_addr: SocketAddr,
    attachment: Arc<LeaderAttachment>,
) {
    let connection_id = state.next_connection_id();
    let policy = state.policy;
    let shutdown = state.shutdown.clone();
    info!(connection_id, %peer_addr, "New attached WebSocket connection");

    let connect = LeaderClient::connect_bounded(
        attachment.socket_path.clone(),
        MOBILE_CLIENT_TYPE,
        MOBILE_CLIENT_MODE,
        mobile_client_capabilities(),
        client_policy(&attachment),
    );
    let client = tokio::select! {
        biased;
        _ = shutdown.cancelled() => return,
        result = connect => match result {
            Ok(client) => client,
            Err(error) => {
                warn!(
                    connection_id,
                    peer_addr = %peer_addr,
                    %error,
                    "Closing WebSocket: failed to register bounded leader client"
                );
                return;
            }
        },
    };
    if let Err(error) = ensure_session_hub_v1(client.registration()) {
        warn!(
            connection_id,
            peer_addr = %peer_addr,
            %error,
            "Closing WebSocket: leader registration does not support the session hub"
        );
        return;
    }
    let leader_client_id = client.registration().client_id;
    info!(
        connection_id,
        leader_client_id,
        peer_addr = %peer_addr,
        "WebSocket registered as an independent Stdio leader client"
    );

    let (mut ws_write, mut ws_read) = ws.split();
    let (to_leader_tx, mut to_leader_rx) = mpsc::channel::<String>(policy.channel_capacity);
    let (from_leader_tx, mut from_leader_rx) = mpsc::channel::<String>(policy.channel_capacity);
    let watchdog = PongWatchdog::new(policy.pong_timeout);

    // The bridge is the sole owner of the bounded client. Aborting it on any
    // socket teardown drops this guard, which cancels the leader registration.
    let bridge_shutdown = shutdown.clone();
    let mut bridge_task = tokio::spawn(async move {
        let mut client = CancelOnDrop::new(client);
        let mut disconnect = client.as_ref().disconnect_reason();
        loop {
            let event = tokio::select! {
                _ = bridge_shutdown.cancelled() => LeaderBridgeEvent::Shutdown,
                reason = wait_for_disconnect(&mut disconnect) => {
                    LeaderBridgeEvent::Disconnected(reason)
                }
                message = to_leader_rx.recv() => match message {
                    Some(message) => LeaderBridgeEvent::Inbound(message),
                    None => LeaderBridgeEvent::InboundClosed,
                },
                message = client.as_mut().recv() => LeaderBridgeEvent::Outbound(message),
            };

            match event {
                LeaderBridgeEvent::Shutdown => break,
                LeaderBridgeEvent::Disconnected(reason) => {
                    warn!(
                        connection_id,
                        leader_client_id,
                        ?reason,
                        "Closing WebSocket: leader disconnected"
                    );
                    break;
                }
                LeaderBridgeEvent::InboundClosed => break,
                LeaderBridgeEvent::Inbound(payload) => {
                    match tokio::time::timeout(policy.write_timeout, client.as_mut().send(payload))
                        .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            warn!(
                                connection_id,
                                leader_client_id,
                                %error,
                                "Closing WebSocket: bounded leader send failed"
                            );
                            break;
                        }
                        Err(_) => {
                            warn!(
                                connection_id,
                                leader_client_id,
                                timeout_secs = policy.write_timeout.as_secs_f64(),
                                "Closing WebSocket: bounded leader send timed out"
                            );
                            break;
                        }
                    }
                }
                LeaderBridgeEvent::Outbound(Some(payload)) => {
                    match tokio::time::timeout(policy.write_timeout, from_leader_tx.send(payload))
                        .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(_)) => break,
                        Err(_) => {
                            warn!(
                                connection_id,
                                leader_client_id,
                                capacity = policy.channel_capacity,
                                timeout_secs = policy.write_timeout.as_secs_f64(),
                                "Closing WebSocket: leader→WS queue send timed out (slow client)"
                            );
                            break;
                        }
                    }
                }
                LeaderBridgeEvent::Outbound(None) => {
                    warn!(
                        connection_id,
                        leader_client_id, "Closing WebSocket: leader client stream ended"
                    );
                    break;
                }
            }
        }
    });

    let read_watchdog = watchdog.clone();
    let read_shutdown = shutdown.clone();
    let mut read_task = tokio::spawn(async move {
        loop {
            let next = tokio::select! {
                biased;
                _ = read_shutdown.cancelled() => break,
                next = ws_read.next() => next,
            };
            let Some(message) = next else { break };
            match message {
                Ok(Message::Text(text)) => {
                    if text.len() > MAX_BUFFER_SIZE {
                        warn!(
                            connection_id,
                            peer_addr = %peer_addr,
                            bytes = text.len(),
                            limit = MAX_BUFFER_SIZE,
                            "Closing WebSocket: text frame exceeds the size limit"
                        );
                        break;
                    }
                    let text: &str = text.as_ref();
                    let trimmed = text.trim_end_matches(['\r', '\n']);
                    if trimmed == "ping" || trimmed.is_empty() {
                        continue;
                    }
                    let normalized = normalize_mobile_ext_frame(trimmed).into_owned();
                    if let Err(reason) =
                        enqueue_for_leader(&to_leader_tx, normalized, policy.write_timeout).await
                    {
                        warn!(
                            connection_id,
                            peer_addr = %peer_addr,
                            reason,
                            "Closing WebSocket: leader ingress queue send failed"
                        );
                        break;
                    }
                }
                Ok(Message::Binary(binary)) => {
                    if binary.len() > MAX_BUFFER_SIZE {
                        warn!(
                            connection_id,
                            peer_addr = %peer_addr,
                            bytes = binary.len(),
                            limit = MAX_BUFFER_SIZE,
                            "Closing WebSocket: binary frame exceeds the size limit"
                        );
                        break;
                    }
                    if let Ok(text) = std::str::from_utf8(&binary) {
                        let trimmed = text.trim_end_matches(['\r', '\n']);
                        if trimmed == "ping" || trimmed.is_empty() {
                            continue;
                        }
                        let normalized = normalize_mobile_ext_frame(trimmed).into_owned();
                        if let Err(reason) =
                            enqueue_for_leader(&to_leader_tx, normalized, policy.write_timeout)
                                .await
                        {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                reason,
                                "Closing WebSocket: leader ingress queue send failed"
                            );
                            break;
                        }
                    }
                }
                Ok(Message::Close(frame)) => {
                    if let Some(frame) = frame {
                        info!(
                            connection_id,
                            peer_addr = %peer_addr,
                            code = frame.code.to_string(),
                            reason = %frame.reason,
                            "WebSocket close frame received"
                        );
                    }
                    break;
                }
                Ok(Message::Pong(_)) => read_watchdog.record_pong(),
                Ok(Message::Ping(_)) => {}
                Err(error) => {
                    warn!(
                        connection_id,
                        peer_addr = %peer_addr,
                        %error,
                        "WebSocket read error"
                    );
                    break;
                }
            }
        }
    });

    let write_shutdown = shutdown.clone();
    let mut write_task = tokio::spawn(async move {
        let tick_period = Duration::from_secs(KEEPALIVE_INTERVAL_SECS).min(policy.pong_timeout);
        let mut keepalive = tokio::time::interval(tick_period);
        loop {
            tokio::select! {
                _ = write_shutdown.cancelled() => break,
                message = from_leader_rx.recv() => {
                    let Some(message) = message else { break };
                    match tokio::time::timeout(
                        policy.write_timeout,
                        ws_write.send(Message::Text(message.into())),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                %error,
                                "Closing WebSocket: write failed"
                            );
                            break;
                        }
                        Err(_) => {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                timeout_secs = policy.write_timeout.as_secs_f64(),
                                "Closing WebSocket: write timed out"
                            );
                            break;
                        }
                    }
                }
                _ = keepalive.tick() => {
                    if watchdog.is_timed_out() {
                        warn!(
                            connection_id,
                            peer_addr = %peer_addr,
                            timeout_secs = watchdog.timeout().as_secs_f64(),
                            "Closing WebSocket: no pong before the pong timeout (dead peer)"
                        );
                        break;
                    }
                    match tokio::time::timeout(
                        policy.write_timeout,
                        ws_write.send(Message::Ping(vec![].into())),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                %error,
                                "Closing WebSocket: keepalive write failed"
                            );
                            break;
                        }
                        Err(_) => {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                timeout_secs = policy.write_timeout.as_secs_f64(),
                                "Closing WebSocket: keepalive write timed out"
                            );
                            break;
                        }
                    }
                }
            }
        }
    });

    tokio::select! {
        _ = &mut read_task => {
            write_task.abort();
            bridge_task.abort();
        }
        _ = &mut write_task => {
            read_task.abort();
            bridge_task.abort();
        }
        _ = &mut bridge_task => {
            read_task.abort();
            write_task.abort();
        }
        _ = shutdown.cancelled() => {
            read_task.abort();
            write_task.abort();
            bridge_task.abort();
        }
    }

    info!(connection_id, leader_client_id, %peer_addr, "Attached WebSocket connection ended");
}

enum LeaderBridgeEvent {
    Inbound(String),
    InboundClosed,
    Outbound(Option<String>),
    Disconnected(DisconnectReason),
    Shutdown,
}

struct CancelOnDrop(Option<BoundedLeaderClient>);

impl CancelOnDrop {
    fn new(client: BoundedLeaderClient) -> Self {
        Self(Some(client))
    }

    fn as_ref(&self) -> &BoundedLeaderClient {
        self.0
            .as_ref()
            .unwrap_or_else(|| unreachable!("leader client is present until drop"))
    }

    fn as_mut(&mut self) -> &mut BoundedLeaderClient {
        self.0
            .as_mut()
            .unwrap_or_else(|| unreachable!("leader client is present until drop"))
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(client) = self.0.take() {
            client.cancel();
        }
    }
}

async fn wait_for_disconnect(
    disconnect: &mut watch::Receiver<DisconnectReason>,
) -> DisconnectReason {
    loop {
        let reason = disconnect.borrow().clone();
        if reason != DisconnectReason::Connected {
            return reason;
        }
        if disconnect.changed().await.is_err() {
            return DisconnectReason::ConnectionLost;
        }
    }
}

async fn enqueue_for_leader(
    tx: &mpsc::Sender<String>,
    message: String,
    write_timeout: Duration,
) -> Result<(), &'static str> {
    match tokio::time::timeout(write_timeout, tx.send(message)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err("closed"),
        Err(_) => Err("timeout"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::server_backpressure::BackpressurePolicy;

    #[test]
    fn mobile_data_clients_register_as_stdio_without_policy_overrides() {
        assert_eq!(MOBILE_CLIENT_TYPE, "qidi-mobile");
        assert_eq!(MOBILE_CLIENT_MODE, ClientMode::Stdio);
        let capabilities = mobile_client_capabilities();
        assert!(!capabilities.yolo_mode);
        assert!(!capabilities.auto_mode);
        assert_eq!(capabilities.default_model, None);
        assert!(!capabilities.terminal);
        assert!(!capabilities.fs_read);
        assert!(!capabilities.fs_write);
    }

    #[test]
    fn attach_rejects_a_leader_without_capability_metadata() {
        let registration = LeaderRegistration {
            client_id: 1,
            leader_protocol_version: None,
            leader_binary_version: None,
            leader_capabilities: None,
        };
        assert!(ensure_session_hub_v1(&registration).is_err());
    }

    #[test]
    fn each_websocket_receives_the_attachment_policy() {
        let attachment = LeaderAttachment {
            socket_path: PathBuf::from("/tmp/test-leader.sock"),
            client_policy: LeaderClientPolicy {
                inbound_capacity: 7,
                outbound_capacity: 9,
                write_timeout: Duration::from_millis(123),
            },
        };

        let policy = client_policy(&attachment);
        assert_eq!(policy.inbound_capacity, 7);
        assert_eq!(policy.outbound_capacity, 9);
        assert_eq!(policy.write_timeout, Duration::from_millis(123));
    }

    #[test]
    fn websocket_policy_uses_validated_server_capacities() {
        let policy =
            BackpressurePolicy::sanitize(11, Duration::from_secs(2), Duration::from_secs(6));
        assert_eq!(policy.channel_capacity, 11);
        assert_eq!(policy.write_timeout, Duration::from_secs(2));
        assert_eq!(policy.pong_timeout, Duration::from_secs(6));
    }
}
