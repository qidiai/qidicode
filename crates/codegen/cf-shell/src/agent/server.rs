//! WebSocket server for remote agent connections.
//!
//! This module provides a WebSocket server that allows remote TUI clients to
//! connect to a qidi agent running on a different machine.
//!
//! The agent persists across WebSocket reconnections: a single MvpAgent instance
//! is created once at startup and reused for all subsequent connections. This
//! ensures that session actors (and any in-flight prompts) survive client
//! disconnects — when a client reconnects and loads an existing session, ongoing
//! work continues to stream to the new connection.
//!
//! Lifecycle (T2b2a): `run_agent_server` takes a single-instance
//! [`LeaderLock`] for the configured QIDI_HOME + WS URL, eagerly starts the
//! persistent agent thread, exposes `/health` (liveness) and `/ready`
//! (agent-ready) probes, and drains on Ctrl+C / SIGTERM instead of dying
//! abruptly.

use std::cell::RefCell;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        ConnectInfo, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header, header::ORIGIN},
    response::{IntoResponse, Response},
    routing::get,
};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, simplex};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio::time::Duration;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use agent_client_protocol as acp;
use cf_acp_lib::{
    AcpAgentGatewayReceiver as GatewayReceiver, AcpAgentGatewaySender as GatewaySender,
    AcpClientMessage, LineBufferedRead, client_message_effective_method,
};

use crate::agent::client_capabilities::{MobileClientCapabilities, MobileClientCapabilitiesState};
use crate::agent::config::{Config as AgentConfig, ModelEntry};
use crate::agent::device_store::{DeviceStore, default_device_store_path};
use crate::agent::models::{ModelFetchAuth, prefetch_models_blocking};
use crate::agent::mvp_agent::MvpAgent;
use crate::agent::pairing_store::{
    PairAttemptLimiter, PairError, PairingStore, default_pairing_store_path, is_well_formed_code,
};
use crate::agent::server_backpressure::{
    BackpressurePolicy, DEFAULT_CHANNEL_CAPACITY, DEFAULT_PONG_TIMEOUT, DEFAULT_WRITE_TIMEOUT,
    PongWatchdog,
};
use crate::agent::server_security::{
    AuthDecision, AuthGrant, AuthRateLimiter, DEFAULT_MAX_CONNECTIONS, OriginPolicy, authorize,
    candidate_token, validate_secret,
};
use crate::leader::LeaderLock;

use indexmap::IndexMap;

/// The relay destination for one WebSocket connection.
///
/// Carries the connection identity so a late failure of an **old** connection
/// cannot clear the destination that already belongs to a newer one.
#[derive(Clone)]
struct RelayConnection {
    id: u64,
    tx: mpsc::UnboundedSender<AcpClientMessage>,
}

/// Swappable destination for the relay task.
///
/// Points at the current ACP connection's gateway sender. When no client is
/// connected, the value is `None` and outbound messages are silently dropped
/// (matching the old behaviour where the gateway channel's receiver was simply
/// gone).
type RelayDest = Rc<RefCell<Option<RelayConnection>>>;

/// Clear the relay destination, but only when it still belongs to
/// `connection_id`.
///
/// Returns `true` when the destination was cleared. The identity check prevents
/// an evicted or disconnected connection from discarding the destination of the
/// connection that replaced it.
fn clear_relay_dest_if_current(relay_dest: &RelayDest, connection_id: u64) -> bool {
    let mut dest = relay_dest.borrow_mut();
    if dest
        .as_ref()
        .is_some_and(|connection| connection.id == connection_id)
    {
        *dest = None;
        true
    } else {
        false
    }
}

/// Monotonic allocator for WebSocket connection identities.
#[derive(Debug, Default)]
struct ConnectionIds {
    next: AtomicU64,
}

impl ConnectionIds {
    pub(crate) fn next_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }
}

/// Maximum message size accepted on the WebSocket transport (and the in-memory
/// ACP buffer bridging it to the agent).
///
/// Keep aligned with the leader IPC frame limit (`leader::protocol`) and the
/// ACP line reader limit (`cf-acp-lib::line_reader`), both 64MB. The mobile
/// client allows 20MB of image attachments (or 25MB of audio) as raw bytes;
/// base64 expansion in `session/prompt` turns that into ~28MB (images) or
/// ~33MB (audio), plus JSON framing, which exceeds the old 8MB ceiling.
pub(crate) const MAX_BUFFER_SIZE: usize = 64 * 1024 * 1024;
pub(crate) const KEEPALIVE_INTERVAL_SECS: u64 = 15;

/// Configuration for the agent WebSocket server.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Address to bind the server to
    pub bind_addr: SocketAddr,
    /// Legacy shared secret for client authentication (min 32 bytes).
    ///
    /// Never generated automatically and never logged. With device tokens
    /// enrolled this is only the escape hatch (see [`Self::allow_legacy_secret`]).
    pub secret: String,
    /// Path of the per-device token table (`--device-store`).
    ///
    /// Defaults to `<QIDI_HOME>/agent_devices.json`.
    pub device_store_path: std::path::PathBuf,
    /// Path of the one-time pairing-code table (`--pairing-store`).
    ///
    /// Defaults to `<QIDI_HOME>/agent_pairing.json`, the file
    /// `qidi agent pairing create` writes. Re-read whenever it changes on disk,
    /// so a freshly minted code works without restarting the server.
    pub pairing_store_path: std::path::PathBuf,
    /// Whether an unmatched credential may fall back to [`Self::secret`].
    ///
    /// `false` (`--no-legacy-secret`) restricts authentication to device
    /// tokens.
    pub allow_legacy_secret: bool,
    /// Additional browser origins allowed by the `Origin` allow-list.
    ///
    /// A missing `Origin` (non-browser client) and the Android WebView origin
    /// are always accepted; everything else must be listed here.
    pub allowed_origins: Vec<String>,
    /// Maximum number of concurrent WebSocket connections.
    pub max_connections: usize,
    /// Depth of the bounded WS↔agent queues (`--channel-capacity`).
    ///
    /// `0` is invalid and falls back to [`DEFAULT_CHANNEL_CAPACITY`].
    pub channel_capacity: usize,
    /// Timeout for a single queue send / WebSocket write (`--write-timeout-secs`).
    ///
    /// `0` is invalid and falls back to [`DEFAULT_WRITE_TIMEOUT`].
    pub write_timeout: Duration,
    /// Deadline for a `Pong` reply to a keepalive ping (`--pong-timeout-secs`).
    ///
    /// `0` is invalid and falls back to [`DEFAULT_PONG_TIMEOUT`].
    pub pong_timeout: Duration,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 2419)),
            secret: String::new(),
            device_store_path: default_device_store_path(),
            pairing_store_path: default_pairing_store_path(),
            allow_legacy_secret: true,
            allowed_origins: Vec::new(),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            pong_timeout: DEFAULT_PONG_TIMEOUT,
        }
    }
}

/// Shared state for the WebSocket transport.
///
/// Authentication, origin gating, connection limits, probes and shutdown are
/// identical for direct serve and leader-attached serve. Only the per-socket
/// backend differs; [`WsBackend`] keeps that policy boundary explicit.
pub(crate) struct WsServerState {
    /// Legacy shared secret (the escape hatch, see [`WsServerState::allow_legacy_secret`]).
    legacy_secret: String,
    /// Whether [`Self::legacy_secret`] may authenticate a connection.
    allow_legacy_secret: bool,
    /// Per-device token table; re-read whenever the file changes on disk.
    device_store: DeviceStore,
    /// One-time pairing codes for `POST /pair`; same mtime re-read policy.
    pairing_store: PairingStore,
    /// Per-source-IP attempt budget for `POST /pair` (in-memory only).
    pair_limiter: PairAttemptLimiter,
    /// Browser origin allow-list, evaluated before authentication.
    origin_policy: OriginPolicy,
    /// Per-source failed-auth throttling (in-memory only).
    auth_limiter: AuthRateLimiter,
    /// Connection slots; a permit is held for the lifetime of the WebSocket.
    connection_slots: Arc<Semaphore>,
    /// Configured connection cap (for diagnostics only).
    max_connections: usize,
    /// Validated queue capacity, write timeout and pong deadline.
    pub(crate) policy: BackpressurePolicy,
    /// Monotonic WebSocket connection identity source.
    connection_ids: ConnectionIds,
    /// `true` while the selected backend is ready; read by `GET /ready`.
    ready: Arc<AtomicBool>,
    /// Fires when the process is asked to stop; drains every live connection.
    pub(crate) shutdown: CancellationToken,
    /// Direct-agent or leader-attached connection implementation.
    backend: Arc<dyn WsBackend>,
}

impl WsServerState {
    pub(crate) fn next_connection_id(&self) -> u64 {
        self.connection_ids.next_id()
    }
}

/// Per-WebSocket backend selected by the serve mode.
pub(crate) trait WsBackend: Send + Sync + 'static {
    fn handle_connection<'a>(
        &'a self,
        ws: WebSocket,
        state: Arc<WsServerState>,
        peer_addr: SocketAddr,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// Direct serve backend: registers each socket with the persistent agent
/// thread. The agent, relay and mobile capability filter remain direct-only.
struct DirectBackend {
    agent_conn_tx: mpsc::Sender<NewConnectionChannels>,
}

impl WsBackend for DirectBackend {
    fn handle_connection<'a>(
        &'a self,
        ws: WebSocket,
        state: Arc<WsServerState>,
        peer_addr: SocketAddr,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(handle_direct_connection(
            ws,
            state,
            peer_addr,
            self.agent_conn_tx.clone(),
        ))
    }
}

/// Channels bridging a single WebSocket connection to the agent thread.
struct NewConnectionChannels {
    /// Identity of the WebSocket connection that owns these channels.
    connection_id: u64,
    from_ws_rx: mpsc::Receiver<String>,
    to_ws_tx: mpsc::Sender<String>,
    /// Fires when the connection must be torn down from the agent side (for
    /// example when the agent→WS queue overflows because the client is slow).
    evict: CancellationToken,
    /// Capabilities declared by this connection's initialize request. `None`
    /// preserves the legacy allow-all behaviour.
    mobile_capabilities: MobileClientCapabilitiesState,
}

/// Query parameters for WebSocket connection.
#[derive(Debug, serde::Deserialize, Default)]
pub struct WsQueryParams {
    #[serde(rename = "server-key")]
    pub server_key: Option<String>,
}

/// Extract the credential a request presented: `Authorization: Bearer …` or
/// the `?server-key=` query parameter.
///
/// The value is never logged, at any level.
fn supplied_token<'a>(headers: &'a HeaderMap, query: &'a WsQueryParams) -> Option<&'a str> {
    candidate_token(
        headers
            .get("authorization")
            .and_then(|value| value.to_str().ok()),
        query.server_key.as_deref(),
    )
}

/// `GET /health` handler — liveness only.
async fn health_handler() -> Response {
    health_response()
}

/// `GET /ready` handler — reports whether the selected backend is usable.
async fn ready_handler(State(state): State<Arc<WsServerState>>) -> Response {
    readiness_response(state.ready.load(Ordering::SeqCst))
}

/// Liveness body.
///
/// Deliberately generic: an unauthenticated probe must not reveal the secret,
/// a filesystem path, the model, a session or any connection detail.
fn health_response() -> Response {
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" }))).into_response()
}

/// Readiness body: `200 {"status":"ready"}` once the selected backend is ready,
/// `503 {"status":"starting"}` while it is still booting (or after it died).
fn readiness_response(ready: bool) -> Response {
    if ready {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "status": "ready" })),
        )
            .into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "status": "starting" })),
        )
            .into_response()
    }
}

// ---------------------------------------------------------------------------
// POST /pair — one-time code → device token (I4-A2 §1.3)
// ---------------------------------------------------------------------------

/// Methods advertised by the `/pair` preflight response.
const PAIR_ALLOWED_METHODS: &str = "POST, OPTIONS";

/// Request headers advertised by the `/pair` preflight response.
const PAIR_ALLOWED_HEADERS: &str = "content-type";

/// Request body of `POST /pair`.
#[derive(Debug, serde::Deserialize)]
struct PairRequest {
    /// One-time code printed by `qidi agent pairing create`.
    code: String,
    /// Optional device label; falls back to the `--device-name` hint.
    #[serde(default, rename = "deviceName")]
    device_name: Option<String>,
}

/// Attach the CORS headers every `/pair` response carries.
///
/// The phone runs from `file://`, an Android WebView asset origin, or a random
/// dev-server port, so the endpoint is open to any origin. It carries no
/// ambient credential: the one-time code in the body is the whole
/// authorization, so `*` cannot be abused by a drive-by page (it would have to
/// already know the code).
fn pair_with_cors(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(PAIR_ALLOWED_METHODS),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(PAIR_ALLOWED_HEADERS),
    );
    // The success body contains a device token; never let a browser or proxy
    // cache it.
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A `/pair` response with a JSON body.
fn pair_json(status: StatusCode, body: serde_json::Value) -> Response {
    pair_with_cors((status, Json(body)).into_response())
}

/// A `/pair` failure body: `{"error": "<stable code>"}`.
fn pair_error(status: StatusCode, code: &'static str) -> Response {
    pair_json(status, serde_json::json!({ "error": code }))
}

/// `OPTIONS /pair` — CORS preflight (`204`, no body).
async fn pair_options_handler() -> Response {
    pair_with_cors(StatusCode::NO_CONTENT.into_response())
}

/// `POST /pair` — trade a one-time code for a device token.
///
/// Status codes are frozen in `docs/mobile/i4-a2-pairing-keystore.md` §1.3:
/// `200 {token, deviceId}`, `400 invalid_request`, `401
/// invalid_or_expired_code` (unknown/expired/used are indistinguishable), `429
/// rate_limited`, `500 pairing_failed` (device table unwritable — the code is
/// not consumed, so the phone may retry).
///
/// Neither the code nor the token is ever logged: the success line carries the
/// device id and the pairing row id, the failure lines the peer address.
async fn pair_handler(
    State(state): State<Arc<WsServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Response {
    // 1. Attempt budget before anything else: `/pair` is the code-guessing
    //    surface, so an exhausted source learns nothing about the code.
    if !state.pair_limiter.allow(&addr.ip()) {
        warn!(
            "Rejected pairing attempt from {}: too many attempts (5 per 60s)",
            addr
        );
        return pair_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    }

    // 2. Shape of the request. `Content-Type` is not enforced (a phone sending
    //    `text/plain` still parses), but the body must be the frozen JSON.
    let request: PairRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return pair_error(StatusCode::BAD_REQUEST, "invalid_request"),
    };
    let code = request.code.trim();
    if !is_well_formed_code(code) {
        return pair_error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let device_name = request
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());

    // 3. Validate + enroll + consume. `redeem` writes the device row before it
    //    stamps the code, so a failing device table leaves the code usable.
    match state
        .pairing_store
        .redeem(code, device_name, &state.device_store)
    {
        Ok(redeemed) => {
            info!(
                "Pairing code redeemed from {}: device_id={} pairing_id={}",
                addr, redeemed.device.id, redeemed.pairing_id
            );
            pair_json(
                StatusCode::OK,
                serde_json::json!({
                    "token": redeemed.token,
                    "deviceId": redeemed.device.id,
                }),
            )
        }
        Err(PairError::InvalidOrExpired) => {
            warn!(
                "Rejected pairing attempt from {}: unknown, expired or already used code",
                addr
            );
            pair_error(StatusCode::UNAUTHORIZED, "invalid_or_expired_code")
        }
        Err(error) => {
            // Never echoed to the client (it names a filesystem path) and never
            // contains code material — only paths and OS errors.
            error!("Pairing failed for {}: {}", addr, error);
            pair_error(StatusCode::INTERNAL_SERVER_ERROR, "pairing_failed")
        }
    }
}

/// WebSocket upgrade handler with origin gating, auth throttling and a
/// connection cap.
///
/// Order matters: the `Origin` check runs first so a rejected origin never
/// reaches the authentication branch (and cannot consume the failure budget).
async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<WsServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<WsQueryParams>,
) -> Response {
    // 1. Origin policy — browsers only. Non-browser clients omit the header.
    let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
    if !state.origin_policy.is_allowed(origin) {
        warn!(
            "Rejected WebSocket upgrade from {}: origin {:?} not allowed",
            addr, origin
        );
        return (StatusCode::FORBIDDEN, "Origin not allowed").into_response();
    }

    // 2. Throttle brute-force attempts from this source. The limiter is keyed by
    // source IP, not SocketAddr: source ports change on every connection, so
    // per-SocketAddr accounting would be trivially bypassed by reconnecting.
    if state.auth_limiter.is_limited(&addr.ip()) {
        warn!(
            "Rejected WebSocket upgrade from {}: too many failed authentication attempts",
            addr
        );
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "Too many failed authentication attempts, retry later",
        )
            .into_response();
    }

    // 3. Authenticate: per-device token first, legacy shared secret as the
    //    opt-out escape hatch. A revoked device is rejected outright — it must
    //    never fall back, or revocation would be unenforceable for a phone that
    //    still knows the old shared secret.
    let decision = authorize(
        supplied_token(&headers, &query),
        &state.device_store,
        Some(&state.legacy_secret),
        state.allow_legacy_secret,
    );
    // Per-connection log context for every downstream `info!`/`warn!`. Only the
    // device id and the digest prefix are ever recorded — never the credential.
    let device_span = match &decision {
        AuthDecision::Granted(AuthGrant::Device(record)) | AuthDecision::RevokedDevice(record) => {
            tracing::info_span!(
                "ws_connection",
                peer = %addr,
                device_id = %record.id,
                token_sha256_prefix = %record.token_sha256_prefix(),
            )
        }
        AuthDecision::Granted(AuthGrant::LegacySecret) => tracing::info_span!(
            "ws_connection",
            peer = %addr,
            device_id = tracing::field::Empty,
            token_sha256_prefix = tracing::field::Empty,
            auth = "legacy-secret",
        ),
        AuthDecision::Denied => tracing::info_span!(
            "ws_connection",
            peer = %addr,
            device_id = tracing::field::Empty,
            token_sha256_prefix = tracing::field::Empty,
            auth = "denied",
        ),
    };
    let grant = match decision {
        AuthDecision::Granted(grant) => grant,
        AuthDecision::RevokedDevice(record) => {
            let failures = state.auth_limiter.record_failure(&addr.ip());
            device_span.in_scope(|| {
                warn!(
                    token_sha256_prefix = %record.token_sha256_prefix(),
                    failures,
                    "Rejected WebSocket upgrade: device is revoked"
                )
            });
            return (
                StatusCode::UNAUTHORIZED,
                "Invalid or missing authorization token",
            )
                .into_response();
        }
        AuthDecision::Denied => {
            let failures = state.auth_limiter.record_failure(&addr.ip());
            warn!(
                "Unauthorized connection attempt from {} (failures={})",
                addr, failures
            );
            return (
                StatusCode::UNAUTHORIZED,
                "Invalid or missing authorization token",
            )
                .into_response();
        }
    };
    state.auth_limiter.record_success(&addr.ip());

    // 4. Reserve a connection slot before upgrading. The permit is moved into
    // the connection task and released when the WebSocket ends (including on
    // panic/abort, since dropping the permit is enough).
    let permit = match state.connection_slots.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            warn!(
                "Rejected WebSocket upgrade from {}: connection limit ({}) reached",
                addr, state.max_connections
            );
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "Too many active connections",
            )
                .into_response();
        }
    };

    match &grant {
        AuthGrant::Device(record) => info!(
            device_id = %record.id,
            token_sha256_prefix = %record.token_sha256_prefix(),
            "Authenticated WebSocket connection from {} (device token)",
            addr
        ),
        AuthGrant::LegacySecret => warn!(
            "Authenticated WebSocket connection from {} with the legacy shared secret; \
             enroll a device token with `qidi agent devices create` and pass --no-legacy-secret",
            addr
        ),
    }
    // Enforce the message size ceiling at the protocol level as well, so a peer
    // cannot make the ws layer buffer unbounded payloads.
    let ws = ws
        .max_message_size(MAX_BUFFER_SIZE)
        .max_frame_size(MAX_BUFFER_SIZE);

    ws.on_upgrade(move |socket| async move {
        use tracing::Instrument as _;

        let _connection_permit = permit;
        let backend = state.backend.clone();
        // Every log line of this connection's lifetime carries the device
        // identity from `device_span`.
        backend
            .handle_connection(socket, state, addr)
            .instrument(device_span)
            .await;
    })
}

/// Handle an authenticated WebSocket connection.
///
/// The persistent agent thread is already running by the time a connection is
/// accepted; this function only registers the connection's channels with it and
/// then shuttles frames until either side ends or the server shuts down.
async fn handle_direct_connection(
    ws: WebSocket,
    state: Arc<WsServerState>,
    peer_addr: SocketAddr,
    agent_conn_tx: mpsc::Sender<NewConnectionChannels>,
) {
    let connection_id = state.next_connection_id();
    let policy = state.policy;
    // Cloned so both directions can bail out when the process is asked to stop.
    let shutdown = state.shutdown.clone();

    info!(connection_id, %peer_addr, "New WebSocket connection");

    let (mut ws_write, mut ws_read) = ws.split();

    // Bounded queues bridging WS <-> Agent thread: neither side may grow memory
    // without limit while the other side is slow.
    let (to_agent_tx, to_agent_rx) = mpsc::channel::<String>(policy.channel_capacity);
    let (from_agent_tx, mut from_agent_rx) = mpsc::channel::<String>(policy.channel_capacity);
    // Fired by the agent side when this connection must be torn down (for
    // example because the client stopped reading).
    let evict = CancellationToken::new();
    // Pong tracking, initialized at connection establishment so a fresh
    // connection is never immediately timed out.
    let watchdog = PongWatchdog::new(policy.pong_timeout);
    // One negotiation state per WebSocket connection. The WS reader updates it
    // before forwarding initialize; the agent-side gateway reads it to gate
    // reverse requests and notifications.
    let mobile_capabilities = MobileClientCapabilitiesState::default();

    // The control-channel sender was installed at startup; just clone it (no
    // lock, no lazy spawn). A closed channel means the agent thread died — the
    // timed send below then fails fast and the connection is dropped.
    let agent_tx = Some(agent_conn_tx);

    // Send new WS channels to the agent thread, bounded by the write timeout. A
    // full control queue means the agent thread is not draining connections; the
    // connection is then dropped immediately so the socket and both channel
    // endpoints are released rather than leaking until the peer gives up.
    if let Err(reason) = deliver_connection_with_timeout(
        agent_tx.as_ref(),
        NewConnectionChannels {
            connection_id,
            from_ws_rx: to_agent_rx,
            to_ws_tx: from_agent_tx,
            evict: evict.clone(),
            mobile_capabilities: mobile_capabilities.clone(),
        },
        policy.write_timeout,
    )
    .await
    {
        warn!(
            connection_id,
            peer_addr = %peer_addr,
            ?reason,
            "Closing WebSocket: failed to register connection with the agent thread"
        );
        return;
    }

    // Task: Read from WS, send to agent thread
    let read_watchdog = watchdog.clone();
    let read_shutdown = shutdown.clone();
    let mobile_capabilities = mobile_capabilities.clone();
    let mut read_task = tokio::spawn(async move {
        loop {
            // Shutdown is checked first: once the server drains, no further
            // client frame may enter the agent queue.
            let next = tokio::select! {
                biased;
                _ = read_shutdown.cancelled() => {
                    info!(
                        connection_id,
                        peer_addr = %peer_addr,
                        "Closing WebSocket: server shutting down"
                    );
                    break;
                }
                next = ws_read.next() => next,
            };
            let Some(msg) = next else { break };
            match msg {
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
                    let text_str: &str = text.as_ref();
                    let trimmed = text_str.trim_end_matches(['\r', '\n']);
                    // Skip browser keepalive pings (non-JSON text)
                    if trimmed == "ping" || trimmed.is_empty() {
                        continue;
                    }
                    update_mobile_capabilities_from_frame(&mobile_capabilities, trimmed);
                    let normalized = normalize_mobile_ext_frame(trimmed).into_owned();
                    if let Err(reason) =
                        enqueue_for_agent(&to_agent_tx, normalized, policy.write_timeout).await
                    {
                        warn!(
                            connection_id,
                            peer_addr = %peer_addr,
                            ?reason,
                            "Closing WebSocket: agent queue send failed"
                        );
                        break;
                    }
                }
                Ok(Message::Binary(bin)) => {
                    if bin.len() > MAX_BUFFER_SIZE {
                        warn!(
                            connection_id,
                            peer_addr = %peer_addr,
                            bytes = bin.len(),
                            limit = MAX_BUFFER_SIZE,
                            "Closing WebSocket: binary frame exceeds the size limit"
                        );
                        break;
                    }
                    if let Ok(s) = std::str::from_utf8(&bin) {
                        let trimmed = s.trim_end_matches(['\r', '\n']);
                        if trimmed == "ping" || trimmed.is_empty() {
                            continue;
                        }
                        update_mobile_capabilities_from_frame(&mobile_capabilities, trimmed);
                        let normalized = normalize_mobile_ext_frame(trimmed).into_owned();
                        if let Err(reason) =
                            enqueue_for_agent(&to_agent_tx, normalized, policy.write_timeout).await
                        {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                ?reason,
                                "Closing WebSocket: agent queue send failed"
                            );
                            break;
                        }
                    }
                }
                Ok(Message::Close(frame)) => {
                    if let Some(f) = frame {
                        info!(
                            connection_id,
                            peer_addr = %peer_addr,
                            code = f.code.to_string(),
                            reason = %f.reason,
                            "WebSocket close frame received"
                        );
                    }
                    break;
                }
                // A pong proves the peer is still alive; `Ping` is answered by
                // the ws layer itself.
                Ok(Message::Pong(_)) => read_watchdog.record_pong(),
                Ok(Message::Ping(_)) => {}
                Err(e) => {
                    warn!(
                        connection_id,
                        peer_addr = %peer_addr,
                        error = ?e,
                        "WebSocket read error"
                    );
                    break;
                }
            }
        }
    });

    // Task: Read from agent thread, send to WS (with keepalive + pong watchdog)
    let write_shutdown = shutdown.clone();
    let mut write_task = tokio::spawn(async move {
        // The pong deadline is only enforced when the tick fires, so the tick
        // period must never exceed it. With the default 45s deadline this is the
        // plain 15s keepalive period; a stricter `--pong-timeout-secs` shortens
        // both the ping cadence and the detection latency accordingly.
        let tick_period = Duration::from_secs(KEEPALIVE_INTERVAL_SECS).min(policy.pong_timeout);
        let mut keepalive = tokio::time::interval(tick_period);

        loop {
            tokio::select! {
                // Not `biased`: the keepalive branch must keep getting polled
                // even while agent output is constantly ready.
                _ = write_shutdown.cancelled() => {
                    info!(
                        connection_id,
                        peer_addr = %peer_addr,
                        "Closing WebSocket: server shutting down"
                    );
                    break;
                }
                maybe_msg = from_agent_rx.recv() => {
                    let Some(msg) = maybe_msg else { break };
                    match tokio::time::timeout(
                        policy.write_timeout,
                        ws_write.send(Message::Text(msg.into())),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                error = %e,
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
                        Ok(Err(e)) => {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                error = %e,
                                "Closing WebSocket: keepalive write failed"
                            );
                            break;
                        }
                        Err(_) => {
                            warn!(
                                connection_id,
                                peer_addr = %peer_addr,
                                "Closing WebSocket: keepalive write timed out"
                            );
                            break;
                        }
                    }
                }
                _ = evict.cancelled() => {
                    warn!(
                        connection_id,
                        peer_addr = %peer_addr,
                        capacity = policy.channel_capacity,
                        "Closing WebSocket: agent→WS queue overflow (slow client)"
                    );
                    break;
                }
            }
        }
    });

    // Wait for either task to complete, then tear down the other one. Aborting
    // the survivor drops its half of the split socket, which closes the
    // underlying TCP connection. Without this, a read-side abort (for example
    // an oversized frame rejected by the message size ceiling) would leave the
    // write task — and the socket — alive indefinitely.
    //
    // A shutdown aborts both halves so the socket is closed before
    // `with_graceful_shutdown` finishes waiting for this connection.
    tokio::select! {
        _ = &mut read_task => {
            write_task.abort();
        }
        _ = &mut write_task => {
            read_task.abort();
        }
        _ = shutdown.cancelled() => {
            read_task.abort();
            write_task.abort();
        }
    }

    info!(connection_id, %peer_addr, "WebSocket connection ended");
}

/// Why a new connection could not be registered with the agent thread.
#[derive(Debug)]
enum DeliverError {
    /// The agent control-channel sender is missing (thread was never started).
    Missing,
    /// The agent thread dropped its control-channel receiver.
    Closed,
    /// The control queue stayed full for longer than the write timeout.
    Timeout,
}

/// Hand a connection's channels to the persistent agent thread.
///
/// The send is bounded by `write_timeout`: a full control queue (agent thread not
/// draining connections) must fail the registration instead of blocking the
/// connection task forever. Kept as a standalone helper so the timeout path can
/// be unit tested without a live agent.
async fn deliver_connection_with_timeout(
    tx: Option<&mpsc::Sender<NewConnectionChannels>>,
    channels: NewConnectionChannels,
    write_timeout: Duration,
) -> Result<(), DeliverError> {
    let Some(tx) = tx else {
        return Err(DeliverError::Missing);
    };
    match tokio::time::timeout(write_timeout, tx.send(channels)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(DeliverError::Closed),
        Err(_) => Err(DeliverError::Timeout),
    }
}

/// Why an inbound frame could not be handed to the agent thread.
#[derive(Debug)]
enum EnqueueError {
    /// The agent thread dropped its receiver (connection torn down).
    Closed,
    /// The agent queue stayed full for longer than the write timeout.
    Timeout,
}

/// Push one inbound frame into the bounded agent queue.
///
/// A slow agent must not let WS frames queue up without limit, so the send is
/// bounded by the configured write timeout; on timeout the caller closes the
/// connection.
async fn enqueue_for_agent(
    tx: &mpsc::Sender<String>,
    message: String,
    write_timeout: Duration,
) -> Result<(), EnqueueError> {
    match tokio::time::timeout(write_timeout, tx.send(message)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(EnqueueError::Closed),
        Err(_) => Err(EnqueueError::Timeout),
    }
}

/// Rewrite bare `x.ai/*` extension methods sent by mobile WebSocket clients
/// into the ACP wire form (`_x.ai/*`) expected by the agent RPC decoder.
///
/// The ACP JSON-RPC decoder only routes `_`-prefixed custom methods to
/// `ext_method`/`ext_notification`; standard ACP clients already send the
/// prefixed form, while the phone's hand-written WebSocket protocol sends
/// bare `x.ai/*` names. Frames that need no rewrite are returned borrowed so
/// the hot path avoids re-serializing unchanged JSON.
pub(crate) fn normalize_mobile_ext_frame(frame: &str) -> std::borrow::Cow<'_, str> {
    let Ok(mut json) = serde_json::from_str::<serde_json::Value>(frame) else {
        return std::borrow::Cow::Borrowed(frame);
    };
    let Some(method) = json.get("method").and_then(serde_json::Value::as_str) else {
        return std::borrow::Cow::Borrowed(frame);
    };
    if !method.starts_with("x.ai/") {
        return std::borrow::Cow::Borrowed(frame);
    }
    let prefixed = format!("_{method}");
    let Some(obj) = json.as_object_mut() else {
        return std::borrow::Cow::Borrowed(frame);
    };
    obj.insert("method".to_string(), serde_json::Value::String(prefixed));
    std::borrow::Cow::Owned(json.to_string())
}

/// Update a connection's capability state from an inbound initialize frame.
///
/// Non-initialize or malformed frames are ignored and still forwarded to the
/// ACP layer for its normal validation/error handling.
fn update_mobile_capabilities_from_frame(state: &MobileClientCapabilitiesState, frame: &str) {
    let Ok(frame) = serde_json::from_str::<serde_json::Value>(frame) else {
        return;
    };
    if frame.get("method").and_then(serde_json::Value::as_str)
        != Some(acp::AGENT_METHOD_NAMES.initialize)
    {
        return;
    }
    let Some(params) = frame.get("params") else {
        return;
    };
    let Ok(params) = serde_json::from_value::<acp::InitializeRequest>(params.clone()) else {
        return;
    };

    let capabilities = MobileClientCapabilities::from_initialize_params(&params);
    *state
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = capabilities;
}

/// Apply the per-connection capability gate to an agent-to-client message.
fn mobile_client_message_allowed(
    state: &MobileClientCapabilitiesState,
    message: &AcpClientMessage,
) -> bool {
    let capabilities = state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    capabilities.as_ref().is_none_or(|capabilities| {
        let method = client_message_effective_method(message);
        capabilities.allows_method(method.as_ref())
    })
}

/// Start the persistent agent on its own thread and hand back the control
/// channel used to register WebSocket connections.
///
/// Called from [`run_agent_server`] **before** the accept loop starts, so the
/// single-instance lock, the control channel and `/ready` all agree that
/// exactly one agent exists for this server. The returned thread handle is
/// joined after a graceful shutdown.
fn spawn_persistent_agent(
    agent_config: AgentConfig,
    ready: Arc<AtomicBool>,
    channel_capacity: usize,
) -> anyhow::Result<(mpsc::Sender<NewConnectionChannels>, thread::JoinHandle<()>)> {
    let (conn_tx, conn_rx) = mpsc::channel(channel_capacity);

    let thread_handle = thread::Builder::new()
        .name("agent-persistent".to_string())
        .spawn(move || {
            // Prefetch models before creating the runtime (blocking is OK here)
            let auth = agent_config.create_auth_manager().current();
            let fetch_auth = ModelFetchAuth::resolve(&agent_config.endpoints, auth.is_some());
            let prefetched_models = if auth.is_some()
                || agent_config.endpoints.has_custom_endpoint()
                || fetch_auth != ModelFetchAuth::Session
            {
                prefetch_models_blocking(&agent_config.endpoints, auth.as_ref(), fetch_auth)
            } else {
                None
            };

            info!("Prefetched models: {:?}", prefetched_models);

            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    // No agent means /ready must stay 503 forever.
                    warn!(error = %e, "Failed to create the runtime for the persistent agent");
                    ready.store(false, Ordering::SeqCst);
                    return;
                }
            };

            let ready_for_agent = ready.clone();
            let local_set = tokio::task::LocalSet::new();
            local_set.block_on(&rt, async move {
                run_persistent_agent(agent_config, conn_rx, prefetched_models, ready_for_agent)
                    .await
            });

            // The run loop ended (control channel closed on shutdown, or the
            // agent failed): not ready any more.
            ready.store(false, Ordering::SeqCst);
            warn!("Persistent agent thread exiting");
        })?;

    Ok((conn_tx, thread_handle))
}

/// Run the persistent agent on a dedicated thread with LocalSet.
///
/// The MvpAgent is created **once** and reused across WebSocket reconnections.
/// A persistent gateway channel ensures that session actors (which hold cloned
/// `GatewaySender` handles) can always send notifications. A relay task forwards
/// messages from the persistent channel to the *current* ACP connection's channel,
/// so notifications reach whichever client is currently connected.
async fn run_persistent_agent(
    agent_config: AgentConfig,
    mut connection_rx: mpsc::Receiver<NewConnectionChannels>,
    prefetched_models: Option<IndexMap<String, ModelEntry>>,
    ready: Arc<AtomicBool>,
) {
    // Persistent gateway channel — the MvpAgent and all session actors hold
    // clones of `gw_tx`. This channel survives across reconnections.
    let (gw_tx, mut gw_rx) = tokio::sync::mpsc::unbounded_channel::<AcpClientMessage>();
    let gateway = GatewaySender::new(gw_tx);

    // Create MvpAgent ONCE -- it persists for the lifetime of the server.
    let auth_manager = Arc::new(agent_config.create_auth_manager());
    // Proactive token refresh; runs until process exit.
    auth_manager.start_proactive_refresh(tokio_util::sync::CancellationToken::new());
    // Restore managed policy right before bootstrap reads it — the agent is created lazily here,
    // so an earlier restore could go stale before the gate.
    crate::managed_config::ensure_managed_policy_present(&auth_manager).await;
    let agent = Rc::new(
        MvpAgent::new(gateway, &agent_config, auth_manager, prefetched_models)
            .unwrap_or_else(crate::agent::init::exit_on_config_error),
    );

    // The agent exists: `GET /ready` may now answer 200.
    ready.store(true, Ordering::SeqCst);
    info!("Persistent agent ready");

    let relay_dest: RelayDest = Rc::new(RefCell::new(None));

    // Relay task: reads from the persistent gateway channel and forwards to
    // whichever ACP connection is currently active.
    let relay_dest_for_task = relay_dest.clone();
    tokio::task::spawn_local(async move {
        while let Some(msg) = gw_rx.recv().await {
            let Some(destination) = relay_dest_for_task.borrow().clone() else {
                // If no connection, the message (and its response_tx) is dropped.
                // The caller (session actor) gets a send error which is already
                // handled with `let _ = ...`.
                continue;
            };
            if destination.tx.send(msg).is_err() {
                // The connection's gateway receiver is gone — clear the
                // destination immediately so the persistent (unbounded) gateway
                // channel does not keep accumulating for a dead connection. Only
                // the connection that owns the destination may clear it.
                clear_relay_dest_if_current(&relay_dest_for_task, destination.id);
            }
        }
    });

    // Accept new connections in a loop
    while let Some(channels) = connection_rx.recv().await {
        info!(
            connection_id = channels.connection_id,
            "Agent thread: setting up new ACP connection (reconnect)"
        );
        setup_acp_connection(agent.clone(), channels, relay_dest.clone());
    }

    info!("Agent thread: connection channel closed, exiting");
}

/// Set up a new ACP connection for a WebSocket connection, reusing the existing
/// MvpAgent. The relay destination is updated so that session actor notifications
/// flow to the new client.
fn setup_acp_connection(
    agent: Rc<MvpAgent>,
    channels: NewConnectionChannels,
    relay_dest: RelayDest,
) {
    let NewConnectionChannels {
        connection_id,
        mut from_ws_rx,
        to_ws_tx,
        evict,
        mobile_capabilities,
    } = channels;

    // Create new simplex IO streams for this ACP connection
    let (agent_read_rx, mut agent_read_tx) = simplex(MAX_BUFFER_SIZE);
    let (agent_write_rx, agent_write_tx) = simplex(MAX_BUFFER_SIZE);

    let incoming = agent_read_rx.compat();
    let outgoing = agent_write_tx.compat_write();

    // Create a per-connection gateway channel for the GatewayReceiver.
    // The relay task will forward persistent-channel messages here.
    let (conn_gw_tx, conn_gw_rx) = tokio::sync::mpsc::unbounded_channel::<AcpClientMessage>();

    // Point the relay at this new connection's channel. The identity travels
    // with the destination so a stale connection cannot clear it later.
    *relay_dest.borrow_mut() = Some(RelayConnection {
        id: connection_id,
        tx: conn_gw_tx,
    });

    // Create new ACP connection reusing the same MvpAgent (via Rc clone).
    // `Agent` is implemented for `Rc<T: Agent>` so this works.
    let incoming = LineBufferedRead::spawn_local(incoming);
    let (conn, handle_io) = acp::AgentSideConnection::new(agent, outgoing, incoming, |fut| {
        tokio::task::spawn_local(fut);
    });
    let filter_capabilities = mobile_capabilities.clone();
    tokio::task::spawn_local(
        GatewayReceiver::new(conn_gw_rx, conn)
            .with_on_meta(cf_file_utils::trace_context::span_from_meta_traceparent)
            .with_client_message_filter(move |message| {
                mobile_client_message_allowed(&filter_capabilities, message)
            })
            .run(),
    );

    // Task: Forward WS messages → agent (incoming ACP bytes)
    let relay_dest_for_inbound = relay_dest.clone();
    tokio::task::spawn_local(async move {
        while let Some(msg) = from_ws_rx.recv().await {
            // Log messages that lack both `id` and `method` — the ACP layer
            // only prints "received message with neither id nor method" without
            // the payload, making debugging impossible.
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&msg)
                && v.get("id").is_none()
                && v.get("method").is_none()
            {
                warn!(
                    connection_id,
                    len = msg.len(),
                    "incoming WS message has neither id nor method"
                );
            }
            if agent_read_tx.write_all(msg.as_bytes()).await.is_err() {
                break;
            }
            if agent_read_tx.write_all(b"\n").await.is_err() {
                break;
            }
        }
        // WS disconnected — the simplex writer is dropped, causing `handle_io`
        // to complete. The GatewayReceiver for this connection will also stop.
        // But the MvpAgent and session actors stay alive, ready for the next
        // connection.
        //
        // The relay destination is cleared right away (identity-checked, so a
        // newer connection is never affected): the persistent gateway channel is
        // unbounded, so leaving the destination installed would keep buffering
        // notifications for a client that is already gone.
        let cleared = clear_relay_dest_if_current(&relay_dest_for_inbound, connection_id);
        info!(
            connection_id,
            relay_dest_cleared = cleared,
            "WS → agent forwarding stopped"
        );
    });

    // Task: Forward agent messages → WS (outgoing ACP bytes).
    //
    // This is the only writer of the bounded agent→WS queue, so it must never
    // block: blocking here would stall the agent's ACP output for every other
    // consumer. A full queue means the client is not reading fast enough — drop
    // the connection, clear its relay destination and let the WS tasks unwind.
    let relay_dest_for_task = relay_dest.clone();
    let ws_queue_capacity = to_ws_tx.max_capacity();
    tokio::task::spawn_local(async move {
        let mut reader = BufReader::new(agent_write_rx);
        let mut line = String::new();

        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    let msg = line.trim_end_matches(['\r', '\n']);
                    if msg.is_empty() {
                        continue;
                    }
                    match to_ws_tx.try_send(msg.to_string()) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {
                            warn!(
                                connection_id,
                                capacity = ws_queue_capacity,
                                "agent→WS queue full — evicting slow WebSocket client"
                            );
                            clear_relay_dest_if_current(&relay_dest_for_task, connection_id);
                            evict.cancel();
                            break;
                        }
                        Err(TrySendError::Closed(_)) => break,
                    }
                }
                Err(_) => break,
            }
        }
    });

    // Run the ACP IO handler — fire-and-forget since we don't block the
    // connection loop. It completes when the WS disconnects.
    tokio::task::spawn_local(async move {
        let _ = handle_io.await;
        info!(connection_id, "ACP connection IO handler completed");
    });
}

/// Run the agent WebSocket server.
///
/// This starts a WebSocket server that accepts authenticated connections from
/// remote TUI clients. A single agent instance is shared across all connections
/// (persisted across reconnections) so that in-flight session work survives
/// client disconnects.
///
/// # Arguments
/// * `config` - Server configuration (bind address, secret, origin allow-list,
///   connection cap and the backpressure/pong policy)
/// * `agent_config` - Agent configuration to use for each connection
///
/// # Example
/// ```ignore
/// let server_config = ServerConfig {
///     bind_addr: "0.0.0.0:9000".parse().unwrap(),
///     secret: "my-32-byte-secret-token-goes-here!!".to_string(),
///     allowed_origins: vec!["https://example.com".to_string()],
///     max_connections: 32,
///     channel_capacity: 256,
///     write_timeout: Duration::from_secs(10),
///     pong_timeout: Duration::from_secs(45),
/// };
/// run_agent_server(server_config, agent_config).await?;
/// ```
/// Common WebSocket transport lifecycle shared by direct and attached serve.
///
/// Constructing the transport installs shutdown handlers synchronously, before
/// a backend takes a lock or starts blocking startup work. `serve` only owns the
/// listener, HTTP routing, authenticated upgrades and graceful drain.
pub(crate) struct WsTransport {
    config: ServerConfig,
    shutdown: CancellationToken,
    signal_task: tokio::task::JoinHandle<()>,
    connection_slots: Arc<Semaphore>,
    max_connections: usize,
    policy: BackpressurePolicy,
    device_store: DeviceStore,
    pairing_store: PairingStore,
}

impl WsTransport {
    pub(crate) fn new(config: ServerConfig) -> anyhow::Result<Self> {
        // Defensive re-validation: the CLI validates before printing anything,
        // but library callers must not start a server without a strong secret.
        validate_secret(Some(&config.secret))?;

        // Load the device table before any startup work: a corrupt table must
        // fail the start with a readable error instead of silently running
        // without device authentication.
        let device_store = DeviceStore::load(&config.device_store_path)
            .map_err(|error| anyhow::anyhow!("serve: {error}"))?;
        let devices = device_store
            .list()
            .map_err(|error| anyhow::anyhow!("serve: {error}"))?;
        let active_devices = devices.iter().filter(|device| !device.is_revoked()).count();
        if active_devices == 0 {
            if config.allow_legacy_secret {
                warn!(
                    path = %config.device_store_path.display(),
                    "device token table is empty (or absent): the legacy shared secret is the only \
                     credential this server accepts. Enroll a device with `qidi agent devices create`."
                );
            } else {
                warn!(
                    path = %config.device_store_path.display(),
                    "--no-legacy-secret is set but no active device token exists: every connection \
                     will be rejected until `qidi agent devices create` enrolls a device"
                );
            }
        } else if config.allow_legacy_secret {
            info!(
                path = %config.device_store_path.display(),
                active_devices,
                revoked_devices = devices.len() - active_devices,
                "device token table loaded; the legacy shared secret is still accepted as a fallback"
            );
        } else {
            info!(
                path = %config.device_store_path.display(),
                active_devices,
                revoked_devices = devices.len() - active_devices,
                "device tokens only: the legacy shared secret is disabled (--no-legacy-secret)"
            );
        }

        // Load the pairing table the same way: a corrupt table must fail the
        // start rather than silently accept no (or the wrong) codes.
        let pairing_store = PairingStore::load(&config.pairing_store_path)
            .map_err(|error| anyhow::anyhow!("serve: {error}"))?;
        let pending_codes = pairing_store
            .list()
            .map_err(|error| anyhow::anyhow!("serve: {error}"))?
            .into_iter()
            .filter(|record| !record.is_used())
            .count();
        info!(
            path = %config.pairing_store_path.display(),
            pending_codes,
            "pairing code table loaded; `qidi agent pairing create` codes are redeemed at POST /pair"
        );

        let max_connections = if config.max_connections == 0 {
            warn!(
                "max_connections=0 is invalid; falling back to {}",
                DEFAULT_MAX_CONNECTIONS
            );
            DEFAULT_MAX_CONNECTIONS
        } else {
            config.max_connections
        };
        let policy = BackpressurePolicy::sanitize(
            config.channel_capacity,
            config.write_timeout,
            config.pong_timeout,
        );

        // Register signal handlers before backend startup. A SIGTERM/SIGINT/
        // SIGHUP delivered while the backend is starting is recorded by the
        // runtime and observed by the wait task instead of killing abruptly.
        let shutdown = CancellationToken::new();
        let shutdown_signals = install_shutdown_signals();
        let connection_slots = Arc::new(Semaphore::new(max_connections));
        let signal_task = {
            let shutdown = shutdown.clone();
            let slots = connection_slots.clone();
            tokio::spawn(async move {
                let reason = wait_for_shutdown_signal(shutdown_signals).await;
                let active_connections = max_connections.saturating_sub(slots.available_permits());
                info!(
                    reason,
                    active_connections, "Shutdown signal received — draining connections"
                );
                shutdown.cancel();
            })
        };

        Ok(Self {
            config,
            shutdown,
            signal_task,
            connection_slots,
            max_connections,
            policy,
            device_store,
            pairing_store,
        })
    }

    pub(crate) fn shutdown(&self) -> &CancellationToken {
        &self.shutdown
    }

    pub(crate) fn is_shutdown(&self) -> bool {
        self.shutdown.is_cancelled()
    }

    pub(crate) async fn serve<B>(
        self,
        listener: TcpListener,
        ready: Arc<AtomicBool>,
        backend: B,
    ) -> anyhow::Result<()>
    where
        B: WsBackend + 'static,
    {
        let Self {
            config,
            shutdown,
            signal_task,
            connection_slots,
            max_connections,
            policy,
            device_store,
            pairing_store,
        } = self;

        let state = Arc::new(WsServerState {
            legacy_secret: config.secret,
            allow_legacy_secret: config.allow_legacy_secret,
            device_store,
            pairing_store,
            pair_limiter: PairAttemptLimiter::default(),
            origin_policy: OriginPolicy::new(config.allowed_origins),
            auth_limiter: AuthRateLimiter::default(),
            connection_slots,
            max_connections,
            policy,
            connection_ids: ConnectionIds::default(),
            ready,
            shutdown: shutdown.clone(),
            backend: Arc::new(backend),
        });

        let app = Router::new()
            .route("/ws", get(ws_handler))
            .route("/health", get(health_handler))
            .route("/ready", get(ready_handler))
            .route(
                "/pair",
                // Anything but POST/OPTIONS is answered with `405` by axum.
                axum::routing::post(pair_handler).options(pair_options_handler),
            )
            .with_state(state.clone());

        // Never log the secret (nor a URL containing `?server-key=`).
        info!(
            "WebSocket transport listening on ws://{}/ws (max_connections={}, allowed_origins={}, channel_capacity={}, write_timeout={:?}, pong_timeout={:?}, device_store={}, pairing_store={}, legacy_secret={})",
            config.bind_addr,
            max_connections,
            state.origin_policy.allowed_origins().join(", "),
            policy.channel_capacity,
            policy.write_timeout,
            policy.pong_timeout,
            config.device_store_path.display(),
            config.pairing_store_path.display(),
            if config.allow_legacy_secret {
                "fallback enabled"
            } else {
                "disabled (--no-legacy-secret)"
            },
        );
        info!("Probes available at GET /health (liveness) and GET /ready (backend readiness)");
        info!(
            "Pairing available at POST /pair: trade a `qidi agent pairing create` code for a device token"
        );
        info!(
            "Clients should connect with: --remote ws://{}:{}/ws --secret <token> \
             (a device token from `qidi agent devices create` is preferred)",
            config.bind_addr.ip(),
            config.bind_addr.port()
        );

        let graceful = {
            let shutdown = shutdown.clone();
            async move {
                shutdown.cancelled().await;
            }
        };

        let result = if shutdown.is_cancelled() {
            info!("Shutdown requested before the server started accepting; skipping serve");
            drop(listener);
            Ok(())
        } else {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(graceful)
            .await
        };

        if result.is_err() {
            // A listener failure does not run the graceful-shutdown future.
            // Wake connection tasks explicitly so they release their permits
            // and backend registrations instead of outliving the server.
            shutdown.cancel();
        }
        signal_task.abort();
        let active_connections =
            max_connections.saturating_sub(state.connection_slots.available_permits());
        info!(
            active_connections,
            "WebSocket transport stopped; port closed and connections drained"
        );
        drop(state);
        result.map_err(Into::into)
    }
}

/// Run the direct agent WebSocket server.
///
/// This starts a WebSocket server that accepts authenticated connections from
/// remote TUI clients. A single agent instance is shared across all connections
/// (persisted across reconnections) so that in-flight session work survives
/// client disconnects.
///
/// # Arguments
/// * `config` - Server configuration (bind address, secret, origin allow-list,
///   connection cap and the backpressure/pong policy)
/// * `agent_config` - Agent configuration to use for each connection
///
/// # Example
/// ```ignore
/// let server_config = ServerConfig {
///     bind_addr: "0.0.0.0:9000".parse().unwrap(),
///     secret: "my-32-byte-secret-token-goes-here!!".to_string(),
///     allowed_origins: vec!["https://example.com".to_string()],
///     max_connections: 32,
///     channel_capacity: 256,
///     write_timeout: Duration::from_secs(10),
///     pong_timeout: Duration::from_secs(45),
/// };
/// run_agent_server(server_config, agent_config).await?;
/// ```
pub async fn run_agent_server(
    config: ServerConfig,
    agent_config: AgentConfig,
) -> anyhow::Result<()> {
    let transport = WsTransport::new(config.clone())?;

    // ---- single instance -------------------------------------------------
    // The lock is the one a leader takes for the same QIDI_HOME + WS URL, so a
    // second direct `serve` next to a running leader fails instead of silently
    // starting a second agent. `serve --attach` deliberately never comes here.
    let mut instance_lock = LeaderLock::new(&agent_config.grok_com_config.grok_ws_url);
    let lock_path = instance_lock.lock_path().clone();
    let acquired = instance_lock.try_acquire().map_err(|e| {
        anyhow::anyhow!(
            "serve: failed to acquire the single-instance lock {}: {e}",
            lock_path.display()
        )
    })?;
    if !acquired {
        let holder = instance_lock
            .read_pid()
            .map_or_else(|| "unknown".to_string(), |pid| pid.to_string());
        anyhow::bail!(
            "serve: another serve/leader already holds the lock {} (holder_pid={holder}) for this QIDI_HOME and WS URL; refusing to start a second agent (use `qidi agent serve --attach` to share the running leader)",
            lock_path.display()
        );
    }
    instance_lock.write_pid().map_err(|e| {
        anyhow::anyhow!(
            "serve: acquired the single-instance lock {} but failed to write the pid: {e}",
            lock_path.display()
        )
    })?;

    // ---- listener ---------------------------------------------------------
    // Bind before spawning the eager agent: a port conflict must fail fast
    // instead of starting an agent that would be torn down immediately.
    let listener = TcpListener::bind(config.bind_addr).await?;

    // ---- eager agent ------------------------------------------------------
    // Start the agent before accepting: `/ready` is meaningful from the first
    // request and connections never race a lazy spawn.
    let ready = Arc::new(AtomicBool::new(false));
    let (agent_conn_tx, agent_thread) = spawn_persistent_agent(
        agent_config,
        ready.clone(),
        transport.policy.channel_capacity,
    )?;

    info!(
        lock = %lock_path.display(),
        pid = std::process::id(),
        "Single-instance lock held; /ready stays 503 until the persistent agent is up"
    );

    let serve_result = transport
        .serve(listener, ready.clone(), DirectBackend { agent_conn_tx })
        .await;

    // Dropping the transport state drops the last control-channel sender, so
    // the agent thread's `recv()` returns `None`, the run loop ends and `ready`
    // is cleared by the thread itself.
    match tokio::time::timeout(
        AGENT_THREAD_SHUTDOWN_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            let _ = agent_thread.join();
        }),
    )
    .await
    {
        Ok(_) => info!(
            ready = ready.load(Ordering::SeqCst),
            "Persistent agent stopped"
        ),
        Err(_) => warn!(
            timeout_secs = AGENT_THREAD_SHUTDOWN_TIMEOUT.as_secs_f64(),
            "Persistent agent thread did not stop within the shutdown timeout"
        ),
    }

    // Release the single-instance lock only now: it is held for the whole life
    // of the server, and dropping it also cleans up the lock file.
    drop(instance_lock);
    info!(lock = %lock_path.display(), "Single-instance lock released");

    serve_result
}

/// How long a graceful shutdown waits for the persistent agent thread to exit
/// once its control channel is closed.
const AGENT_THREAD_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// OS shutdown-signal handles, installed synchronously at startup.
#[cfg(unix)]
struct ShutdownSignals {
    sigint: Option<tokio::signal::unix::Signal>,
    sigterm: Option<tokio::signal::unix::Signal>,
    sighup: Option<tokio::signal::unix::Signal>,
}

/// Install the shutdown signal handlers now, returning the handles to await.
///
/// Registration happens inside this (synchronous) call rather than on first
/// poll of the wait future: signals delivered before the wait task runs are
/// then recorded by the runtime and observed by `recv()`.
#[cfg(unix)]
fn install_shutdown_signals() -> ShutdownSignals {
    use tokio::signal::unix::{SignalKind, signal};

    // SIGTERM is what systemd and container runtimes send; SIGINT is what an
    // interactive shell sends for Ctrl+C; SIGHUP is sent on terminal hangup or
    // an explicit `kill -HUP`. All three drain gracefully.
    ShutdownSignals {
        sigint: signal(SignalKind::interrupt()).ok(),
        sigterm: signal(SignalKind::terminate()).ok(),
        sighup: signal(SignalKind::hangup()).ok(),
    }
}

/// Resolve when the process is asked to stop, returning the reason for logging.
#[cfg(unix)]
async fn wait_for_shutdown_signal(signals: ShutdownSignals) -> &'static str {
    let ShutdownSignals {
        mut sigint,
        mut sigterm,
        mut sighup,
    } = signals;

    tokio::select! {
        _ = async {
            match sigint.as_mut() {
                Some(sig) => { sig.recv().await; }
                None => std::future::pending::<()>().await,
            }
        } => "ctrl-c",
        _ = async {
            match sigterm.as_mut() {
                Some(sig) => { sig.recv().await; }
                None => std::future::pending::<()>().await,
            }
        } => "sigterm",
        _ = async {
            match sighup.as_mut() {
                Some(sig) => { sig.recv().await; }
                None => std::future::pending::<()>().await,
            }
        } => "sighup",
    }
}

/// Non-Unix targets have no Unix signal set; shutdown is Ctrl+C only.
#[cfg(not(unix))]
struct ShutdownSignals;

/// Nothing to install on non-Unix targets; `ctrl_c` registers on first poll.
#[cfg(not(unix))]
fn install_shutdown_signals() -> ShutdownSignals {
    ShutdownSignals
}

/// Resolve when the process is asked to stop (Ctrl+C on non-Unix targets).
#[cfg(not(unix))]
async fn wait_for_shutdown_signal(_signals: ShutdownSignals) -> &'static str {
    if let Err(e) = tokio::signal::ctrl_c().await {
        warn!(error = %e, "Failed to listen for Ctrl+C; shutdown will not be signalled");
        std::future::pending::<()>().await;
    }
    "ctrl-c"
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- connection identity ----------------------------------------------

    /// The mobile attachment/voice limits must fit inside the WS frame ceiling
    /// after base64 expansion and JSON framing. This pins the server limit to
    /// the client contract so tightening one without the other fails loudly.
    #[test]
    fn max_buffer_size_covers_mobile_attachment_payloads() {
        fn base64_len(raw_bytes: usize) -> usize {
            raw_bytes.div_ceil(3) * 4
        }

        // 4 images totaling 20MB: base64 expansion plus worst-case per-image
        // padding and tiny JSON block framing.
        let image_raw_budget = 20 * 1024 * 1024;
        let image_payload = base64_len(image_raw_budget) + 4 * 3 + 4 * 128;
        assert!(
            MAX_BUFFER_SIZE > image_payload,
            "MAX_BUFFER_SIZE ({MAX_BUFFER_SIZE}) must cover base64-expanded 20MB image attachments ({image_payload})"
        );

        // Voice-1 allows a 25MB recording; it enters the same session/prompt
        // frame and must also fit.
        let audio_raw_budget = 25 * 1024 * 1024;
        let audio_payload = base64_len(audio_raw_budget) + 128;
        assert!(
            MAX_BUFFER_SIZE > audio_payload,
            "MAX_BUFFER_SIZE ({MAX_BUFFER_SIZE}) must cover a base64-expanded 25MB audio attachment ({audio_payload})"
        );
    }

    #[test]
    fn connection_ids_are_monotonic() {
        let ids = ConnectionIds::default();
        let sequence: Vec<u64> = (0..4).map(|_| ids.next_id()).collect();

        assert_eq!(sequence, vec![0, 1, 2, 3]);
        assert!(
            sequence.windows(2).all(|pair| pair[0] < pair[1]),
            "ids must strictly increase: {sequence:?}"
        );
    }

    #[test]
    fn connection_ids_are_shared_across_connections() {
        // Two connections coming from the same server allocator never collide.
        let ids = ConnectionIds::default();
        let first = ids.next_id();
        let second = ids.next_id();
        assert_ne!(first, second);
        assert_eq!(second, first + 1);
    }

    // ---- relay destination identity ---------------------------------------

    fn relay_dest_with(id: u64) -> RelayDest {
        let (tx, _rx) = mpsc::unbounded_channel::<AcpClientMessage>();
        Rc::new(RefCell::new(Some(RelayConnection { id, tx })))
    }

    #[test]
    fn relay_dest_cleared_only_by_the_owning_connection() {
        let dest = relay_dest_with(7);

        // A stale connection (lower id) must not clear the live destination.
        assert!(!clear_relay_dest_if_current(&dest, 6));
        assert!(dest.borrow().is_some());

        // A newer connection must not clear it either.
        assert!(!clear_relay_dest_if_current(&dest, 8));
        assert!(dest.borrow().is_some());

        // The owner clears it.
        assert!(clear_relay_dest_if_current(&dest, 7));
        assert!(dest.borrow().is_none());

        // Clearing an empty destination is a no-op.
        assert!(!clear_relay_dest_if_current(&dest, 7));
    }

    #[test]
    fn relay_dest_replacement_survives_stale_cleanup() {
        // Connection 1 is replaced by connection 2; connection 1's late failure
        // must not clear connection 2's destination.
        let dest = relay_dest_with(1);
        let (tx2, rx2) = mpsc::unbounded_channel::<AcpClientMessage>();
        *dest.borrow_mut() = Some(RelayConnection { id: 2, tx: tx2 });

        assert!(!clear_relay_dest_if_current(&dest, 1));

        let sender = dest
            .borrow()
            .as_ref()
            .expect("destination of the new connection is still installed")
            .tx
            .clone();
        assert!(!sender.is_closed());
        assert!(!rx2.is_closed());
    }

    // ---- inbound queue backpressure ---------------------------------------

    #[tokio::test]
    async fn enqueue_for_agent_delivers_when_there_is_room() {
        let (tx, mut rx) = mpsc::channel::<String>(2);
        enqueue_for_agent(&tx, "hello".to_string(), Duration::from_secs(1))
            .await
            .expect("queue has room");
        assert_eq!(rx.recv().await.as_deref(), Some("hello"));
    }

    #[tokio::test]
    async fn enqueue_for_agent_reports_a_closed_queue() {
        let (tx, rx) = mpsc::channel::<String>(1);
        drop(rx);
        let error = enqueue_for_agent(&tx, "hello".to_string(), Duration::from_secs(1))
            .await
            .expect_err("closed receiver must fail the send");
        assert!(matches!(error, EnqueueError::Closed), "got {error:?}");
    }

    /// A full queue must fail the send after `write_timeout` instead of waiting
    /// forever (virtual time via `start_paused`).
    #[tokio::test(start_paused = true)]
    async fn enqueue_for_agent_times_out_on_a_full_queue() {
        let (tx, mut rx) = mpsc::channel::<String>(1);
        tx.send("occupant".to_string())
            .await
            .expect("capacity 1 accepts one message");

        let started = tokio::time::Instant::now();
        let error = enqueue_for_agent(&tx, "blocked".to_string(), Duration::from_secs(3))
            .await
            .expect_err("full queue must not accept the message");
        assert!(matches!(error, EnqueueError::Timeout), "got {error:?}");
        assert!(
            started.elapsed() >= Duration::from_secs(3),
            "the send must be bounded by write_timeout, not fail instantly"
        );

        // The queue still holds exactly the first message.
        assert_eq!(rx.recv().await.as_deref(), Some("occupant"));
        assert!(rx.try_recv().is_err(), "the timed-out message is dropped");
    }

    // ---- control-channel registration -------------------------------------

    /// Build a `NewConnectionChannels` bundle plus the peer endpoints that keep
    /// it alive (so the bounded queues inside it are not seen as closed).
    fn new_connection_channels(
        connection_id: u64,
    ) -> (
        NewConnectionChannels,
        mpsc::Receiver<String>,
        mpsc::Sender<String>,
    ) {
        let (ws_in_tx, ws_in_rx) = mpsc::channel::<String>(1);
        let (ws_out_tx, ws_out_rx) = mpsc::channel::<String>(1);
        (
            NewConnectionChannels {
                connection_id,
                from_ws_rx: ws_in_rx,
                to_ws_tx: ws_out_tx,
                evict: CancellationToken::new(),
                mobile_capabilities: MobileClientCapabilitiesState::default(),
            },
            ws_out_rx,
            ws_in_tx,
        )
    }

    #[tokio::test]
    async fn deliver_connection_succeeds_when_there_is_room() {
        let (tx, mut rx) = mpsc::channel::<NewConnectionChannels>(1);
        let (pending, _ws_out_rx, _ws_in_tx) = new_connection_channels(42);

        deliver_connection_with_timeout(Some(&tx), pending, Duration::from_secs(1))
            .await
            .expect("control queue has room");

        let delivered = rx.recv().await.expect("registration is queued");
        assert_eq!(delivered.connection_id, 42);
    }

    #[tokio::test]
    async fn deliver_connection_reports_a_missing_sender() {
        let (pending, _ws_out_rx, _ws_in_tx) = new_connection_channels(1);

        let error = deliver_connection_with_timeout(None, pending, Duration::from_secs(1))
            .await
            .expect_err("no agent sender must fail the registration");
        assert!(matches!(error, DeliverError::Missing), "got {error:?}");
    }

    #[tokio::test]
    async fn deliver_connection_reports_a_closed_control_queue() {
        let (tx, rx) = mpsc::channel::<NewConnectionChannels>(1);
        drop(rx);
        let (pending, _ws_out_rx, _ws_in_tx) = new_connection_channels(1);

        let error = deliver_connection_with_timeout(Some(&tx), pending, Duration::from_secs(1))
            .await
            .expect_err("a dropped agent receiver must fail the registration");
        assert!(matches!(error, DeliverError::Closed), "got {error:?}");
    }

    /// A full control queue must fail the registration by the write timeout rather
    /// than waiting forever (virtual time via `start_paused`).
    #[tokio::test(start_paused = true)]
    async fn deliver_connection_times_out_on_a_full_control_queue() {
        let (tx, mut rx) = mpsc::channel::<NewConnectionChannels>(1);
        // Pre-fill the control queue so the agent thread cannot accept more.
        let (occupant, _occupant_out_rx, _occupant_in_tx) = new_connection_channels(0);
        tx.send(occupant)
            .await
            .expect("capacity 1 accepts one registration");

        let (pending, _ws_out_rx, _ws_in_tx) = new_connection_channels(1);
        let started = tokio::time::Instant::now();
        let error = deliver_connection_with_timeout(Some(&tx), pending, Duration::from_secs(3))
            .await
            .expect_err("a full control queue must not accept the registration");
        assert!(matches!(error, DeliverError::Timeout), "got {error:?}");
        assert!(
            started.elapsed() >= Duration::from_secs(3),
            "registration must be bounded by write_timeout, not fail instantly"
        );

        // The queue still holds only the original occupant.
        let queued = rx.recv().await.expect("occupant is still queued");
        assert_eq!(queued.connection_id, 0);
        assert!(
            rx.try_recv().is_err(),
            "the timed-out registration is dropped"
        );
    }

    // ---- mobile capability negotiation -----------------------------------

    fn mobile_test_message(method: &str) -> AcpClientMessage {
        let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
        AcpClientMessage::ExtMethod(cf_acp_lib::AcpArgs {
            request: acp::ExtRequest::new(
                method,
                serde_json::value::to_raw_value(&serde_json::json!({}))
                    .expect("test params should serialize")
                    .into(),
            ),
            response_tx,
        })
    }

    fn mobile_test_permission_message() -> AcpClientMessage {
        let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
        AcpClientMessage::RequestPermission(cf_acp_lib::AcpArgs {
            request: acp::RequestPermissionRequest::new(
                acp::SessionId::new(std::sync::Arc::from("s")),
                acp::ToolCallUpdate::new(
                    acp::ToolCallId::new(std::sync::Arc::from("tc")),
                    acp::ToolCallUpdateFields::new(),
                ),
                vec![],
            ),
            response_tx,
        })
    }

    fn mobile_test_wrapped_message(inner_method: &str) -> AcpClientMessage {
        let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
        AcpClientMessage::ExtMethod(cf_acp_lib::AcpArgs {
            request: acp::ExtRequest::new(
                "x.ai/session_notification",
                serde_json::value::to_raw_value(&serde_json::json!({
                    "method": inner_method,
                    "params": {}
                }))
                .expect("test params should serialize")
                .into(),
            ),
            response_tx,
        })
    }

    #[test]
    fn initialize_frame_updates_shared_mobile_capabilities() {
        let state = MobileClientCapabilitiesState::default();
        let frame = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "_meta": {
                    "qidiMobile": {
                        "capabilities": {
                            "planMode": true,
                            "askUserQuestion": false,
                            "interject": true,
                            "modelSwitch": true,
                            "sessionList": false
                        }
                    }
                }
            }
        })
        .to_string();

        update_mobile_capabilities_from_frame(&state, &frame);

        assert_eq!(
            *state.read().expect("capabilities lock should be readable"),
            Some(MobileClientCapabilities {
                plan_mode: true,
                ask_user_question: false,
                interject: true,
                model_switch: true,
                session_list: false,
            })
        );
    }

    #[test]
    fn legacy_initialize_without_meta_keeps_allow_all_behaviour() {
        let state = MobileClientCapabilitiesState::default();
        let frame = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {}
            }
        })
        .to_string();

        update_mobile_capabilities_from_frame(&state, &frame);

        assert!(
            state
                .read()
                .expect("capabilities lock should be readable")
                .is_none()
        );
        for method in [
            "x.ai/exit_plan_mode",
            "x.ai/ask_user_question",
            "x.ai/session/interjection",
        ] {
            assert!(mobile_client_message_allowed(
                &state,
                &mobile_test_message(method)
            ));
        }
    }

    #[test]
    fn declared_capabilities_gate_direct_and_wrapped_reverse_requests() {
        let state = MobileClientCapabilitiesState::default();
        let frame = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "_meta": {
                    "qidiMobile": {
                        "capabilities": {
                            "planMode": false,
                            "askUserQuestion": false,
                            "interject": false,
                            "modelSwitch": true,
                            "sessionList": true
                        }
                    }
                }
            }
        })
        .to_string();
        update_mobile_capabilities_from_frame(&state, &frame);

        for method in [
            "x.ai/exit_plan_mode",
            "x.ai/ask_user_question",
            "x.ai/session/interjection",
        ] {
            assert!(!mobile_client_message_allowed(
                &state,
                &mobile_test_message(method)
            ));
            assert!(!mobile_client_message_allowed(
                &state,
                &mobile_test_wrapped_message(method)
            ));
        }
        assert!(mobile_client_message_allowed(
            &state,
            &mobile_test_permission_message()
        ));
        assert!(mobile_client_message_allowed(
            &state,
            &mobile_test_message("x.ai/future_method")
        ));
    }

    // ---- health / readiness -----------------------------------------------

    /// Read a probe response body (the bodies are tiny and JSON).
    async fn probe_body(response: Response) -> (StatusCode, String) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("probe body must be readable");
        (
            status,
            String::from_utf8(bytes.to_vec()).expect("probe body is UTF-8"),
        )
    }

    #[tokio::test]
    async fn health_is_always_ok_and_generic() {
        let (status, body) = probe_body(health_response()).await;

        assert_eq!(status, StatusCode::OK);
        // Exact body: nothing but a status word may be exposed unauthenticated.
        assert_eq!(body, r#"{"status":"ok"}"#);
    }

    #[tokio::test]
    async fn readiness_is_ok_once_the_agent_is_up() {
        let (status, body) = probe_body(readiness_response(true)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"status":"ready"}"#);
    }

    #[tokio::test]
    async fn readiness_is_503_while_the_agent_is_still_booting() {
        let (status, body) = probe_body(readiness_response(false)).await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body, r#"{"status":"starting"}"#);
    }

    #[test]
    fn normalize_mobile_ext_frame_prefixes_bare_x_ai_methods() {
        let frame = r#"{"jsonrpc":"2.0","id":2,"method":"x.ai/session/list","params":{"cwd":"/tmp","limit":5}}"#;
        let normalized = normalize_mobile_ext_frame(frame);
        let json: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        assert_eq!(json["method"], "_x.ai/session/list");
        assert_eq!(json["id"], 2);
        assert_eq!(json["params"], serde_json::json!({"cwd":"/tmp","limit":5}));
    }

    #[test]
    fn normalize_mobile_ext_frame_prefixes_notifications() {
        let frame =
            r#"{"jsonrpc":"2.0","method":"x.ai/yolo_mode_changed","params":{"yolo_mode":true}}"#;
        let normalized = normalize_mobile_ext_frame(frame);
        let json: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        assert_eq!(json["method"], "_x.ai/yolo_mode_changed");
        assert_eq!(json["params"]["yolo_mode"], true);
    }

    #[test]
    fn normalize_mobile_ext_frame_leaves_prefixed_and_core_methods_unchanged() {
        let prefixed = r#"{"jsonrpc":"2.0","id":1,"method":"_x.ai/session/list","params":{}}"#;
        assert!(matches!(
            normalize_mobile_ext_frame(prefixed),
            std::borrow::Cow::Borrowed(_)
        ));
        let core = r#"{"jsonrpc":"2.0","id":1,"method":"session/load","params":{"sessionId":"s"}}"#;
        let normalized = normalize_mobile_ext_frame(core);
        assert_eq!(normalized.as_ref(), core);
        let response = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let normalized = normalize_mobile_ext_frame(response);
        assert_eq!(normalized.as_ref(), response);
    }

    #[test]
    fn normalize_mobile_ext_frame_passes_invalid_json_through() {
        assert_eq!(normalize_mobile_ext_frame("not-json"), "not-json");
    }

    /// The probe bodies must not leak the secret, a path, a model or a session.
    #[tokio::test]
    async fn probes_leak_no_configuration() {
        for response in [health_response(), readiness_response(false)] {
            let (_, body) = probe_body(response).await;
            assert!(
                !body.contains("secret") && !body.contains("server-key") && !body.contains('/'),
                "probe body must stay generic, got {body}"
            );
        }
    }
}
