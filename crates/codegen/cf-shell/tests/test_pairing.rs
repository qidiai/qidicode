//! I4-A2 acceptance: one-time pairing codes (`POST /pair`) and the code table.
//!
//! Every bullet of `docs/mobile/i4-a2-pairing-keystore.md` §3 "Pairing Core" has
//! a test here; the acceptance item is quoted in each test's doc comment.
//!
//! The HTTP cases run against a real `run_ws_adapter` server — the same
//! transport `qidi agent serve` uses — so "200", "401" and "101" below are
//! genuine statuses from a complete request, not simulations of a decision
//! function. `101` means the token minted by `/pair` really authenticated a
//! WebSocket upgrade.
//!
//! `qidi agent pairing create` shares [`PairingStore::create`] with the CLI
//! (`cf-pager-bin`'s `run_pairing_command`, covered by the argv tests in
//! `cf-pager/src/app/cli.rs` and by `cargo check -p cf-pager-bin`), so the
//! "prints `pair_` + 32 hex, stores only sha256" contract is exercised at the
//! exact function both callers use.

#![cfg(unix)]

#[path = "common/leader_hub.rs"]
mod leader_hub;

use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use cf_shell::agent::ServerConfig;
use cf_shell::agent::device_store::{DeviceStore, hash_token};
use cf_shell::agent::pairing_store::{
    CODE_LEN, CODE_PREFIX, DEFAULT_TTL_SECS, MIN_TTL_SECS, PAIRING_STORE_FILE, PairingStore,
    hash_code, is_well_formed_code,
};
use cf_shell::agent::ws_adapter::{LeaderAttachment, run_ws_adapter};
use serial_test::serial;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// Stand-in for `QIDI_AGENT_SECRET` (>= 32 bytes, no whitespace).
const LEGACY_SECRET: &str = "i4-a2-pairing-legacy-shared-secret-0123456789";
const TIMEOUT: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// harness
// ---------------------------------------------------------------------------

/// A running transport plus everything that must outlive it.
struct TestServer {
    addr: SocketAddr,
    task: JoinHandle<anyhow::Result<()>>,
    leader: leader_hub::TestLeader,
    /// Pairing table this server reads (re-read on mtime change).
    pairing_path: PathBuf,
    /// Device table this server authenticates against.
    device_path: PathBuf,
}

impl TestServer {
    fn pairing(&self) -> PairingStore {
        PairingStore::load(&self.pairing_path).expect("pairing store")
    }

    fn devices(&self) -> DeviceStore {
        DeviceStore::load(&self.device_path).expect("device store")
    }

    async fn shutdown(self) {
        self.task.abort();
        let _ = tokio::time::timeout(TIMEOUT, self.task).await;
        self.leader.shutdown().await;
    }
}

/// Start a real WebSocket transport over `dir` with a hermetic fake leader.
///
/// `allow_legacy_secret` is left `true`: `/pair` must work without any legacy
/// secret setup (§1.3, "不要求已有 `--secret`").
async fn start_server(dir: &Path) -> TestServer {
    let pairing_path = dir.join(PAIRING_STORE_FILE);
    let device_path = dir.join("agent_devices.json");
    let leader = leader_hub::TestLeader::start().await;
    let addr = free_port().await;
    let config = ServerConfig {
        bind_addr: addr,
        secret: LEGACY_SECRET.to_string(),
        device_store_path: device_path.clone(),
        pairing_store_path: pairing_path.clone(),
        allow_legacy_secret: true,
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
        pairing_path,
        device_path,
    }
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

/// One parsed HTTP response.
struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|error| panic!("body is not JSON ({error}): {:?}", self.body))
    }

    /// The stable `error` code of a failure body.
    fn error_code(&self) -> String {
        self.json()["error"]
            .as_str()
            .unwrap_or_else(|| panic!("no error code in {:?}", self.body))
            .to_string()
    }
}

/// Send one HTTP request over a fresh connection and parse the response.
async fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    headers: &[(&str, &str)],
) -> HttpResponse {
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }

    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    stream.flush().await.expect("flush request");
    let mut response = Vec::new();
    tokio::time::timeout(TIMEOUT, stream.read_to_end(&mut response))
        .await
        .expect("response timed out")
        .expect("read response");
    parse_response(&response)
}

/// `POST /pair` with a JSON body.
async fn post_pair(addr: SocketAddr, body: &str) -> HttpResponse {
    http_request(
        addr,
        "POST",
        "/pair",
        Some(body),
        &[("content-type", "application/json")],
    )
    .await
}

/// `POST /pair` with `{"code": ..., "deviceName": ...}`.
async fn redeem_over_http(addr: SocketAddr, code: &str, device_name: Option<&str>) -> HttpResponse {
    let body = match device_name {
        Some(name) => serde_json::json!({ "code": code, "deviceName": name }).to_string(),
        None => serde_json::json!({ "code": code }).to_string(),
    };
    post_pair(addr, &body).await
}

fn parse_response(bytes: &[u8]) -> HttpResponse {
    let text = String::from_utf8_lossy(bytes);
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((head, body)) => (head.to_string(), body.to_string()),
        None => (text.to_string(), String::new()),
    };
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no HTTP status in response head: {head:?}"));
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        })
        .collect();
    let response = HttpResponse {
        status,
        headers,
        body,
    };
    // hyper may frame a body as chunked; decode the single-shot cases we get
    // here so the assertions can read JSON directly.
    if response
        .header("transfer-encoding")
        .is_some_and(|value| value.contains("chunked"))
    {
        let raw = response.body;
        let mut decoded = String::new();
        for chunk in raw.split("\r\n") {
            let size = usize::from_str_radix(chunk.trim(), 16).unwrap_or(0);
            if chunk.trim().is_empty() || size == 0 {
                continue;
            }
            if chunk.trim().chars().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            decoded.push_str(chunk);
        }
        return HttpResponse {
            body: decoded,
            ..response
        };
    }
    response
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

fn parse_status(bytes: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().next()?;
    let code = line.split_whitespace().nth(1)?;
    code.parse().ok()
}

/// Attempt a real WebSocket upgrade with a device token and return the status.
///
/// `101` proves the token minted by `/pair` is a working credential; `401`
/// proves it is not.
async fn token_status(addr: SocketAddr, token: &str) -> u16 {
    let request = format!(
        "GET /ws?server-key={token} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\nOrigin: https://appassets.androidplatform.net\r\n\r\n"
    );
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

// ---------------------------------------------------------------------------
// log capture (acceptance: logs carry no plaintext code and no token)
// ---------------------------------------------------------------------------

/// `MakeWriter` that appends every formatted trace line to a shared buffer.
#[derive(Clone, Default)]
struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
    type Writer = CaptureWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Install the capturing subscriber once per test binary and return its buffer.
fn capture_logs() -> Arc<Mutex<Vec<u8>>> {
    static BUFFER: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();
    BUFFER
        .get_or_init(|| {
            let buffer = Arc::new(Mutex::new(Vec::new()));
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(CaptureWriter(buffer.clone()))
                .finish();
            // Other tests in this binary may run concurrently; the assertions
            // only look for values that are unique to their own run.
            let _ = tracing::subscriber::set_global_default(subscriber);
            buffer
        })
        .clone()
}

fn captured(buffer: &Arc<Mutex<Vec<u8>>>) -> String {
    String::from_utf8_lossy(
        &buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
    .to_string()
}

// ---------------------------------------------------------------------------
// §3 — `create` prints `pair_` + 32 hex; the file holds only the sha256
// ---------------------------------------------------------------------------

#[test]
fn acceptance_create_mints_a_pair_code_and_persists_only_the_digest() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(PAIRING_STORE_FILE);
    let store = PairingStore::load(&path).expect("load");
    let (record, code) = store
        .create(Duration::from_secs(DEFAULT_TTL_SECS), Some("Pixel 8"))
        .expect("create");

    // `pair_` + 32 lowercase hex characters (128 bits), 37 bytes total.
    assert!(code.starts_with(CODE_PREFIX), "got {code}");
    assert_eq!(code.len(), CODE_LEN);
    assert_eq!(CODE_LEN, 37);
    let hex = code.trim_start_matches(CODE_PREFIX);
    assert_eq!(hex.len(), 32, "got {hex}");
    assert!(
        hex.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "expected 32 lowercase hex chars, got {hex}"
    );
    assert!(is_well_formed_code(&code));

    // What lands on disk is the digest — never the code.
    let raw = std::fs::read_to_string(&path).expect("read table");
    assert!(!raw.contains(&code), "plaintext code leaked to disk: {raw}");
    assert!(
        !raw.contains(hex),
        "plaintext code body leaked to disk: {raw}"
    );
    assert!(raw.contains(&record.code_sha256));
    assert_eq!(record.code_sha256, hash_code(&code));
    assert_eq!(record.code_sha256.len(), 64);
    assert!(record.used_at.is_none());
    assert_eq!(record.device_name.as_deref(), Some("Pixel 8"));
}

// ---------------------------------------------------------------------------
// §3 — the table is 0600, written atomically, and a corrupt file fails closed
// ---------------------------------------------------------------------------

#[test]
fn acceptance_pairing_table_is_0600_and_a_corrupt_file_fails_closed() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("qidi-home").join(PAIRING_STORE_FILE);
    let store = PairingStore::load(&path).expect("load");
    let (_record, code) = store
        .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
        .expect("create");

    let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
    // Atomic write: no temp file is left behind next to the table.
    let siblings: Vec<String> = std::fs::read_dir(path.parent().expect("parent"))
        .expect("read dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(siblings, vec![PAIRING_STORE_FILE.to_string()]);

    // Corrupt: loading errors out (a server refuses to start), and a running
    // handle fails closed instead of guessing.
    let devices = DeviceStore::load(dir.path().join("agent_devices.json")).expect("devices");
    std::fs::write(&path, b"garbage").expect("corrupt the table");
    assert!(
        PairingStore::load(&path).is_err(),
        "corrupt must be an error"
    );
    assert!(
        store.redeem(&code, None, &devices).is_err(),
        "a corrupt table must not redeem the code"
    );
    assert!(devices.list().expect("devices").is_empty());
}

// ---------------------------------------------------------------------------
// §3 — `/pair` returns a token that upgrades a WebSocket
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_pair_returns_a_token_that_upgrades_the_websocket() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;

    let (record, code) = server
        .pairing()
        .create(Duration::from_secs(DEFAULT_TTL_SECS), Some("Pixel 8"))
        .expect("create");

    let response = redeem_over_http(server.addr, &code, Some("Pixel 8")).await;
    assert_eq!(response.status, 200, "body: {:?}", response.body);
    let body = response.json();
    let token = body["token"].as_str().expect("token").to_string();
    let device_id = body["deviceId"].as_str().expect("deviceId").to_string();
    assert!(token.starts_with("qdi_"), "got {token}");
    assert_eq!(token.len(), 68);
    assert!(device_id.starts_with("dev_"), "got {device_id}");

    // The token was really enrolled and the code really burned.
    assert!(server.devices().verify(&token).is_some());
    let pairing = server.pairing().list().expect("list");
    assert_eq!(pairing[0].id, record.id);
    assert!(pairing[0].used_at.is_some(), "the code must be marked used");

    // §3: "WS 用该 token 可 101".
    assert_eq!(
        token_status(server.addr, &token).await,
        101,
        "the token minted by /pair must authenticate a WebSocket upgrade"
    );

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §3 — a code works exactly once; the second redemption is 401
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_the_same_code_cannot_be_redeemed_twice() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;
    let (_record, code) = server
        .pairing()
        .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
        .expect("create");

    let first = redeem_over_http(server.addr, &code, None).await;
    assert_eq!(first.status, 200, "body: {:?}", first.body);

    let second = redeem_over_http(server.addr, &code, None).await;
    assert_eq!(second.status, 401);
    assert_eq!(second.error_code(), "invalid_or_expired_code");
    // The replay created no second device.
    assert_eq!(server.devices().list().expect("devices").len(), 1);

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §3 — an expired code is 401 (and is not consumed)
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_an_expired_code_is_401() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;

    // Mint with the shortest allowed TTL, then move the deadline into the past
    // by rewriting `expires_at`: the running server re-reads the table on mtime
    // change, so no sleep and no clock injection is needed here.
    let (record, code) = server
        .pairing()
        .create(Duration::from_secs(MIN_TTL_SECS), None)
        .expect("create");
    let expired_at = "2020-01-01T00:00:00Z";
    let table = serde_json::json!({
        "codes": [{
            "id": record.id,
            "code_sha256": record.code_sha256,
            "created_at": "2019-12-31T23:59:00Z",
            "expires_at": expired_at,
            "used_at": null,
        }]
    });
    std::fs::write(
        &server.pairing_path,
        serde_json::to_vec_pretty(&table).expect("serialize"),
    )
    .expect("write expired table");

    let response = redeem_over_http(server.addr, &code, None).await;
    assert_eq!(response.status, 401, "body: {:?}", response.body);
    assert_eq!(response.error_code(), "invalid_or_expired_code");
    assert!(server.devices().list().expect("devices").is_empty());

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §3 — unknown / expired / used are indistinguishable
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_unknown_expired_and_used_codes_are_indistinguishable() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;

    // One used code.
    let (_used_record, used_code) = server
        .pairing()
        .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
        .expect("create");
    let redeemed = redeem_over_http(server.addr, &used_code, None).await;
    assert_eq!(redeemed.status, 200, "body: {:?}", redeemed.body);

    // One expired code.
    let (expired_record, expired_code) = server
        .pairing()
        .create(Duration::from_secs(MIN_TTL_SECS), None)
        .expect("create");
    let mut table = server.pairing().list().expect("list");
    for record in &mut table {
        if record.id == expired_record.id {
            record.expires_at = "2020-01-01T00:00:00Z".to_string();
        }
    }
    std::fs::write(
        &server.pairing_path,
        serde_json::to_vec_pretty(&serde_json::json!({ "codes": table })).expect("serialize"),
    )
    .expect("write expired table");

    // One unknown code.
    let unknown_code = format!("pair_{}", "0".repeat(32));

    let used = redeem_over_http(server.addr, &used_code, None).await;
    let expired = redeem_over_http(server.addr, &expired_code, None).await;
    let unknown = redeem_over_http(server.addr, &unknown_code, None).await;

    for (label, response) in [
        ("used", &used),
        ("expired", &expired),
        ("unknown", &unknown),
    ] {
        assert_eq!(response.status, 401, "{label} must be 401");
        assert_eq!(
            response.error_code(),
            "invalid_or_expired_code",
            "{label} must use the shared error code"
        );
        assert_eq!(
            response.body, used.body,
            "{label} must not be distinguishable from the others by body"
        );
    }

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §3 — a device-table write failure is 500 and does NOT consume the code
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_a_device_store_failure_returns_500_and_keeps_the_code() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;
    let (_record, code) = server
        .pairing()
        .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
        .expect("create");

    // Inject the failure: the atomic rename in the device store cannot replace
    // a directory, so `DeviceStore::create` fails.
    std::fs::create_dir(&server.device_path).expect("block the device table");
    let failed = redeem_over_http(server.addr, &code, None).await;
    assert_eq!(failed.status, 500, "body: {:?}", failed.body);
    assert_eq!(failed.error_code(), "pairing_failed");
    assert!(
        server.pairing().list().expect("list")[0].used_at.is_none(),
        "a failed redemption must not consume the code"
    );

    // Operator fixes the device table and the same code still works.
    std::fs::remove_dir(&server.device_path).expect("unblock the device table");
    let retried = redeem_over_http(server.addr, &code, None).await;
    assert_eq!(retried.status, 200, "body: {:?}", retried.body);
    let token = retried.json()["token"].as_str().expect("token").to_string();
    assert!(server.devices().verify(&token).is_some());
    assert!(server.pairing().list().expect("list")[0].used_at.is_some());

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §3 — OPTIONS 204 + CORS headers
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_options_pairing_returns_204_with_cors_headers() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;

    let response = http_request(
        server.addr,
        "OPTIONS",
        "/pair",
        None,
        &[
            ("origin", "https://appassets.androidplatform.net"),
            ("access-control-request-method", "POST"),
            ("access-control-request-headers", "content-type"),
        ],
    )
    .await;
    assert_eq!(response.status, 204, "body: {:?}", response.body);
    assert_eq!(response.header("access-control-allow-origin"), Some("*"));
    let methods = response
        .header("access-control-allow-methods")
        .expect("allow-methods")
        .to_string();
    assert!(methods.contains("POST"), "got {methods}");
    assert!(methods.contains("OPTIONS"), "got {methods}");
    assert_eq!(
        response.header("access-control-allow-headers"),
        Some("content-type")
    );
    assert!(response.body.is_empty(), "204 carries no body");

    // The POST responses carry the same origin header, so a browser can read
    // the token.
    let unknown = redeem_over_http(server.addr, &format!("pair_{}", "1".repeat(32)), None).await;
    assert_eq!(unknown.status, 401);
    assert_eq!(unknown.header("access-control-allow-origin"), Some("*"));

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §3 — logs never contain the code or the token
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_logs_never_contain_the_code_or_the_token() {
    let logs = capture_logs();
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;
    let (_record, code) = server
        .pairing()
        .create(Duration::from_secs(DEFAULT_TTL_SECS), Some("Pixel 8"))
        .expect("create");

    let success = redeem_over_http(server.addr, &code, Some("Pixel 8")).await;
    assert_eq!(success.status, 200, "body: {:?}", success.body);
    let token = success.json()["token"].as_str().expect("token").to_string();

    // A failing attempt logs too: the code it carried must not appear either.
    let unknown = format!("pair_{}", "c".repeat(32));
    let rejected = redeem_over_http(server.addr, &unknown, None).await;
    assert_eq!(rejected.status, 401);

    let text = captured(&logs);
    // The capture really saw this test's traffic (guards against a vacuous pass).
    assert!(
        text.contains("Pairing code redeemed"),
        "the /pair success line was not captured; capture saw {} bytes",
        text.len()
    );
    for secret in [&code, &token] {
        assert!(
            !text.contains(secret.as_str()),
            "logs leaked a plaintext secret ({secret})"
        );
    }
    assert!(
        !text.contains(code.trim_start_matches(CODE_PREFIX)),
        "logs leaked the code body"
    );
    assert!(
        !text.contains(unknown.trim_start_matches(CODE_PREFIX)),
        "logs leaked the rejected code body"
    );
    // The digest prefix is allowed — it is not a credential.
    assert!(
        text.contains("pairing_id=pair_"),
        "expected the row id in logs"
    );

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §3 — 5 attempts per 60s per IP
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_pair_is_rate_limited_to_five_attempts_per_minute() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;

    for attempt in 1..=5 {
        let response =
            redeem_over_http(server.addr, &format!("pair_{}", "a".repeat(32)), None).await;
        assert_eq!(
            response.status, 401,
            "attempt {attempt} must be a plain 401"
        );
    }
    let limited = redeem_over_http(server.addr, &format!("pair_{}", "a".repeat(32)), None).await;
    assert_eq!(limited.status, 429);
    assert_eq!(limited.error_code(), "rate_limited");
    assert_eq!(
        limited.header("access-control-allow-origin"),
        Some("*"),
        "even a 429 stays readable by the phone"
    );

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §1.2 — codes minted by another process reach a running server (mtime re-read)
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_a_code_created_after_start_is_redeemable() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;
    assert!(
        server.pairing().list().expect("list").is_empty(),
        "the server starts with an empty table"
    );

    // A separate `qidi agent pairing create` process.
    let (record, code) = PairingStore::load(&server.pairing_path)
        .expect("cli handle")
        .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
        .expect("create");

    let response = redeem_over_http(server.addr, &code, None).await;
    assert_eq!(response.status, 200, "body: {:?}", response.body);
    assert!(response.json()["deviceId"].as_str().is_some());

    // The server's own view of the table is up to date, and the row is spent.
    let listed = server.pairing().list().expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, record.id);
    assert!(listed[0].used_at.is_some());

    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// §1.3 — 400 invalid_request for missing/malformed fields
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_malformed_requests_are_400_invalid_request() {
    // Every attempt counts against the 5/60s budget (that is the point of the
    // limiter), so the cases are split across two fresh servers.
    let cases: Vec<(&str, String)> = vec![
        ("empty body", String::new()),
        ("not json", "code=pair_x".to_string()),
        ("missing code", "{}".to_string()),
        ("code is not a string", r#"{"code":42}"#.to_string()),
        (
            "wrong prefix",
            format!(r#"{{"code":"pairs_{}"}}"#, "a".repeat(32)),
        ),
        ("too short", r#"{"code":"pair_abc"}"#.to_string()),
        (
            "not hex",
            format!(r#"{{"code":"pair_{}"}}"#, "z".repeat(32)),
        ),
    ];

    for batch in cases.chunks(4) {
        let dir = TempDir::new().expect("temp dir");
        let server = start_server(dir.path()).await;
        for (label, body) in batch {
            let response = post_pair(server.addr, body).await;
            assert_eq!(response.status, 400, "{label} must be 400 (body {body:?})");
            assert_eq!(response.error_code(), "invalid_request", "{label}");
        }
        // Nothing was enrolled by any of them.
        assert!(server.devices().list().expect("devices").is_empty());
        server.shutdown().await;
    }
}

// ---------------------------------------------------------------------------
// §1.3 — the token appears only in the response body
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial]
async fn acceptance_the_token_never_appears_in_the_pairing_table() {
    let dir = TempDir::new().expect("temp dir");
    let server = start_server(dir.path()).await;
    let (_record, code) = server
        .pairing()
        .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
        .expect("create");

    let response = redeem_over_http(server.addr, &code, None).await;
    assert_eq!(response.status, 200, "body: {:?}", response.body);
    let token = response.json()["token"]
        .as_str()
        .expect("token")
        .to_string();

    // Pairing table: digests only, no token, no code.
    let pairing_raw = std::fs::read_to_string(&server.pairing_path).expect("read pairing table");
    assert!(!pairing_raw.contains(&token));
    assert!(!pairing_raw.contains(&code));
    assert!(!pairing_raw.contains(token.trim_start_matches("qdi_")));

    // Device table: the token's digest only.
    let devices_raw = std::fs::read_to_string(&server.device_path).expect("read device table");
    assert!(!devices_raw.contains(&token));
    assert!(devices_raw.contains(&hash_token(&token)));

    server.shutdown().await;
}
