//! Per-device authentication tokens for `qidi agent serve` (I4-A).
//!
//! Each phone gets its own token instead of sharing the single
//! `QIDI_AGENT_SECRET`, so one lost device can be revoked without rotating the
//! credential of every other client.
//!
//! Contract (frozen in `docs/mobile/i4-device-token-release.md` §1):
//!
//! * A token is 32 CSPRNG bytes rendered as `qdi_` + 64 lowercase hex
//!   characters ([`TOKEN_LEN`] = 68 bytes).
//! * Only `sha256(token)` (hex) is persisted — the plaintext is returned once by
//!   [`DeviceStore::create`] and never stored or logged.
//! * Comparison is constant-time ([`constant_time_eq`]).
//! * The table lives in `QIDI_HOME/agent_devices.json`, owner-only (0600) with
//!   an owner-only parent directory (0700), written atomically
//!   (tmp + fsync + rename).
//! * A corrupt table is an error, never a silent reset.
//! * The file is re-read whenever its mtime changes, so `qidi agent devices
//!   revoke` takes effect on the next authentication without a restart.
//! * `last_seen` writes are throttled ([`LAST_SEEN_THROTTLE`]) so a busy phone
//!   does not rewrite the table on every WebSocket reconnect.
//!
//! This module is free of axum/tokio state: everything here is plain filesystem
//! and in-process locking, so it is exercised by ordinary unit tests.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{error, warn};

use crate::agent::server_security::constant_time_eq;
use crate::util::secure_file::open_secure_file;

/// Prefix of every device token.
pub const TOKEN_PREFIX: &str = "qdi_";

/// CSPRNG bytes behind one token.
pub const TOKEN_BYTES: usize = 32;

/// Length of the hex-encoded secret part (two digits per byte).
pub const TOKEN_HEX_LEN: usize = TOKEN_BYTES * 2;

/// Total token length: prefix plus hex.
pub const TOKEN_LEN: usize = TOKEN_PREFIX.len() + TOKEN_HEX_LEN;

/// Length of a hex-encoded SHA-256 digest.
pub const SHA256_HEX_LEN: usize = 64;

/// Default file name inside `QIDI_HOME`.
pub const DEVICE_STORE_FILE: &str = "agent_devices.json";

/// Minimum interval between two persisted `last_seen` updates.
pub const LAST_SEEN_THROTTLE: Duration = Duration::from_secs(60);

/// Default location of the device table: `QIDI_HOME/agent_devices.json`.
///
/// Resolved through [`cf_config::grok_home`], so `QIDI_HOME` and the platform
/// default (`~/.qidi`) both apply — identical to what `agent serve` uses when
/// `--device-store` is not given.
pub fn default_device_store_path() -> PathBuf {
    cf_config::grok_home().join(DEVICE_STORE_FILE)
}

/// One enrolled device.
///
/// `token_sha256` is the only credential material: the plaintext token exists
/// solely in the return value of [`DeviceStore::create`] and in the operator's
/// password manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DeviceRecord {
    /// Stable device id (`dev_` + UUIDv7, so ids sort by creation time).
    pub id: String,
    /// Human-readable label chosen by the operator (e.g. `Pixel 8`).
    pub name: String,
    /// Hex-encoded SHA-256 of the full plaintext token.
    pub token_sha256: String,
    /// RFC 3339 UTC creation timestamp.
    pub created_at: String,
    /// RFC 3339 UTC timestamp of the last successful authentication, if any.
    ///
    /// Throttled: at most one update per [`LAST_SEEN_THROTTLE`].
    pub last_seen: Option<String>,
    /// RFC 3339 UTC revocation timestamp; `None` while the device is active.
    pub revoked_at: Option<String>,
}

impl DeviceRecord {
    /// Whether this device has been revoked.
    pub fn is_revoked(&self) -> bool {
        self.revoked_at.is_some()
    }

    /// First eight characters of `token_sha256`.
    ///
    /// This is the only token-derived value allowed in logs: it identifies the
    /// credential without being usable as one.
    pub fn token_sha256_prefix(&self) -> &str {
        self.token_sha256
            .get(..8)
            .unwrap_or(self.token_sha256.as_str())
    }
}

/// Result of matching a candidate token against the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenMatch {
    /// The token belongs to an active device.
    Active(DeviceRecord),
    /// The token belongs to a revoked device. Callers must reject it outright —
    /// never fall back to another credential, or revocation would be void.
    Revoked(DeviceRecord),
    /// No device matched.
    Unknown,
}

/// Outcome of [`DeviceStore::revoke`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeOutcome {
    /// The device was active and is revoked now.
    Revoked,
    /// The device was already revoked; nothing changed (idempotent).
    AlreadyRevoked,
}

/// Errors from [`DeviceStore`]. Every variant names the offending path so the
/// operator can act on it without guessing.
#[derive(Debug, thiserror::Error)]
pub enum DeviceStoreError {
    /// The table could not be read.
    #[error("failed to read device store {}: {source}", path.display())]
    Read {
        /// Offending path.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The table exists but is not a valid device table.
    ///
    /// Never silently recovered from: guessing would either lock everyone out
    /// or resurrect revoked devices.
    #[error(
        "device store {} is corrupt: {reason}\nfix the file (or move it aside to start empty) — it is never rewritten automatically",
        path.display()
    )]
    Corrupt {
        /// Offending path.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The table could not be written.
    #[error("failed to write device store {}: {source}", path.display())]
    Write {
        /// Offending path.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Serialization of the in-memory table failed (should not happen).
    #[error("failed to serialize the device store: {reason}")]
    Serialize {
        /// Serializer error.
        reason: String,
    },
    /// `create` was called without a usable name.
    #[error("device name must not be empty")]
    InvalidName,
    /// `revoke` was called with an id that is not in the table.
    #[error("no device with id {id:?} (run `qidi agent devices list`)")]
    UnknownDevice {
        /// Requested id.
        id: String,
    },
}

/// Serialized on-disk shape: `{"devices": [...]}`.
#[derive(Debug, Deserialize)]
struct DeviceFile {
    devices: Vec<DeviceRecord>,
}

/// Borrowed counterpart used for writing (avoids cloning the table).
#[derive(Debug, Serialize)]
struct DeviceFileRef<'a> {
    devices: &'a [DeviceRecord],
}

/// In-memory view of the table, plus the bookkeeping needed for mtime
/// invalidation and `last_seen` throttling.
#[derive(Debug, Default)]
struct State {
    devices: Vec<DeviceRecord>,
    /// mtime of the snapshot currently loaded; `None` means "file absent".
    file_mtime: Option<SystemTime>,
    /// When `last_seen` was persisted last.
    last_seen_flush: Option<Instant>,
}

/// The per-device token table.
///
/// Cheap to share: all access goes through one process-internal mutex, and
/// cross-process edits are picked up by an mtime probe.
#[derive(Debug)]
pub struct DeviceStore {
    path: PathBuf,
    state: Mutex<State>,
    /// Number of persisted writes (diagnostic/test helper).
    writes: AtomicU64,
}

impl DeviceStore {
    /// Load the table at `path`.
    ///
    /// A missing file is *not* an error — it yields an empty table that is only
    /// created on the first write. A corrupt file is an error: callers that
    /// start a server must refuse to start rather than run with an empty (and
    /// therefore silently permissive/stale) table.
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, DeviceStoreError> {
        let path = path.into();
        let (devices, file_mtime) = read_devices(&path)?;
        Ok(Self {
            path,
            state: Mutex::new(State {
                devices,
                file_mtime,
                last_seen_flush: None,
            }),
            writes: AtomicU64::new(0),
        })
    }

    /// Path of the backing file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Number of persisted writes so far (diagnostic/test helper).
    pub fn write_count(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // A poisoned mutex only means some other caller panicked mid-update;
        // the table itself stays consistent, so recover instead of propagating.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Re-read the table when the file changed on disk.
    ///
    /// This is what makes `qidi agent devices revoke` effective for a running
    /// `serve`: every authentication revalidates against the on-disk truth.
    /// A table that cannot be parsed after such an edit fails closed — every
    /// device token is rejected until the file is fixed.
    fn refresh_locked(&self, state: &mut State) {
        let current = fs::metadata(&self.path)
            .ok()
            .and_then(|metadata| metadata.modified().ok());
        if current == state.file_mtime {
            return;
        }
        match read_devices(&self.path) {
            Ok((devices, file_mtime)) => {
                state.devices = devices;
                state.file_mtime = file_mtime;
            }
            Err(error) => {
                error!(
                    path = %self.path.display(),
                    error = %error,
                    "device store changed but cannot be read; rejecting every device token until it is fixed"
                );
                state.devices = Vec::new();
                state.file_mtime = current;
            }
        }
    }

    /// All devices, newest last. Never contains token material.
    pub fn list(&self) -> Result<Vec<DeviceRecord>, DeviceStoreError> {
        let mut state = self.lock();
        self.refresh_locked(&mut state);
        Ok(state.devices.clone())
    }

    /// Enroll a device and return it together with the **only** copy of its
    /// plaintext token.
    ///
    /// The caller is responsible for showing the token to the operator once.
    pub fn create(&self, name: &str) -> Result<(DeviceRecord, String), DeviceStoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(DeviceStoreError::InvalidName);
        }

        let mut state = self.lock();
        // Pick up an externally created/revoked row before appending, so this
        // write does not resurrect a device revoked by another process.
        self.refresh_locked(&mut state);

        let token = generate_token();
        let record = DeviceRecord {
            id: format!("dev_{}", uuid::Uuid::now_v7().simple()),
            name: name.to_string(),
            token_sha256: hash_token(&token),
            created_at: now_rfc3339(),
            last_seen: None,
            revoked_at: None,
        };
        state.devices.push(record.clone());
        self.save_locked(&mut state)?;
        Ok((record, token))
    }

    /// Revoke a device. Idempotent: revoking twice succeeds.
    pub fn revoke(&self, id: &str) -> Result<RevokeOutcome, DeviceStoreError> {
        let mut state = self.lock();
        self.refresh_locked(&mut state);

        let Some(record) = state.devices.iter_mut().find(|record| record.id == id) else {
            return Err(DeviceStoreError::UnknownDevice { id: id.to_string() });
        };
        if record.revoked_at.is_some() {
            return Ok(RevokeOutcome::AlreadyRevoked);
        }
        record.revoked_at = Some(now_rfc3339());
        self.save_locked(&mut state)?;
        Ok(RevokeOutcome::Revoked)
    }

    /// Persist the current in-memory table atomically.
    pub fn save(&self) -> Result<(), DeviceStoreError> {
        let mut state = self.lock();
        self.save_locked(&mut state)
    }

    fn save_locked(&self, state: &mut State) -> Result<(), DeviceStoreError> {
        let bytes = serde_json::to_vec_pretty(&DeviceFileRef {
            devices: &state.devices,
        })
        .map_err(|error| DeviceStoreError::Serialize {
            reason: error.to_string(),
        })?;
        write_atomic(&self.path, &bytes)?;
        state.file_mtime = fs::metadata(&self.path)
            .ok()
            .and_then(|metadata| metadata.modified().ok());
        self.writes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Match `token` and, on success, refresh `last_seen`.
    ///
    /// Returns `Some` only for **active** devices; use [`Self::resolve`] when
    /// the caller must distinguish a revoked device from an unknown one.
    pub fn verify(&self, token: &str) -> Option<DeviceRecord> {
        match self.resolve(token) {
            TokenMatch::Active(record) => Some(record),
            TokenMatch::Revoked(_) | TokenMatch::Unknown => None,
        }
    }

    /// [`Self::verify`] with an explicit clock (test seam).
    pub fn verify_at(&self, token: &str, now: Instant) -> Option<DeviceRecord> {
        match self.resolve_at(token, now) {
            TokenMatch::Active(record) => Some(record),
            TokenMatch::Revoked(_) | TokenMatch::Unknown => None,
        }
    }

    /// Classify `token` against the table.
    pub fn resolve(&self, token: &str) -> TokenMatch {
        self.resolve_at(token, Instant::now())
    }

    /// [`Self::resolve`] with an explicit clock (test seam).
    pub fn resolve_at(&self, token: &str, now: Instant) -> TokenMatch {
        // Hash first, then compare digests constant-time: the comparison never
        // sees a length difference that depends on the secret, and no branch
        // depends on where two tokens diverge.
        let supplied = hash_token(token);

        let mut state = self.lock();
        self.refresh_locked(&mut state);

        let mut active: Option<DeviceRecord> = None;
        let mut revoked: Option<DeviceRecord> = None;
        for record in &state.devices {
            if !constant_time_eq(&record.token_sha256, &supplied) {
                continue;
            }
            if record.is_revoked() {
                revoked = Some(record.clone());
            } else {
                active = Some(record.clone());
            }
        }

        let Some(mut record) = active else {
            return match revoked {
                Some(record) => TokenMatch::Revoked(record),
                None => TokenMatch::Unknown,
            };
        };

        // `last_seen` is a courtesy, not authentication state: throttle the
        // write and never fail a login because a timestamp could not land.
        let due = state
            .last_seen_flush
            .is_none_or(|last| now.saturating_duration_since(last) >= LAST_SEEN_THROTTLE);
        if due {
            record.last_seen = Some(now_rfc3339());
            if let Some(stored) = state
                .devices
                .iter_mut()
                .find(|stored| stored.id == record.id)
            {
                stored.last_seen = record.last_seen.clone();
            }
            match self.save_locked(&mut state) {
                Ok(()) => state.last_seen_flush = Some(now),
                Err(error) => warn!(
                    path = %self.path.display(),
                    error = %error,
                    "device store: failed to persist last_seen; authentication continues"
                ),
            }
        }
        TokenMatch::Active(record)
    }
}

/// Hex-encoded SHA-256 of `token`.
pub fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Generate a fresh device token (`qdi_` + 64 hex characters).
fn generate_token() -> String {
    // `rand::random` is the thread-local CSPRNG (ChaCha-based), reseeded from
    // the OS — exactly what a 32-byte credential needs.
    let bytes: [u8; TOKEN_BYTES] = rand::random();
    let mut token = String::with_capacity(TOKEN_LEN);
    token.push_str(TOKEN_PREFIX);
    for byte in bytes {
        let _ = write!(&mut token, "{byte:02x}");
    }
    token
}

/// Current UTC time as `2026-11-30T15:00:00Z`.
fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn corrupt(path: &Path, reason: impl Into<String>) -> DeviceStoreError {
    DeviceStoreError::Corrupt {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

/// Read and validate the table, returning it with the observed mtime.
fn read_devices(path: &Path) -> Result<(Vec<DeviceRecord>, Option<SystemTime>), DeviceStoreError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), None));
        }
        Err(source) => {
            return Err(DeviceStoreError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.is_dir() {
        return Err(corrupt(path, "expected a JSON file, found a directory"));
    }
    let file_mtime = metadata.modified().ok();
    let bytes = fs::read(path).map_err(|source| DeviceStoreError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    Ok((parse_devices(path, &bytes)?, file_mtime))
}

/// Parse and validate one table document.
///
/// Validation is deliberately strict: a table with a malformed digest or a
/// duplicated id is rejected instead of being half-honoured.
fn parse_devices(path: &Path, bytes: &[u8]) -> Result<Vec<DeviceRecord>, DeviceStoreError> {
    let file: DeviceFile =
        serde_json::from_slice(bytes).map_err(|error| DeviceStoreError::Corrupt {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;

    let mut devices = file.devices;
    for record in &mut devices {
        if record.id.trim().is_empty() {
            return Err(corrupt(path, "a device record has an empty id"));
        }
        if record.token_sha256.len() != SHA256_HEX_LEN
            || !record.token_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(corrupt(
                path,
                format!(
                    "device {} has an invalid token_sha256 (expected {SHA256_HEX_LEN} hex characters)",
                    record.id
                ),
            ));
        }
        // Normalize: a hand-edited table with uppercase hex must still match
        // the lowercase digests produced by `hash_token`.
        record.token_sha256.make_ascii_lowercase();
    }

    for (index, record) in devices.iter().enumerate() {
        if devices[..index].iter().any(|seen| seen.id == record.id) {
            return Err(corrupt(path, format!("duplicate device id {}", record.id)));
        }
        if devices[..index]
            .iter()
            .any(|seen| seen.token_sha256 == record.token_sha256)
        {
            return Err(corrupt(
                path,
                format!("device {} reuses another device's token", record.id),
            ));
        }
    }
    Ok(devices)
}

/// Write `bytes` to `path` atomically, owner-only.
///
/// tmp file (0600, `O_NOFOLLOW`, fsync) → rename → directory fsync. A crash
/// leaves either the old table or the new one, never a truncated file that
/// would make the next start fail on a corrupt table.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), DeviceStoreError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let write_error = |source: std::io::Error| DeviceStoreError::Write {
        path: path.to_path_buf(),
        source,
    };

    fs::create_dir_all(&parent).map_err(write_error)?;
    restrict_directory(&parent);

    let tmp = temp_path(path);
    {
        let mut file = open_secure_file(&tmp).map_err(write_error)?;
        file.write_all(bytes).map_err(write_error)?;
        file.flush().map_err(write_error)?;
        // Durability before the rename: otherwise a crash can leave an empty
        // file under the final name.
        file.sync_all().map_err(write_error)?;
    }

    #[cfg(windows)]
    {
        // Windows `rename` refuses to replace an existing file.
        let _ = fs::remove_file(path);
    }

    if let Err(source) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(write_error(source));
    }

    // Make the rename itself durable.
    #[cfg(unix)]
    if let Ok(directory) = fs::File::open(&parent) {
        let _ = directory.sync_all();
    }

    Ok(())
}

/// Sibling temp path in the same directory (same filesystem, so rename is atomic).
fn temp_path(path: &Path) -> PathBuf {
    path.with_extension(format!("json.{}.tmp", std::process::id()))
}

/// Restrict the table's directory to the owning user (0700).
#[cfg(unix)]
fn restrict_directory(directory: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Err(error) = fs::set_permissions(directory, fs::Permissions::from_mode(0o700)) {
        warn!(
            path = %directory.display(),
            error = %error,
            "device store: failed to restrict the directory to 0700"
        );
    }
}

/// Windows has no std-equivalent directory ACL call; the file keeps its own
/// ACL (`write_secure_file` / `open_secure_file` apply it).
#[cfg(not(unix))]
fn restrict_directory(_directory: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn store() -> (TempDir, DeviceStore) {
        let dir = TempDir::new().expect("temp dir");
        let store = DeviceStore::load(dir.path().join(DEVICE_STORE_FILE)).expect("load");
        (dir, store)
    }

    // ---- token format ------------------------------------------------------

    #[test]
    fn token_is_prefix_plus_64_hex() {
        let (_dir, store) = store();
        let (record, token) = store.create("Pixel 8").expect("create");

        assert_eq!(token.len(), TOKEN_LEN);
        assert!(token.starts_with(TOKEN_PREFIX), "got {token}");
        let hex = &token[TOKEN_PREFIX.len()..];
        assert_eq!(hex.len(), TOKEN_HEX_LEN);
        assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()), "got {hex}");
        assert!(
            hex.bytes().all(|b| !b.is_ascii_uppercase()),
            "lowercase hex"
        );
        // Stored digest is the sha256 of the whole token, prefix included.
        assert_eq!(record.token_sha256, hash_token(&token));
        assert_eq!(record.token_sha256.len(), SHA256_HEX_LEN);
        assert_eq!(record.name, "Pixel 8");
        assert!(record.revoked_at.is_none());
        assert!(record.last_seen.is_none());
        assert!(record.id.starts_with("dev_"));
    }

    #[test]
    fn tokens_are_unique_across_devices() {
        let (_dir, store) = store();
        let (_, first) = store.create("one").expect("create");
        let (_, second) = store.create("two").expect("create");
        assert_ne!(first, second);
    }

    // ---- plaintext never reaches the disk ---------------------------------

    #[test]
    fn only_the_sha256_is_persisted() {
        let (dir, store) = store();
        let (record, token) = store.create("Pixel 8").expect("create");

        let raw = fs::read_to_string(dir.path().join(DEVICE_STORE_FILE)).expect("read");
        assert!(!raw.contains(&token), "plaintext token leaked to disk");
        assert!(raw.contains(&record.token_sha256));
        assert!(raw.contains("\"token_sha256\""));
        assert!(raw.contains("\"created_at\""));
        assert!(raw.contains("\"last_seen\": null"));
        assert!(raw.contains("\"revoked_at\": null"));
        // The document shape is `{"devices": [...]}`.
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("json");
        assert!(parsed["devices"].is_array());
    }

    #[test]
    fn list_never_contains_token_material() {
        let (_dir, store) = store();
        let (_record, token) = store.create("Pixel 8").expect("create");

        let listed = store.list().expect("list");
        let serialized = serde_json::to_string(&listed).expect("serialize");
        assert!(!serialized.contains(&token));
        // Only the digest — which is not usable as a credential — is exposed.
        assert!(serialized.contains(&hash_token(&token)));
    }

    // ---- verification ------------------------------------------------------

    #[test]
    fn verify_accepts_a_live_token_only() {
        let (_dir, store) = store();
        let (record, token) = store.create("Pixel 8").expect("create");

        let matched = store.verify(&token).expect("token matches");
        assert_eq!(matched.id, record.id);
        assert!(store.verify("qdi_deadbeef").is_none());
        assert!(store.verify("").is_none());
        // The digest itself is not a credential.
        assert!(store.verify(&record.token_sha256).is_none());
    }

    #[test]
    fn resolve_distinguishes_revoked_from_unknown() {
        let (_dir, store) = store();
        let (record, token) = store.create("Pixel 8").expect("create");
        store.revoke(&record.id).expect("revoke");

        match store.resolve(&token) {
            TokenMatch::Revoked(found) => assert_eq!(found.id, record.id),
            other => panic!("expected Revoked, got {other:?}"),
        }
        assert!(store.verify(&token).is_none());
        assert_eq!(store.resolve("qdi_nope"), TokenMatch::Unknown);
    }

    #[test]
    fn revoke_is_idempotent() {
        let (_dir, store) = store();
        let (record, _token) = store.create("Pixel 8").expect("create");

        assert_eq!(
            store.revoke(&record.id).expect("revoke"),
            RevokeOutcome::Revoked
        );
        assert_eq!(
            store.revoke(&record.id).expect("revoke again"),
            RevokeOutcome::AlreadyRevoked
        );
        let listed = store.list().expect("list");
        assert!(listed[0].revoked_at.is_some());
    }

    #[test]
    fn revoking_an_unknown_device_is_an_error() {
        let (_dir, store) = store();
        let error = store.revoke("dev_missing").expect_err("must fail");
        assert!(matches!(error, DeviceStoreError::UnknownDevice { .. }));
        assert!(error.to_string().contains("dev_missing"));
    }

    #[test]
    fn create_rejects_an_empty_name() {
        let (_dir, store) = store();
        assert!(matches!(
            store.create("   ").expect_err("must fail"),
            DeviceStoreError::InvalidName
        ));
    }

    // ---- last_seen throttling --------------------------------------------

    #[test]
    fn last_seen_writes_are_throttled() {
        let (dir, store) = store();
        let (_record, token) = store.create("Pixel 8").expect("create");
        let after_create = store.write_count();

        let start = Instant::now();
        let first = store.verify_at(&token, start).expect("first auth");
        assert!(first.last_seen.is_some());
        assert_eq!(store.write_count(), after_create + 1);
        let first_bytes = fs::read(dir.path().join(DEVICE_STORE_FILE)).expect("read");

        // Inside the window: authentication still succeeds, nothing is written.
        let second = store
            .verify_at(&token, start + Duration::from_secs(1))
            .expect("second auth");
        assert_eq!(second.last_seen, first.last_seen);
        assert_eq!(store.write_count(), after_create + 1);
        assert_eq!(
            fs::read(dir.path().join(DEVICE_STORE_FILE)).expect("read"),
            first_bytes
        );

        // Past the window: refreshed and persisted exactly once more.
        store
            .verify_at(&token, start + LAST_SEEN_THROTTLE + Duration::from_secs(1))
            .expect("third auth");
        assert_eq!(store.write_count(), after_create + 2);
    }

    // ---- persistence / permissions ---------------------------------------

    #[cfg(unix)]
    #[test]
    fn file_is_0600_and_directory_is_0700() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("qidi-home").join(DEVICE_STORE_FILE);
        let store = DeviceStore::load(&path).expect("load");
        store.create("Pixel 8").expect("create");

        let file_mode = fs::metadata(&path).expect("stat").permissions().mode();
        assert_eq!(file_mode & 0o777, 0o600, "mode {file_mode:o}");
        let dir_mode = fs::metadata(path.parent().expect("parent"))
            .expect("stat")
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700, "mode {dir_mode:o}");
    }

    #[test]
    fn round_trips_through_a_fresh_load() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(DEVICE_STORE_FILE);

        let (record, token) = {
            let store = DeviceStore::load(&path).expect("load");
            store.create("Pixel 8").expect("create")
        };

        let reloaded = DeviceStore::load(&path).expect("reload");
        let listed = reloaded.list().expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], record);
        assert!(reloaded.verify(&token).is_some());
    }

    #[test]
    fn a_missing_file_is_an_empty_table_not_an_error() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("nested").join(DEVICE_STORE_FILE);
        let store = DeviceStore::load(&path).expect("missing file loads empty");
        assert!(store.list().expect("list").is_empty());
        // Loading never creates the file; only a write does.
        assert!(!path.exists());
        assert_eq!(store.write_count(), 0);
    }

    // ---- corruption is loud ----------------------------------------------

    #[test]
    fn a_corrupt_table_is_a_readable_error() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(DEVICE_STORE_FILE);
        fs::write(&path, b"{ this is not json").expect("write");

        let error = DeviceStore::load(&path).expect_err("must fail");
        assert!(matches!(error, DeviceStoreError::Corrupt { .. }));
        let message = error.to_string();
        assert!(message.contains("corrupt"), "got {message}");
        assert!(message.contains(DEVICE_STORE_FILE), "got {message}");
        // The broken file is left untouched — no silent reset.
        assert_eq!(
            fs::read_to_string(&path).expect("read"),
            "{ this is not json"
        );
    }

    #[test]
    fn a_bad_digest_is_corrupt() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(DEVICE_STORE_FILE);
        fs::write(
            &path,
            br#"{"devices":[{"id":"dev_1","name":"x","token_sha256":"short","created_at":"2026-11-30T15:00:00Z","last_seen":null,"revoked_at":null}]}"#,
        )
        .expect("write");

        let error = DeviceStore::load(&path).expect_err("must fail");
        assert!(error.to_string().contains("invalid token_sha256"));
    }

    #[test]
    fn duplicate_ids_are_corrupt() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(DEVICE_STORE_FILE);
        let digest = "a".repeat(SHA256_HEX_LEN);
        let other = "b".repeat(SHA256_HEX_LEN);
        fs::write(
            &path,
            format!(
                r#"{{"devices":[
                    {{"id":"dev_1","name":"a","token_sha256":"{digest}","created_at":"2026-11-30T15:00:00Z","last_seen":null,"revoked_at":null}},
                    {{"id":"dev_1","name":"b","token_sha256":"{other}","created_at":"2026-11-30T15:00:00Z","last_seen":null,"revoked_at":null}}
                ]}}"#
            ),
        )
        .expect("write");

        let error = DeviceStore::load(&path).expect_err("must fail");
        assert!(error.to_string().contains("duplicate device id"));
    }

    // ---- external edits (CLI ↔ serve) ------------------------------------

    #[test]
    fn an_external_write_is_picked_up_by_mtime() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(DEVICE_STORE_FILE);
        let store = DeviceStore::load(&path).expect("load");
        let (record, token) = store.create("Pixel 8").expect("create");
        assert!(store.verify(&token).is_some());

        // Second handle, as a separate `qidi agent devices revoke` process.
        let cli = DeviceStore::load(&path).expect("load");
        assert_eq!(
            cli.revoke(&record.id).expect("revoke"),
            RevokeOutcome::Revoked
        );

        // The already-running handle re-reads before deciding.
        assert!(store.verify(&token).is_none());
        assert!(store.list().expect("list")[0].revoked_at.is_some());
    }

    #[test]
    fn an_externally_corrupted_table_fails_closed() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(DEVICE_STORE_FILE);
        let store = DeviceStore::load(&path).expect("load");
        let (_record, token) = store.create("Pixel 8").expect("create");
        assert!(store.verify(&token).is_some());

        fs::write(&path, b"garbage").expect("write");
        // Fail closed: no device authenticates from an unreadable table.
        assert!(store.verify(&token).is_none());
        assert_eq!(store.resolve(&token), TokenMatch::Unknown);
    }

    #[test]
    fn a_concurrent_create_does_not_resurrect_a_revoked_device() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(DEVICE_STORE_FILE);
        let serve = DeviceStore::load(&path).expect("load");
        let (record, token) = serve.create("Pixel 8").expect("create");

        let cli = DeviceStore::load(&path).expect("load");
        cli.revoke(&record.id).expect("revoke");

        // `serve` enrolls another phone: the revoked row must survive.
        serve.create("Pixel 9").expect("create");
        let reloaded = DeviceStore::load(&path).expect("reload");
        let listed = reloaded.list().expect("list");
        assert_eq!(listed.len(), 2);
        let revoked = listed
            .iter()
            .find(|device| device.id == record.id)
            .expect("revoked device kept");
        assert!(revoked.is_revoked());
        assert!(reloaded.resolve(&token) != TokenMatch::Unknown);
    }

    #[test]
    fn digest_prefix_is_eight_hex_characters() {
        let (_dir, store) = store();
        let (record, token) = store.create("Pixel 8").expect("create");
        let prefix = record.token_sha256_prefix();
        assert_eq!(prefix.len(), 8);
        assert!(record.token_sha256.starts_with(prefix));
        // Never a usable credential, never the plaintext.
        assert!(!token.contains(prefix));
    }
}
