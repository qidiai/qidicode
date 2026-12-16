//! I4-A acceptance: per-device tokens, revocation and the legacy escape hatch.
//!
//! Every case in `docs/mobile/i4-device-token-release.md` §4 (I4-A) has a test
//! here; the acceptance item is named in each test's doc comment.
//!
//! The WebSocket cases run against a real `run_ws_adapter` server (the same
//! transport `qidi agent serve` uses, direct and attached), so "401" and "101"
//! below are genuine HTTP statuses from a complete upgrade attempt — not
//! simulations of the decision function.

#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cf_shell::agent::ServerConfig;
use cf_shell::agent::device_store::{DeviceStore, RevokeOutcome, hash_token};
use cf_shell::agent::ws_adapter::{LeaderAttachment, run_ws_adapter};
use serial_test::serial;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// Stand-in for `QIDI_AGENT_SECRET` (>= 32 bytes, no whitespace).
const LEGACY_SECRET: &str = "i4-device-auth-legacy-shared-secret-0123456789";
const TIMEOUT: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// harness
// ---------------------------------------------------------------------------

/// A running transport plus everything that must outlive it.
struct TestServer {
    addr: SocketAddr,
    task: JoinHandle<anyhow::Result<()>>,
    leader: leader_hub::TestLeader,
    /// The device table this server authenticates against.
    path: PathBuf,
}

impl TestServer {
    /// Open the table the same way `qidi agent devices …` does.
    fn store(&self) -> DeviceStore {
        DeviceStore::load(&self.path).expect("device store")
    }

    async fn shutdown(self) {
        self.task.abort();
        let _ = tokio::time::timeout(TIMEOUT, self.task).await;
        self.leader.shutdown().await;
    }
}

/// Start a real WebSocket transport over `path` with a hermetic fake leader.
async fn start_server(path: &Path, allow_legacy_secret: bool) -> TestServer {
    let leader = leader_hub::TestLeader::start().await;
    let addr = free_port().await;
    let config = ServerConfig {
        bind_addr: addr,
        secret: LEGACY_SECRET.to_string(),
        device_store_path: path.to_path_buf(),
        pairing_store_path: path.with_file_name("agent_pairing.json"),
        allow_legacy_secret,
        allowed_origins: Vec::new(),
        max_connections: 8,
        channel_capacity: 8,
        write_timeout: Duration::from_secs(2),
        pong_timeout: Duration::from_secs(5),
    };
    let attachment = LeaderAttachment {
        socket_path: leader.socket_path.clone(),
        client_policy: leader_hub::test_policy(32, 32),
    };
    let mut task = tokio::spawn(run_ws_adapter(config, attachment));
    wait_ready(addr, &mut task).await;
    TestServer {
        addr,
        task,
        leader,
        path: path.to_path_buf(),
    }
}

/// Convenience: create an isolated device table directory.
fn device_dir() -> TempDir {
    TempDir::new().expect("temp dir")
}

async fn free_port() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("reserve loopback port");
    listener.local_addr().expect("loopback local addr")
}

async fn wait_ready(addr: SocketAddr, task: &mut JoinHandle<anyhow::Result<()>>) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        assert!(
            !task.is_finished(),
            "the transport task finished before becoming ready at {addr}"
        );
        if http_status(addr, "/ready").await == Some(200) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "transport /ready timed out at {addr}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Plain `GET` status code (used for `/ready`).
async fn http_status(addr: SocketAddr, path: &str) -> Option<u16> {
    let mut stream = TcpStream::connect(addr).await.ok()?;
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .ok()?;
    let mut response = Vec::new();
    tokio::time::timeout(TIMEOUT, stream.read_to_end(&mut response))
        .await
        .ok()?
        .ok()?;
    parse_status(&response)
}

/// Attempt a real WebSocket upgrade and return the HTTP status.
///
/// `101` means the credential was accepted (the socket is then dropped, which
/// the server handles as a normal disconnect); `401` means it was rejected.
async fn ws_status(
    addr: SocketAddr,
    query: Option<&str>,
    bearer: Option<&str>,
    origin: Option<&str>,
) -> u16 {
    let mut request = format!(
        "GET /ws{} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n",
        query.map(|query| format!("?{query}")).unwrap_or_default(),
    );
    if let Some(bearer) = bearer {
        request.push_str(&format!("Authorization: Bearer {bearer}\r\n"));
    }
    if let Some(origin) = origin {
        request.push_str(&format!("Origin: {origin}\r\n"));
    }
    request.push_str("\r\n");

    let mut stream = TcpStream::connect(addr).await.expect("connect to /ws");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write upgrade request");
    let mut buffer = [0u8; 2048];
    // `101` keeps the connection open, so read once instead of to EOF.
    let read = tokio::time::timeout(TIMEOUT, stream.read(&mut buffer))
        .await
        .expect("upgrade response timed out")
        .expect("read upgrade response");
    parse_status(&buffer[..read]).unwrap_or_else(|| {
        panic!(
            "no HTTP status in upgrade response: {:?}",
            String::from_utf8_lossy(&buffer[..read])
        )
    })
}

/// Token via the browser transport (`?server-key=`), as the phone does today.
async fn token_status(addr: SocketAddr, token: &str) -> u16 {
    ws_status(
        addr,
        Some(&format!("server-key={token}")),
        None,
        Some("https://appassets.androidplatform.net"),
    )
    .await
}

fn parse_status(bytes: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().next()?;
    let code = line.split_whitespace().nth(1)?;
    code.parse().ok()
}

// ---------------------------------------------------------------------------
// §4 I4-A — `create` produces `qdi_` + 64 hex, disk holds only the digest
// ---------------------------------------------------------------------------

#[test]
fn acceptance_create_prints_qdi_token_and_persists_only_the_digest() {
    let dir = device_dir();
    let path = dir.path().join("agent_devices.json");
    let store = DeviceStore::load(&path).expect("load");
    let (record, token) = store.create("Pixel 8").expect("create");

    // `qdi_` + 64 lowercase hex characters.
    assert!(token.starts_with("qdi_"), "got {token}");
    let hex = token.trim_start_matches("qdi_");
    assert_eq!(hex.len(), 64, "got {hex}");
    assert!(
        hex.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "expected 64 lowercase hex chars, got {hex}"
    );
    assert_eq!(token.len(), 68);

    // What lands on disk is the digest — never the token.
    let raw = std::fs::read_to_string(&path).expect("read table");
    assert!(
        !raw.contains(&token),
        "plaintext token leaked to disk: {raw}"
    );
    assert!(!raw.contains(hex), "plaintext hex leaked to disk: {raw}");
    assert!(raw.contains(&record.token_sha256));
    assert_eq!(record.token_sha256, hash_token(&token));
    assert_eq!(record.name, "Pixel 8");
    assert!(record.revoked_at.is_none());
}

// ---------------------------------------------------------------------------
// §4 I4-A — `list` never contains a plaintext token
// ---------------------------------------------------------------------------

#[test]
fn acceptance_list_never_contains_a_plaintext_token() {
    let dir = device_dir();
    let store = DeviceStore::load(dir.path().join("agent_devices.json")).expect("load");
    let (_first, first_token) = store.create("Pixel 8").expect("create");
    let (second, second_token) = store.create("Tablet").expect("create");
    store.revoke(&second.id).expect("revoke");

    let listed = store.list().expect("list");
    assert_eq!(listed.len(), 2);

    // Everything `qidi agent devices list` can possibly print.
    let rendered = serde_json::to_string(&listed).expect("serialize");
    for token in [&first_token, &second_token] {
        assert!(!rendered.contains(token.as_str()), "list leaked {token}");
        assert!(
            !rendered.contains(token.trim_start_matches("qdi_")),
            "list leaked the token body of {token}"
        );
    }
    // The required columns are present.
    for device in &listed {
        assert!(!device.id.is_empty());
        assert!(!device.name.is_empty());
        assert!(!device.created_at.is_empty());
    }
    assert!(listed[1].revoked_at.is_some());
}

// ---------------------------------------------------------------------------
// §4 I4-A — a revoked token is 401 while the legacy secret still works
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_revoked_token_is_401_and_the_legacy_secret_still_works() {
    let dir = device_dir();
    let path = dir.path().join("agent_devices.json");
    let (revoked_id, revoked_token) = {
        let store = DeviceStore::load(&path).expect("load");
        let (record, token) = store.create("Lost phone").expect("create");
        assert_eq!(
            store.revoke(&record.id).expect("revoke"),
            RevokeOutcome::Revoked
        );
        (record.id, token)
    };
    let live_token = {
        let store = DeviceStore::load(&path).expect("load");
        store.create("Pixel 8").expect("create").1
    };

    let server = start_server(&path, true).await;

    // The revoked device is rejected outright...
    assert_eq!(
        token_status(server.addr, &revoked_token).await,
        401,
        "revoked device {revoked_id} must not authenticate"
    );
    // ...and the default legacy escape hatch still lets existing clients in.
    assert_eq!(
        ws_status(
            server.addr,
            Some(&format!("server-key={LEGACY_SECRET}")),
            None,
            None
        )
        .await,
        101,
        "the legacy shared secret must still work while the fallback is enabled"
    );
    // The live device keeps working, including via `Authorization: Bearer`.
    assert_eq!(
        ws_status(server.addr, None, Some(&live_token), None).await,
        101,
        "an active device token must authenticate through the Bearer header"
    );

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §4 I4-A — revocation reaches a *running* server (mtime re-read)
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_revoke_takes_effect_on_a_running_server() {
    let dir = device_dir();
    let path = dir.path().join("agent_devices.json");
    let (record, token) = {
        let store = DeviceStore::load(&path).expect("load");
        store.create("Pixel 8").expect("create")
    };

    let server = start_server(&path, true).await;
    assert_eq!(
        token_status(server.addr, &token).await,
        101,
        "the enrolled device must authenticate"
    );

    // A separate handle, as the `qidi agent devices revoke` process would be.
    let cli = server.store();
    assert_eq!(
        cli.revoke(&record.id).expect("revoke"),
        RevokeOutcome::Revoked
    );

    assert_eq!(
        token_status(server.addr, &token).await,
        401,
        "revocation must apply to the next connection without a restart"
    );

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §4 I4-A — `--no-legacy-secret` makes the shared secret a 401
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_no_legacy_secret_rejects_the_shared_secret() {
    let dir = device_dir();
    let path = dir.path().join("agent_devices.json");
    let token = {
        let store = DeviceStore::load(&path).expect("load");
        store.create("Pixel 8").expect("create").1
    };

    let server = start_server(&path, false).await;

    assert_eq!(
        ws_status(
            server.addr,
            Some(&format!("server-key={LEGACY_SECRET}")),
            None,
            None
        )
        .await,
        401,
        "the legacy secret must be refused when the fallback is disabled"
    );
    assert_eq!(
        ws_status(server.addr, None, Some(LEGACY_SECRET), None).await,
        401,
        "the legacy secret must be refused through the Bearer header too"
    );
    // Device tokens are unaffected.
    assert_eq!(token_status(server.addr, &token).await, 101);

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §4 I4-A — file 0600, directory 0700
// ---------------------------------------------------------------------------

#[test]
fn acceptance_device_table_is_owner_only() {
    let dir = device_dir();
    let home = dir.path().join("qidi-home");
    let path = home.join("agent_devices.json");

    let store = DeviceStore::load(&path).expect("load");
    store.create("Pixel 8").expect("create");

    let file_mode = std::fs::metadata(&path)
        .expect("stat table")
        .permissions()
        .mode();
    assert_eq!(file_mode & 0o777, 0o600, "mode {file_mode:o}");
    let dir_mode = std::fs::metadata(&home)
        .expect("stat directory")
        .permissions()
        .mode();
    assert_eq!(dir_mode & 0o777, 0o700, "mode {dir_mode:o}");
}

// ---------------------------------------------------------------------------
// §4 I4-A — a corrupt table fails startup with a readable error
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_corrupt_device_table_fails_the_server_startup() {
    let dir = device_dir();
    let path = dir.path().join("agent_devices.json");
    std::fs::write(&path, b"{ not a device table").expect("write corrupt table");

    let addr = free_port().await;
    let config = ServerConfig {
        bind_addr: addr,
        secret: LEGACY_SECRET.to_string(),
        device_store_path: path.clone(),
        pairing_store_path: path.with_file_name("agent_pairing.json"),
        allow_legacy_secret: true,
        allowed_origins: Vec::new(),
        max_connections: 4,
        channel_capacity: 4,
        write_timeout: Duration::from_secs(1),
        pong_timeout: Duration::from_secs(5),
    };
    // No leader is required: the table is loaded before anything else starts.
    let attachment = LeaderAttachment {
        socket_path: dir.path().join("no-such-leader.sock"),
        client_policy: leader_hub::test_policy(4, 4),
    };

    let error = run_ws_adapter(config, attachment)
        .await
        .expect_err("a corrupt device table must abort startup");
    let message = error.to_string();
    assert!(message.contains("corrupt"), "unreadable error: {message}");
    assert!(
        message.contains("agent_devices.json"),
        "the error must name the offending file: {message}"
    );
    // Nothing was rewritten: the operator's file is untouched.
    assert_eq!(
        std::fs::read(&path).expect("read back"),
        b"{ not a device table"
    );
}

// ---------------------------------------------------------------------------
// §4 I4-A — no plaintext token in any authentication log line
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl LogCapture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("capture lock")).into_owned()
    }
}

impl std::io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("capture lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogCapture {
    type Writer = LogCapture;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// The whole point of storing only `sha256(token)` is that logs can identify a
/// device without leaking the credential. Assert exactly that.
#[tokio::test]
#[serial]
async fn acceptance_logs_carry_the_device_id_but_never_the_token() {
    // `#[tokio::test]` is a current-thread runtime, so every server task runs on
    // this thread and inherits the thread-local capture subscriber.
    let capture = LogCapture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let dir = device_dir();
    let path = dir.path().join("agent_devices.json");
    let (record, token) = {
        let store = DeviceStore::load(&path).expect("load");
        store.create("Pixel 8").expect("create")
    };

    let server = start_server(&path, true).await;
    assert_eq!(token_status(server.addr, &token).await, 101);
    server.shutdown().await;

    let logs = capture.text();
    assert!(
        !logs.trim().is_empty(),
        "the capture subscriber saw no log output"
    );
    // The token, its hex body and any 8+ character fragment must never appear.
    assert!(!logs.contains(&token), "the plaintext token was logged");
    let body = token.trim_start_matches("qdi_");
    assert!(!logs.contains(body), "the token body was logged");
    for window in body.as_bytes().windows(8) {
        let fragment = std::str::from_utf8(window).expect("hex is ascii");
        assert!(
            !logs.contains(fragment),
            "an 8-character token fragment ({fragment}) was logged"
        );
    }
    // The device is still identifiable: id + digest prefix are the only
    // token-derived values, and both are expected in the log.
    assert!(logs.contains(&record.id), "device_id missing from the logs");
    assert!(
        logs.contains(record.token_sha256_prefix()),
        "token_sha256 prefix missing from the logs"
    );
    // The legacy secret must not leak either.
    assert!(
        !logs.contains(LEGACY_SECRET),
        "the legacy secret was logged"
    );
}
