//! Security primitives for the remote agent WebSocket server (`qidi agent serve`).
//!
//! This module is deliberately free of axum/tokio state so every primitive can be
//! exercised by plain unit tests:
//!
//! * [`validate_secret`] — the operator must supply a strong secret; nothing is
//!   auto-generated and nothing is ever echoed to the log.
//! * [`constant_time_eq`] — byte-wise, constant-time comparison used for bearer
//!   tokens and `?server-key=` tokens.
//! * [`OriginPolicy`] — browser `Origin` allow-list (non-browser clients and the
//!   Android WebView synthetic origin are allowed by default).
//! * [`AuthRateLimiter`] — in-memory, per-source failed-auth throttling.
//! * [`authorize`] — per-device token check with an explicit legacy-secret
//!   fallback (I4-A).
//!
//! Multi-client routing and TLS termination remain out of scope (tunnel
//! responsibilities).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tracing::warn;

use crate::agent::device_store::{DeviceRecord, DeviceStore, TokenMatch};

/// Minimum accepted secret length in bytes.
pub const MIN_SECRET_LEN: usize = 32;

/// Default maximum failed auth attempts per source inside [`AUTH_FAILURE_WINDOW`].
pub const DEFAULT_MAX_AUTH_FAILURES: u32 = 5;

/// Sliding window used by [`AuthRateLimiter`].
pub const AUTH_FAILURE_WINDOW: Duration = Duration::from_secs(60);

/// Default cap on concurrent WebSocket connections.
pub const DEFAULT_MAX_CONNECTIONS: usize = 32;

/// Synthetic origin used by Android WebView (`WebViewAssetLoader`).
pub const ANDROID_WEBVIEW_ORIGIN: &str = "https://appassets.androidplatform.net";

/// Only prune the failure map once it grows past this many tracked sources, so
/// the common case stays allocation-free.
const PRUNE_THRESHOLD: usize = 1024;

/// Errors returned by [`validate_secret`].
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// Neither `--secret` nor `QIDI_AGENT_SECRET` was provided.
    #[error(
        "no agent secret provided: pass --secret <token> (min {MIN_SECRET_LEN} bytes) or set QIDI_AGENT_SECRET"
    )]
    Missing,
    /// Secret is shorter than [`MIN_SECRET_LEN`] bytes.
    #[error("agent secret must be at least {MIN_SECRET_LEN} bytes long (got {len})")]
    TooShort {
        /// Observed length in bytes.
        len: usize,
    },
    /// Secret contains whitespace (including leading/trailing) or control chars.
    #[error("agent secret must not contain whitespace or control characters")]
    InvalidCharacters,
}

/// Validate an operator-supplied agent secret.
///
/// Returns the secret unchanged when it is acceptable. Leading/trailing
/// whitespace is rejected (not trimmed) so that a shell-quoting mistake cannot
/// silently produce a secret the operator cannot reproduce.
pub fn validate_secret(secret: Option<&str>) -> Result<&str, SecretError> {
    let secret = secret.ok_or(SecretError::Missing)?;
    if secret.len() < MIN_SECRET_LEN {
        return Err(SecretError::TooShort { len: secret.len() });
    }
    if secret.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SecretError::InvalidCharacters);
    }
    Ok(secret)
}

/// Constant-time string comparison.
///
/// Returns `false` immediately on length mismatch (length is not considered
/// secret here), otherwise compares every byte with an OR-accumulated XOR so the
/// running time does not depend on where the first difference occurs.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// The credential a request presented, extracted from the two places a client
/// may put it.
///
/// The `Authorization: Bearer <token>` header wins over the `?server-key=`
/// query parameter: the query string ends up in access logs and browser
/// history, so a client that sends both means the header value.
pub fn candidate_token<'a>(
    authorization: Option<&'a str>,
    server_key: Option<&'a str>,
) -> Option<&'a str> {
    if let Some(token) = authorization.and_then(|value| value.strip_prefix("Bearer ")) {
        return Some(token);
    }
    server_key
}

/// The credential a request was authenticated with.
#[derive(Debug, Clone)]
pub enum AuthGrant {
    /// A live device token; carries the device it belongs to.
    Device(DeviceRecord),
    /// The shared `--secret` / `QIDI_AGENT_SECRET` escape hatch.
    LegacySecret,
}

/// Result of [`authorize`].
#[derive(Debug, Clone)]
pub enum AuthDecision {
    /// The request may proceed.
    Granted(AuthGrant),
    /// The credential is valid but belongs to a revoked device. Always
    /// rejected — falling back to the legacy secret here would make revocation
    /// unenforceable for a phone that still knows the old shared secret.
    RevokedDevice(DeviceRecord),
    /// No credential matched.
    Denied,
}

/// Authenticate one connection attempt.
///
/// Order of precedence (frozen in `docs/mobile/i4-device-token-release.md`
/// §1.3):
///
/// 1. a token that matches an **active** device;
/// 2. otherwise, when `allow_legacy_secret` is set, the shared `legacy_secret`;
/// 3. otherwise the attempt is denied.
///
/// A token belonging to a **revoked** device short-circuits to
/// [`AuthDecision::RevokedDevice`] before step 2 and is never compared against
/// the legacy secret.
pub fn authorize(
    supplied: Option<&str>,
    devices: &DeviceStore,
    legacy_secret: Option<&str>,
    allow_legacy_secret: bool,
) -> AuthDecision {
    let Some(supplied) = supplied else {
        return AuthDecision::Denied;
    };

    match devices.resolve(supplied) {
        TokenMatch::Active(record) => return AuthDecision::Granted(AuthGrant::Device(record)),
        TokenMatch::Revoked(record) => return AuthDecision::RevokedDevice(record),
        TokenMatch::Unknown => {}
    }

    if allow_legacy_secret
        && let Some(secret) = legacy_secret
        && constant_time_eq(supplied, secret)
    {
        return AuthDecision::Granted(AuthGrant::LegacySecret);
    }

    AuthDecision::Denied
}

/// Allow-list for the HTTP `Origin` header on WebSocket upgrades.
///
/// Policy:
/// * a missing (or empty) `Origin` is allowed — those are non-browser clients;
/// * [`ANDROID_WEBVIEW_ORIGIN`] is always allowed;
/// * anything else must be added explicitly via `--allowed-origin`.
#[derive(Debug, Clone)]
pub struct OriginPolicy {
    allowed: Vec<String>,
}

impl OriginPolicy {
    /// Build a policy from extra `--allowed-origin` values.
    ///
    /// Values are normalized (scheme/host case folded, default ports and
    /// trailing slashes removed). Unparsable values are ignored with a warning.
    pub fn new<S: AsRef<str>>(extra_origins: impl IntoIterator<Item = S>) -> Self {
        let mut allowed = vec![ANDROID_WEBVIEW_ORIGIN.to_string()];
        for raw in extra_origins {
            let raw = raw.as_ref();
            match normalize_origin(raw) {
                Some(origin) => {
                    if !allowed.contains(&origin) {
                        allowed.push(origin);
                    }
                }
                None => warn!(
                    origin = raw,
                    "ignoring unparsable --allowed-origin value (expected scheme://host[:port])"
                ),
            }
        }
        Self { allowed }
    }

    /// The normalized allow-list, including the Android WebView origin.
    pub fn allowed_origins(&self) -> &[String] {
        &self.allowed
    }

    /// Whether a request with this `Origin` header may proceed.
    pub fn is_allowed(&self, origin: Option<&str>) -> bool {
        let Some(origin) = origin else {
            return true;
        };
        let origin = origin.trim();
        if origin.is_empty() {
            return true;
        }
        match normalize_origin(origin) {
            Some(normalized) => self.allowed.contains(&normalized),
            None => false,
        }
    }
}

impl Default for OriginPolicy {
    fn default() -> Self {
        Self::new(Vec::<String>::new())
    }
}

/// Normalize an `Origin`-style value to `scheme://host[:port]`.
///
/// Returns `None` for anything that is not an absolute http(s) origin (e.g. the
/// opaque `null` origin emitted by sandboxed documents).
fn normalize_origin(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }

    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }

    let (host, port) = split_host_port(authority)?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }

    let default_port = if scheme == "http" { "80" } else { "443" };
    Some(match port {
        Some(port) if port != default_port => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    })
}

/// Split `host[:port]`, supporting bracketed IPv6 literals.
fn split_host_port(authority: &str) -> Option<(String, Option<String>)> {
    if let Some(after_bracket) = authority.strip_prefix('[') {
        let (inner, rest) = after_bracket.split_once(']')?;
        if inner.is_empty() {
            return None;
        }
        return match rest {
            "" => Some((format!("[{inner}]"), None)),
            _ => {
                let port = rest.strip_prefix(':')?;
                Some((format!("[{inner}]"), Some(validate_port(port)?)))
            }
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host.to_string(), Some(validate_port(port)?))),
        None => Some((authority.to_string(), None)),
    }
}

/// Accept only all-digit, non-empty ports.
fn validate_port(port: &str) -> Option<String> {
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(port.to_string())
}

/// In-memory, per-source limiter for failed WebSocket authentications.
///
/// The state never leaves the process. Each source **IP** gets a fixed window
/// starting at its first recorded failure; once [`AuthRateLimiter::max_failures`]
/// is reached the source is rejected until the window expires.
///
/// The key is [`IpAddr`], never `SocketAddr`: TCP source ports change on every
/// connection, so keying by `SocketAddr` would let a client bypass the budget
/// simply by reconnecting.
#[derive(Debug)]
pub struct AuthRateLimiter {
    max_failures: u32,
    window: Duration,
    failures: Mutex<HashMap<IpAddr, FailureRecord>>,
}

#[derive(Debug, Clone, Copy)]
struct FailureRecord {
    count: u32,
    window_start: Instant,
}

impl AuthRateLimiter {
    /// Create a limiter allowing `max_failures` failures per `window`.
    pub fn new(max_failures: u32, window: Duration) -> Self {
        Self {
            max_failures: max_failures.max(1),
            window,
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Maximum failures allowed inside one window.
    pub fn max_failures(&self) -> u32 {
        self.max_failures
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<IpAddr, FailureRecord>> {
        // A poisoned map only means some other request panicked mid-update; the
        // counts themselves stay usable, so recover instead of propagating.
        self.failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Whether this source has exhausted its failure budget.
    pub fn is_limited(&self, ip: &IpAddr) -> bool {
        self.is_limited_at(ip, Instant::now())
    }

    /// [`Self::is_limited`] with an explicit clock (test seam).
    pub fn is_limited_at(&self, ip: &IpAddr, now: Instant) -> bool {
        let failures = self.lock();
        match failures.get(ip) {
            Some(record) if now.saturating_duration_since(record.window_start) < self.window => {
                record.count >= self.max_failures
            }
            _ => false,
        }
    }

    /// Record a failed authentication; returns the count inside the window.
    pub fn record_failure(&self, ip: &IpAddr) -> u32 {
        self.record_failure_at(ip, Instant::now())
    }

    /// [`Self::record_failure`] with an explicit clock (test seam).
    pub fn record_failure_at(&self, ip: &IpAddr, now: Instant) -> u32 {
        let mut failures = self.lock();
        self.prune(&mut failures, now);

        let record = failures.entry(*ip).or_insert(FailureRecord {
            count: 0,
            window_start: now,
        });
        if now.saturating_duration_since(record.window_start) >= self.window {
            record.count = 0;
            record.window_start = now;
        }
        record.count = record.count.saturating_add(1);
        record.count
    }

    /// Clear the failure count for a source after a successful authentication.
    pub fn record_success(&self, ip: &IpAddr) {
        self.lock().remove(ip);
    }

    /// Tracked source count (test/diagnostic helper).
    pub fn tracked_sources(&self) -> usize {
        self.lock().len()
    }

    fn prune(&self, failures: &mut HashMap<IpAddr, FailureRecord>, now: Instant) {
        if failures.len() <= PRUNE_THRESHOLD {
            return;
        }
        let window = self.window;
        failures.retain(|_, record| now.saturating_duration_since(record.window_start) < window);
    }
}

impl Default for AuthRateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_AUTH_FAILURES, AUTH_FAILURE_WINDOW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_SECRET: &str = "0123456789abcdef0123456789abcdef";

    fn peer_ip(n: u32) -> IpAddr {
        IpAddr::V4(std::net::Ipv4Addr::from(n))
    }

    // ---- validate_secret ---------------------------------------------------

    #[test]
    fn validate_secret_rejects_missing() {
        assert_eq!(validate_secret(None), Err(SecretError::Missing));
    }

    #[test]
    fn validate_secret_rejects_short() {
        assert_eq!(
            validate_secret(Some("short-secret")),
            Err(SecretError::TooShort { len: 12 })
        );
        assert_eq!(
            validate_secret(Some("")),
            Err(SecretError::TooShort { len: 0 })
        );
    }

    #[test]
    fn validate_secret_rejects_whitespace() {
        // 31 chars + a leading space = 32 bytes, so length alone must not pass.
        assert_eq!(
            validate_secret(Some(" 0123456789abcdef0123456789abcde")),
            Err(SecretError::InvalidCharacters)
        );
        // Interior whitespace.
        assert_eq!(
            validate_secret(Some("0123456789abcdef 123456789abcdef")),
            Err(SecretError::InvalidCharacters)
        );
        // Trailing newline (shell quoting accident / control char).
        assert_eq!(
            validate_secret(Some("0123456789abcdef0123456789abcdef\n")),
            Err(SecretError::InvalidCharacters)
        );
        assert_eq!(
            validate_secret(Some("0123456789abcdef0123456789abcde\t")),
            Err(SecretError::InvalidCharacters)
        );
    }

    #[test]
    fn validate_secret_accepts_valid() {
        assert_eq!(validate_secret(Some(VALID_SECRET)), Ok(VALID_SECRET));
        // Exactly the minimum length is fine.
        let min = "a".repeat(MIN_SECRET_LEN);
        assert_eq!(validate_secret(Some(&min)), Ok(min.as_str()));
        // Non-ASCII secrets are allowed (byte length is what matters).
        let unicode = "密钥".repeat(11); // 66 bytes
        assert!(validate_secret(Some(&unicode)).is_ok());
    }

    // ---- constant_time_eq --------------------------------------------------

    #[test]
    fn constant_time_eq_matches() {
        assert!(constant_time_eq("", ""));
        assert!(constant_time_eq(VALID_SECRET, VALID_SECRET));
        assert!(constant_time_eq("密钥-abc", "密钥-abc"));
    }

    #[test]
    fn constant_time_eq_rejects_different() {
        assert!(!constant_time_eq("abcdef", "abcdeg"));
        assert!(!constant_time_eq("abcdef", "abcde"));
        assert!(!constant_time_eq("abcde", "abcdef"));
    }

    #[test]
    fn constant_time_eq_rejects_length_mismatch() {
        assert!(!constant_time_eq("", "a"));
        assert!(!constant_time_eq("abc", "abcd"));
        // Same prefix, longer expected secret.
        assert!(!constant_time_eq(
            "0123456789abcdef",
            "0123456789abcdef0123456789abcdef"
        ));
    }

    // ---- OriginPolicy ------------------------------------------------------

    #[test]
    fn origin_policy_allows_missing_origin() {
        let policy = OriginPolicy::default();
        assert!(policy.is_allowed(None));
        assert!(policy.is_allowed(Some("")));
        assert!(policy.is_allowed(Some("   ")));
    }

    #[test]
    fn origin_policy_allows_android_webview_by_default() {
        let policy = OriginPolicy::default();
        assert!(policy.is_allowed(Some(ANDROID_WEBVIEW_ORIGIN)));
        // Case-insensitive scheme/host.
        assert!(policy.is_allowed(Some("HTTPS://AppAssets.AndroidPlatform.NET")));
        // Trailing slash and default port are normalized away.
        assert!(policy.is_allowed(Some("https://appassets.androidplatform.net/")));
        assert!(policy.is_allowed(Some("https://appassets.androidplatform.net:443")));
        assert_eq!(policy.allowed_origins(), &[ANDROID_WEBVIEW_ORIGIN]);
    }

    #[test]
    fn origin_policy_allows_explicit_origins() {
        let policy = OriginPolicy::new(vec!["http://192.168.1.222:8080"]);
        assert!(policy.is_allowed(Some("http://192.168.1.222:8080")));
        // A non-default port is part of the identity of the origin.
        assert!(!policy.is_allowed(Some("http://192.168.1.222")));
        assert!(!policy.is_allowed(Some("http://192.168.1.222:9090")));
        // Default ports are normalized away on both sides.
        let policy_80 = OriginPolicy::new(vec!["http://192.168.1.222:80"]);
        assert!(policy_80.is_allowed(Some("http://192.168.1.222")));
        // Android origin still allowed alongside explicit ones.
        assert!(policy.is_allowed(Some(ANDROID_WEBVIEW_ORIGIN)));
        // Duplicates are collapsed.
        let deduped = OriginPolicy::new(vec![
            "https://example.com",
            "HTTPS://Example.COM:443/",
            ANDROID_WEBVIEW_ORIGIN,
        ]);
        assert_eq!(
            deduped.allowed_origins(),
            &[
                ANDROID_WEBVIEW_ORIGIN.to_string(),
                "https://example.com".to_string()
            ]
        );
    }

    #[test]
    fn origin_policy_rejects_unlisted_origin() {
        let policy = OriginPolicy::default();
        assert!(!policy.is_allowed(Some("https://evil.example")));
        assert!(!policy.is_allowed(Some("http://appassets.androidplatform.net")));
        assert!(!policy.is_allowed(Some("https://appassets.androidplatform.net.evil.example")));
        // Opaque origins cannot be allow-listed.
        assert!(!policy.is_allowed(Some("null")));
        assert!(!policy.is_allowed(Some("file://")));
        // Malformed values are rejected, not treated as absent.
        assert!(!policy.is_allowed(Some("not-an-origin")));
        assert!(!policy.is_allowed(Some("https://")));
    }

    // ---- AuthRateLimiter ---------------------------------------------------

    #[test]
    fn rate_limiter_allows_below_limit() {
        let limiter = AuthRateLimiter::new(5, Duration::from_secs(60));
        let peer = peer_ip(4001);
        assert!(!limiter.is_limited(&peer));
        for expected in 1..=4u32 {
            assert_eq!(limiter.record_failure(&peer), expected);
            assert!(
                !limiter.is_limited(&peer),
                "still below limit after {expected}"
            );
        }
        // One more failure exhausts the budget.
        assert_eq!(limiter.record_failure(&peer), 5);
        assert!(limiter.is_limited(&peer));
    }

    #[test]
    fn rate_limiter_blocks_after_limit() {
        let limiter = AuthRateLimiter::default();
        let peer = peer_ip(4002);
        let other = peer_ip(4003);
        for _ in 0..DEFAULT_MAX_AUTH_FAILURES {
            limiter.record_failure(&peer);
        }
        assert!(limiter.is_limited(&peer));
        // Other sources are unaffected.
        assert!(!limiter.is_limited(&other));
    }

    #[test]
    fn rate_limiter_window_expires() {
        let limiter = AuthRateLimiter::new(2, Duration::from_secs(60));
        let peer = peer_ip(4004);
        let start = Instant::now();
        limiter.record_failure_at(&peer, start);
        limiter.record_failure_at(&peer, start + Duration::from_secs(1));
        assert!(limiter.is_limited_at(&peer, start + Duration::from_secs(2)));

        // Just inside the window: still limited.
        assert!(limiter.is_limited_at(&peer, start + Duration::from_secs(59)));

        // Past the window: allowed again, and the next failure starts a new one.
        let after = start + Duration::from_secs(61);
        assert!(!limiter.is_limited_at(&peer, after));
        assert_eq!(limiter.record_failure_at(&peer, after), 1);
        assert!(!limiter.is_limited_at(&peer, after));
    }

    #[test]
    fn rate_limiter_success_resets() {
        let limiter = AuthRateLimiter::new(2, Duration::from_secs(60));
        let peer = peer_ip(4005);
        limiter.record_failure(&peer);
        limiter.record_failure(&peer);
        assert!(limiter.is_limited(&peer));
        assert_eq!(limiter.tracked_sources(), 1);

        limiter.record_success(&peer);
        assert!(!limiter.is_limited(&peer));
        assert_eq!(limiter.tracked_sources(), 0);
        // Budget is fully restored.
        assert_eq!(limiter.record_failure(&peer), 1);
        assert!(!limiter.is_limited(&peer));
    }

    #[test]
    fn rate_limiter_prunes_stale_sources() {
        let limiter = AuthRateLimiter::new(5, Duration::from_secs(60));
        let start = Instant::now();
        for n in 0..(PRUNE_THRESHOLD as u32 + 1) {
            limiter.record_failure_at(&peer_ip(n), start);
        }
        assert!(limiter.tracked_sources() > PRUNE_THRESHOLD);
        // A failure far past the window prunes everything stale.
        limiter.record_failure_at(&peer_ip(u32::MAX), start + Duration::from_secs(120));
        assert_eq!(limiter.tracked_sources(), 1);
    }

    /// The limiter must key on `IpAddr`: two connections from the same host but
    /// different source ports consume one shared failure budget.
    #[test]
    fn rate_limiter_shares_budget_across_source_ports() {
        let limiter = AuthRateLimiter::new(5, Duration::from_secs(60));
        let first: std::net::SocketAddr = "127.0.0.1:40001".parse().unwrap();
        let second: std::net::SocketAddr = "127.0.0.1:40002".parse().unwrap();
        assert_ne!(first, second, "test needs distinct source ports");
        assert_eq!(first.ip(), second.ip());

        for expected in 1..=5u32 {
            let observed = limiter.record_failure(&second.ip());
            assert_eq!(observed, expected);
        }
        assert!(limiter.is_limited(&first.ip()));
        assert_eq!(limiter.tracked_sources(), 1);
    }

    // ---- candidate_token ---------------------------------------------------

    #[test]
    fn candidate_token_prefers_the_bearer_header() {
        assert_eq!(
            candidate_token(Some("Bearer from-header"), Some("from-query")),
            Some("from-header")
        );
        assert_eq!(candidate_token(Some("Bearer only"), None), Some("only"));
        // A non-bearer scheme is not a credential; the query fallback still is.
        assert_eq!(candidate_token(Some("Basic abc"), Some("k")), Some("k"));
        assert_eq!(candidate_token(Some("Basic abc"), None), None);
        assert_eq!(candidate_token(None, Some("k")), Some("k"));
        assert_eq!(candidate_token(None, None), None);
    }

    // ---- authorize --------------------------------------------------------

    fn device_store() -> (tempfile::TempDir, crate::agent::device_store::DeviceStore) {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let store =
            crate::agent::device_store::DeviceStore::load(dir.path().join("agent_devices.json"))
                .expect("device store");
        (dir, store)
    }

    const LEGACY: &str = "legacy-shared-secret-0123456789ab";

    fn granted_device(decision: AuthDecision) -> DeviceRecord {
        match decision {
            AuthDecision::Granted(AuthGrant::Device(record)) => record,
            other => panic!("expected a device grant, got {other:?}"),
        }
    }

    #[test]
    fn authorize_accepts_an_active_device_token() {
        let (_dir, devices) = device_store();
        let (record, token) = devices.create("Pixel 8").expect("create");

        let matched = granted_device(authorize(Some(&token), &devices, Some(LEGACY), true));
        assert_eq!(matched.id, record.id);
    }

    #[test]
    fn authorize_falls_back_to_the_legacy_secret() {
        let (_dir, devices) = device_store();
        assert!(matches!(
            authorize(Some(LEGACY), &devices, Some(LEGACY), true),
            AuthDecision::Granted(AuthGrant::LegacySecret)
        ));
    }

    #[test]
    fn authorize_rejects_the_legacy_secret_when_disabled() {
        let (_dir, devices) = device_store();
        assert!(matches!(
            authorize(Some(LEGACY), &devices, Some(LEGACY), false),
            AuthDecision::Denied
        ));
        // Device tokens keep working with the fallback disabled.
        let (_record, token) = devices.create("Pixel 8").expect("create");
        assert!(matches!(
            authorize(Some(&token), &devices, Some(LEGACY), false),
            AuthDecision::Granted(AuthGrant::Device(_))
        ));
    }

    #[test]
    fn authorize_never_falls_back_for_a_revoked_device() {
        let (_dir, devices) = device_store();
        let (record, token) = devices.create("Pixel 8").expect("create");
        devices.revoke(&record.id).expect("revoke");

        match authorize(Some(&token), &devices, Some(LEGACY), true) {
            AuthDecision::RevokedDevice(revoked) => assert_eq!(revoked.id, record.id),
            other => panic!("expected RevokedDevice, got {other:?}"),
        }
    }

    #[test]
    fn authorize_denies_unknown_and_missing_credentials() {
        let (_dir, devices) = device_store();
        for supplied in [None, Some(""), Some("qdi_nope"), Some("Bearer ")] {
            assert!(
                matches!(
                    authorize(supplied, &devices, Some(LEGACY), true),
                    AuthDecision::Denied
                ),
                "unexpected decision for {supplied:?}"
            );
        }
    }

    #[test]
    fn authorize_denies_everything_when_no_credential_is_configured() {
        let (_dir, devices) = device_store();
        assert!(matches!(
            authorize(Some("anything"), &devices, None, true),
            AuthDecision::Denied
        ));
    }
}
