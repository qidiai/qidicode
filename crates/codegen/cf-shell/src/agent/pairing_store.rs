//! One-time pairing codes for `qidi agent serve` (I4-A2).
//!
//! A phone no longer receives a long-lived secret in its QR code: the server
//! prints a short-lived code, the phone trades it for its own device token, and
//! the code dies on first use.
//!
//! Contract (frozen in `docs/mobile/i4-a2-pairing-keystore.md` §1.1–§1.3):
//!
//! * A code is `pair_` + 32 lowercase hex characters (128 CSPRNG bits) —
//!   [`CODE_LEN`] = 37 bytes.
//! * Only `sha256(code)` is persisted; the plaintext is returned once by
//!   [`PairingStore::create`] and never stored or logged.
//! * Comparison is constant-time ([`constant_time_eq`]).
//! * A code is single-use: a successful redemption stamps `used_at`. A
//!   *failed* redemption — unknown, expired, already used, or a device-table
//!   write failure — never consumes the code.
//! * TTL defaults to [`DEFAULT_TTL_SECS`] and must lie inside
//!   [`MIN_TTL_SECS`]..=[`MAX_TTL_SECS`].
//! * The table lives in `QIDI_HOME/agent_pairing.json`, owner-only (0600) with
//!   an owner-only parent directory (0700), written atomically
//!   (tmp + fsync + rename).
//! * A corrupt table is an error, never a silent reset. If the table turns
//!   corrupt while `serve` is running, every code stops redeeming (fail
//!   closed).
//! * The file is re-read whenever its mtime changes, so `qidi agent pairing
//!   create` takes effect on the next `/pair` without restarting the server.
//!
//! Like [`crate::agent::device_store`], this module holds no axum/tokio state:
//! it is plain filesystem work plus an in-process mutex, so ordinary unit tests
//! cover it. The atomic-write helper is deliberately duplicated instead of
//! shared with the device table: the two files have independent failure
//! domains (a broken device table must not make pairing codes unreadable, and
//! vice versa).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{error, warn};

use crate::agent::device_store::{DeviceRecord, DeviceStore, DeviceStoreError, SHA256_HEX_LEN};
use crate::agent::server_security::constant_time_eq;
use crate::util::secure_file::open_secure_file;

/// Prefix of every pairing code.
pub const CODE_PREFIX: &str = "pair_";

/// CSPRNG bytes behind one code (128 bits).
pub const CODE_BYTES: usize = 16;

/// Length of the hex-encoded secret part (two digits per byte).
pub const CODE_HEX_LEN: usize = CODE_BYTES * 2;

/// Total code length: prefix plus hex (37).
pub const CODE_LEN: usize = CODE_PREFIX.len() + CODE_HEX_LEN;

/// Default code lifetime: five minutes.
pub const DEFAULT_TTL_SECS: u64 = 300;

/// Shortest accepted code lifetime.
pub const MIN_TTL_SECS: u64 = 60;

/// Longest accepted code lifetime.
pub const MAX_TTL_SECS: u64 = 3600;

/// Default file name inside `QIDI_HOME`.
pub const PAIRING_STORE_FILE: &str = "agent_pairing.json";

/// Device label used when neither the request nor `--device-name` supplied one.
pub const DEFAULT_DEVICE_NAME: &str = "Paired device";

/// Maximum `POST /pair` attempts per source IP inside [`PAIR_RATE_WINDOW`].
pub const PAIR_RATE_MAX_ATTEMPTS: u32 = 5;

/// Window over which [`PAIR_RATE_MAX_ATTEMPTS`] applies.
pub const PAIR_RATE_WINDOW: Duration = Duration::from_secs(60);

/// Default location of the pairing table: `QIDI_HOME/agent_pairing.json`.
///
/// Resolved through [`cf_config::grok_home`], so `QIDI_HOME` and the platform
/// default (`~/.qidi`) both apply — identical to what `agent serve` uses when
/// `--pairing-store` is not given.
pub fn default_pairing_store_path() -> PathBuf {
    cf_config::grok_home().join(PAIRING_STORE_FILE)
}

/// Whether `code` is shaped like a pairing code (`pair_` + 32 hex characters).
///
/// Format only: a well-formed but unknown code must still be rejected with the
/// same `401` as an expired one, so this never tells the caller whether a code
/// exists.
pub fn is_well_formed_code(code: &str) -> bool {
    let Some(hex) = code.strip_prefix(CODE_PREFIX) else {
        return false;
    };
    hex.len() == CODE_HEX_LEN && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// One outstanding (or spent) pairing code.
///
/// `code_sha256` is the only credential material: the plaintext code exists
/// solely in the return value of [`PairingStore::create`] and on the operator's
/// screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PairingRecord {
    /// Stable id (`pair_` + UUIDv7 hex, so ids sort by creation time).
    pub id: String,
    /// Hex-encoded SHA-256 of the full plaintext code.
    pub code_sha256: String,
    /// RFC 3339 UTC creation timestamp.
    pub created_at: String,
    /// RFC 3339 UTC expiry timestamp.
    pub expires_at: String,
    /// RFC 3339 UTC redemption timestamp; `None` while the code is unused.
    pub used_at: Option<String>,
    /// Device label suggested by `--device-name`, used when `/pair` omits one.
    ///
    /// Additive to the frozen record shape: it is omitted from the file when
    /// absent, so a table written without `--device-name` contains exactly the
    /// five frozen fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

impl PairingRecord {
    /// Whether the code has already been redeemed.
    pub fn is_used(&self) -> bool {
        self.used_at.is_some()
    }

    /// Whether the code has expired at `now`.
    ///
    /// An unparseable `expires_at` counts as expired: a table that cannot state
    /// its own deadline must never mint credentials.
    pub fn is_expired_at(&self, now: DateTime<Utc>) -> bool {
        match DateTime::parse_from_rfc3339(&self.expires_at) {
            Ok(expires_at) => now >= expires_at.with_timezone(&Utc),
            Err(_) => true,
        }
    }

    /// First eight characters of `code_sha256`.
    ///
    /// The only code-derived value allowed in logs: it identifies the row
    /// without being usable as a code.
    pub fn code_sha256_prefix(&self) -> &str {
        self.code_sha256
            .get(..8)
            .unwrap_or(self.code_sha256.as_str())
    }
}

/// Result of a successful [`PairingStore::redeem`].
///
/// Carries the plaintext device token exactly once: the caller writes it into
/// the HTTP response and then drops it.
#[derive(Debug)]
pub struct RedeemedPairing {
    /// Id of the pairing code that was consumed.
    pub pairing_id: String,
    /// Device row created for this redemption.
    pub device: DeviceRecord,
    /// Plaintext device token (`qdi_…`); shown to the phone exactly once.
    pub token: String,
}

/// Errors from [`PairingStore`]. Every variant names the offending path so the
/// operator can act on it without guessing.
#[derive(Debug, thiserror::Error)]
pub enum PairingStoreError {
    /// The table could not be read.
    #[error("failed to read pairing store {}: {source}", path.display())]
    Read {
        /// Offending path.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The table exists but is not a valid pairing table.
    ///
    /// Never silently recovered from: guessing would either mint credentials
    /// from a half-read file or lock out a valid code.
    #[error(
        "pairing store {} is corrupt: {reason}\nfix the file (or move it aside to start empty) — it is never rewritten automatically",
        path.display()
    )]
    Corrupt {
        /// Offending path.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The table could not be written.
    #[error("failed to write pairing store {}: {source}", path.display())]
    Write {
        /// Offending path.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Serialization of the in-memory table failed (should not happen).
    #[error("failed to serialize the pairing store: {reason}")]
    Serialize {
        /// Serializer error.
        reason: String,
    },
    /// `create` was called with a TTL outside
    /// [`MIN_TTL_SECS`]..=[`MAX_TTL_SECS`].
    #[error(
        "pairing code TTL must be between {MIN_TTL_SECS} and {MAX_TTL_SECS} seconds (got {ttl_secs})"
    )]
    InvalidTtl {
        /// Requested lifetime in seconds.
        ttl_secs: u64,
    },
}

/// Why a redemption failed.
#[derive(Debug, thiserror::Error)]
pub enum PairError {
    /// Unknown, expired or already used.
    ///
    /// Deliberately one variant: the HTTP layer must not let a prober tell the
    /// three cases apart.
    #[error("invalid or expired pairing code")]
    InvalidOrExpired,
    /// The device table could not record the new device.
    ///
    /// The code is *not* consumed: the phone may retry once the operator fixed
    /// the device table.
    #[error(transparent)]
    Device(#[from] DeviceStoreError),
    /// The pairing table itself could not be updated.
    #[error(transparent)]
    Store(#[from] PairingStoreError),
}

impl PartialEq for PairError {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::InvalidOrExpired, Self::InvalidOrExpired)
                | (Self::Device(_), Self::Device(_))
                | (Self::Store(_), Self::Store(_))
        )
    }
}

/// Serialized on-disk shape: `{"codes": [...]}`.
#[derive(Debug, Deserialize)]
struct PairingFile {
    codes: Vec<PairingRecord>,
}

/// Borrowed counterpart used for writing (avoids cloning the table).
#[derive(Debug, Serialize)]
struct PairingFileRef<'a> {
    codes: &'a [PairingRecord],
}

/// In-memory view of the table plus the mtime bookkeeping.
#[derive(Debug, Default)]
struct State {
    codes: Vec<PairingRecord>,
    /// mtime of the snapshot currently loaded; `None` means "file absent".
    file_mtime: Option<SystemTime>,
}

/// The one-time pairing-code table.
///
/// Cheap to share: all access goes through one process-internal mutex, and
/// cross-process edits (`qidi agent pairing create` next to a running `serve`)
/// are picked up by an mtime probe.
#[derive(Debug)]
pub struct PairingStore {
    path: PathBuf,
    state: Mutex<State>,
    /// Number of persisted writes (diagnostic/test helper).
    writes: AtomicU64,
}

impl PairingStore {
    /// Load the table at `path`.
    ///
    /// A missing file is *not* an error — it yields an empty table that is only
    /// created on the first write. A corrupt file is an error: a server must
    /// refuse to start rather than run with an empty (and therefore silently
    /// broken) table.
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, PairingStoreError> {
        let path = path.into();
        let (codes, file_mtime) = read_codes(&path)?;
        Ok(Self {
            path,
            state: Mutex::new(State { codes, file_mtime }),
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
    /// This is what makes `qidi agent pairing create` visible to an
    /// already-running `serve` without a restart. A table that cannot be parsed
    /// after such an edit fails closed: every code is rejected until the file
    /// is fixed.
    fn refresh_locked(&self, state: &mut State) {
        let current = fs::metadata(&self.path)
            .ok()
            .and_then(|metadata| metadata.modified().ok());
        if current == state.file_mtime {
            return;
        }
        match read_codes(&self.path) {
            Ok((codes, file_mtime)) => {
                state.codes = codes;
                state.file_mtime = file_mtime;
            }
            Err(error) => {
                error!(
                    path = %self.path.display(),
                    error = %error,
                    "pairing store changed but cannot be read; rejecting every pairing code until it is fixed"
                );
                state.codes = Vec::new();
                state.file_mtime = current;
            }
        }
    }

    /// All codes, newest last. Never contains code material.
    pub fn list(&self) -> Result<Vec<PairingRecord>, PairingStoreError> {
        let mut state = self.lock();
        self.refresh_locked(&mut state);
        Ok(state.codes.clone())
    }

    /// Mint a code and return it together with the **only** copy of its
    /// plaintext.
    ///
    /// `ttl` must lie inside [`MIN_TTL_SECS`]..=[`MAX_TTL_SECS`];
    /// `device_name` is the label `/pair` uses when the phone does not send
    /// one. The caller is responsible for showing the code to the operator
    /// once.
    pub fn create(
        &self,
        ttl: Duration,
        device_name: Option<&str>,
    ) -> Result<(PairingRecord, String), PairingStoreError> {
        let ttl_secs = ttl.as_secs();
        if !(MIN_TTL_SECS..=MAX_TTL_SECS).contains(&ttl_secs) {
            return Err(PairingStoreError::InvalidTtl { ttl_secs });
        }
        let device_name = device_name.map(str::trim).filter(|name| !name.is_empty());

        let now = Utc::now();
        let mut state = self.lock();
        // Pick up codes created by another process (a CLI `pairing create`
        // running next to `serve`) before appending, so this write never
        // discards them.
        self.refresh_locked(&mut state);

        let code = generate_code();
        let record = PairingRecord {
            id: format!("pair_{}", uuid::Uuid::now_v7().simple()),
            code_sha256: hash_code(&code),
            created_at: format_rfc3339(now),
            expires_at: format_rfc3339(now + chrono::Duration::seconds(ttl_secs as i64)),
            used_at: None,
            device_name: device_name.map(str::to_string),
        };
        state.codes.push(record.clone());
        self.save_locked(&mut state)?;
        Ok((record, code))
    }

    /// Trade `code` for a device token.
    ///
    /// The three steps happen under this store's lock, in this order:
    ///
    /// 1. match the code (unused, unexpired, digest equal in constant time),
    /// 2. create the device row in `devices`,
    /// 3. stamp `used_at`.
    ///
    /// Step 2 sits between validation and consumption on purpose: if the device
    /// table cannot be written the code stays redeemable, so a transient disk
    /// error never burns the operator's only code. Step 3 failing after step 2
    /// leaves an orphan device row whose token nobody received (harmless) and
    /// is reported as a `500`.
    pub fn redeem(
        &self,
        code: &str,
        device_name: Option<&str>,
        devices: &DeviceStore,
    ) -> Result<RedeemedPairing, PairError> {
        self.redeem_at(code, device_name, devices, Utc::now())
    }

    /// [`Self::redeem`] with an explicit clock (test seam).
    pub fn redeem_at(
        &self,
        code: &str,
        device_name: Option<&str>,
        devices: &DeviceStore,
        now: DateTime<Utc>,
    ) -> Result<RedeemedPairing, PairError> {
        // Hash first, then compare digests constant-time: the comparison never
        // sees a length difference that depends on the secret, and no branch
        // depends on where two codes diverge.
        let supplied = hash_code(code);

        let mut state = self.lock();
        self.refresh_locked(&mut state);

        let matched = state.codes.iter().position(|record| {
            !record.is_used()
                && !record.is_expired_at(now)
                && constant_time_eq(&record.code_sha256, &supplied)
        });
        // Unknown, expired and already-used are one outcome here on purpose:
        // the HTTP layer maps all three to the same `401`.
        let Some(index) = matched else {
            return Err(PairError::InvalidOrExpired);
        };

        let record = state.codes[index].clone();
        let name = device_name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| record.device_name.clone())
            .unwrap_or_else(|| DEFAULT_DEVICE_NAME.to_string());

        // A device-table failure surfaces before `used_at` is written, so the
        // code survives for a retry.
        let (device, token) = devices.create(&name)?;

        let previous_used_at = state.codes[index].used_at.clone();
        state.codes[index].used_at = Some(format_rfc3339(now));
        if let Err(error) = self.save_locked(&mut state) {
            // The write failed, so the on-disk table still says "unused".
            // Restore the in-memory flag too, otherwise this process would
            // reject a code that the file (and the next restart) considers
            // redeemable. The device row created above never had its token
            // returned to anyone; revoke it so a retry does not accumulate
            // orphan devices.
            state.codes[index].used_at = previous_used_at;
            let _ = devices.revoke(&device.id);
            warn!(
                pairing_id = %record.id,
                device_id = %device.id,
                error = %error,
                "pairing store: failed to mark the code as used; rolled back so the code stays redeemable"
            );
            return Err(PairError::Store(error));
        }

        Ok(RedeemedPairing {
            pairing_id: record.id,
            device,
            token,
        })
    }

    /// Persist the current in-memory table atomically.
    pub fn save(&self) -> Result<(), PairingStoreError> {
        let mut state = self.lock();
        self.save_locked(&mut state)
    }

    fn save_locked(&self, state: &mut State) -> Result<(), PairingStoreError> {
        let bytes = serde_json::to_vec_pretty(&PairingFileRef {
            codes: &state.codes,
        })
        .map_err(|error| PairingStoreError::Serialize {
            reason: error.to_string(),
        })?;
        write_atomic(&self.path, &bytes)?;
        state.file_mtime = fs::metadata(&self.path)
            .ok()
            .and_then(|metadata| metadata.modified().ok());
        self.writes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

/// Hex-encoded SHA-256 of a full pairing code (prefix included).
pub fn hash_code(code: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(code.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Generate a fresh pairing code (`pair_` + 32 hex characters).
fn generate_code() -> String {
    // `rand::random` is the thread-local CSPRNG (ChaCha-based), reseeded from
    // the OS — exactly what a 128-bit one-time credential needs.
    let bytes: [u8; CODE_BYTES] = rand::random();
    let mut code = String::with_capacity(CODE_LEN);
    code.push_str(CODE_PREFIX);
    for byte in bytes {
        let _ = write!(&mut code, "{byte:02x}");
    }
    code
}

/// Render `now` as `2026-11-30T15:00:00Z`.
fn format_rfc3339(now: DateTime<Utc>) -> String {
    now.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn corrupt(path: &Path, reason: impl Into<String>) -> PairingStoreError {
    PairingStoreError::Corrupt {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

/// Read and validate the table, returning it with the observed mtime.
fn read_codes(path: &Path) -> Result<(Vec<PairingRecord>, Option<SystemTime>), PairingStoreError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), None));
        }
        Err(source) => {
            return Err(PairingStoreError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.is_dir() {
        return Err(corrupt(path, "expected a JSON file, found a directory"));
    }
    let file_mtime = metadata.modified().ok();
    let bytes = fs::read(path).map_err(|source| PairingStoreError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    Ok((parse_codes(path, &bytes)?, file_mtime))
}

/// Parse and validate one table document.
///
/// Validation is deliberately strict: a table with a malformed digest, an
/// unparseable timestamp or a duplicated id is rejected instead of being
/// half-honoured.
fn parse_codes(path: &Path, bytes: &[u8]) -> Result<Vec<PairingRecord>, PairingStoreError> {
    let file: PairingFile =
        serde_json::from_slice(bytes).map_err(|error| PairingStoreError::Corrupt {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;

    let mut codes = file.codes;
    for record in &mut codes {
        if record.id.trim().is_empty() {
            return Err(corrupt(path, "a pairing record has an empty id"));
        }
        if record.code_sha256.len() != SHA256_HEX_LEN
            || !record.code_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(corrupt(
                path,
                format!(
                    "pairing code {} has an invalid code_sha256 (expected {SHA256_HEX_LEN} hex characters)",
                    record.id
                ),
            ));
        }
        // Normalize: a hand-edited table with uppercase hex must still match
        // the lowercase digests produced by `hash_code`.
        record.code_sha256.make_ascii_lowercase();
        for (field, value) in [
            ("created_at", Some(&record.created_at)),
            ("expires_at", Some(&record.expires_at)),
            ("used_at", record.used_at.as_ref()),
        ] {
            let Some(value) = value else { continue };
            if DateTime::parse_from_rfc3339(value).is_err() {
                return Err(corrupt(
                    path,
                    format!(
                        "pairing code {} has an invalid {field} ({value:?}, expected RFC 3339 UTC)",
                        record.id
                    ),
                ));
            }
        }
    }

    for (index, record) in codes.iter().enumerate() {
        if codes[..index].iter().any(|seen| seen.id == record.id) {
            return Err(corrupt(
                path,
                format!("duplicate pairing code id {}", record.id),
            ));
        }
        if codes[..index]
            .iter()
            .any(|seen| seen.code_sha256 == record.code_sha256)
        {
            return Err(corrupt(
                path,
                format!("pairing code {} reuses another code's digest", record.id),
            ));
        }
    }
    Ok(codes)
}

/// Write `bytes` to `path` atomically, owner-only.
///
/// tmp file (0600, `O_NOFOLLOW`, fsync) → rename → directory fsync. A crash
/// leaves either the old table or the new one, never a truncated file that
/// would make the next start fail on a corrupt table.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), PairingStoreError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let write_error = |source: std::io::Error| PairingStoreError::Write {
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
            "pairing store: failed to restrict the directory to 0700"
        );
    }
}

/// Windows has no std-equivalent directory ACL call; the file keeps its own
/// ACL (`open_secure_file` applies it).
#[cfg(not(unix))]
fn restrict_directory(_directory: &Path) {}

/// Per-source-IP attempt budget for `POST /pair`.
///
/// Rejects the *N+1*-th attempt inside a fixed window starting at the first
/// attempt. The key is [`IpAddr`], never `SocketAddr`: TCP source ports change
/// on every request, so per-`SocketAddr` accounting would be trivially bypassed
/// by reconnecting.
///
/// Counting attempts rather than failures is deliberate: `/pair` is the code
/// guessing surface, so a successful guess must not refund the budget.
#[derive(Debug)]
pub struct PairAttemptLimiter {
    max_attempts: u32,
    window: Duration,
    entries: Mutex<HashMap<IpAddr, Attempts>>,
}

#[derive(Debug, Clone, Copy)]
struct Attempts {
    count: u32,
    window_start: Instant,
}

/// Above this many tracked sources the map is pruned of expired windows.
const PRUNE_THRESHOLD: usize = 1024;

impl PairAttemptLimiter {
    /// Create a limiter allowing `max_attempts` attempts per `window`.
    pub fn new(max_attempts: u32, window: Duration) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            window,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Maximum attempts allowed inside one window.
    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<IpAddr, Attempts>> {
        // A poisoned map only means some other request panicked mid-update; the
        // counts themselves stay usable, so recover instead of propagating.
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Record one attempt from `ip` and report whether it is within budget.
    ///
    /// `false` means "reject with 429"; the rejected attempt is not counted, so
    /// the source becomes admissible again as soon as the window expires.
    pub fn allow(&self, ip: &IpAddr) -> bool {
        self.allow_at(ip, Instant::now())
    }

    /// [`Self::allow`] with an explicit clock (test seam).
    pub fn allow_at(&self, ip: &IpAddr, now: Instant) -> bool {
        let mut entries = self.lock();
        self.prune(&mut entries, now);

        let entry = entries.entry(*ip).or_insert(Attempts {
            count: 0,
            window_start: now,
        });
        if now.saturating_duration_since(entry.window_start) >= self.window {
            entry.count = 0;
            entry.window_start = now;
        }
        if entry.count >= self.max_attempts {
            return false;
        }
        entry.count = entry.count.saturating_add(1);
        true
    }

    /// Attempts recorded for `ip` inside the current window (test helper).
    pub fn attempts(&self, ip: &IpAddr) -> u32 {
        self.lock().get(ip).map_or(0, |entry| entry.count)
    }

    fn prune(&self, entries: &mut HashMap<IpAddr, Attempts>, now: Instant) {
        if entries.len() <= PRUNE_THRESHOLD {
            return;
        }
        let window = self.window;
        entries.retain(|_, entry| now.saturating_duration_since(entry.window_start) < window);
    }
}

impl Default for PairAttemptLimiter {
    fn default() -> Self {
        Self::new(PAIR_RATE_MAX_ATTEMPTS, PAIR_RATE_WINDOW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::device_store::hash_token;
    use tempfile::TempDir;

    fn stores() -> (TempDir, PairingStore, DeviceStore) {
        let dir = TempDir::new().expect("temp dir");
        let pairing = PairingStore::load(dir.path().join(PAIRING_STORE_FILE)).expect("load");
        let devices = DeviceStore::load(dir.path().join("agent_devices.json")).expect("load");
        (dir, pairing, devices)
    }

    fn ip(n: u32) -> IpAddr {
        IpAddr::V4(std::net::Ipv4Addr::from(n))
    }

    // ---- code format -------------------------------------------------------

    #[test]
    fn code_is_prefix_plus_32_hex() {
        let (_dir, store, _devices) = stores();
        let (record, code) = store
            .create(Duration::from_secs(DEFAULT_TTL_SECS), Some("Pixel 8"))
            .expect("create");

        assert_eq!(code.len(), CODE_LEN);
        assert_eq!(CODE_LEN, 37);
        assert!(code.starts_with(CODE_PREFIX), "got {code}");
        let hex = &code[CODE_PREFIX.len()..];
        assert_eq!(hex.len(), CODE_HEX_LEN);
        assert_eq!(CODE_HEX_LEN, 32);
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "expected 32 lowercase hex chars, got {hex}"
        );
        assert!(is_well_formed_code(&code));
        // The stored digest is the sha256 of the whole code, prefix included.
        assert_eq!(record.code_sha256, hash_code(&code));
        assert_eq!(record.code_sha256.len(), SHA256_HEX_LEN);
        assert!(record.id.starts_with("pair_"));
        assert!(record.used_at.is_none());
        assert_eq!(record.device_name.as_deref(), Some("Pixel 8"));
    }

    #[test]
    fn codes_are_unique() {
        let (_dir, store, _devices) = stores();
        let (_, first) = store.create(Duration::from_secs(60), None).expect("a");
        let (_, second) = store.create(Duration::from_secs(60), None).expect("b");
        assert_ne!(first, second);
    }

    #[test]
    fn well_formed_check_is_format_only() {
        let valid = format!("pair_{}", "a".repeat(32));
        assert!(is_well_formed_code(&valid));
        assert!(is_well_formed_code(&format!("pair_{}", "A".repeat(32))));
        assert!(!is_well_formed_code("pair_"));
        assert!(!is_well_formed_code(&format!("pair_{}", "a".repeat(31))));
        assert!(!is_well_formed_code(&format!("pair_{}", "a".repeat(33))));
        assert!(!is_well_formed_code(&format!("pairs_{}", "a".repeat(32))));
        assert!(!is_well_formed_code(&format!("pair_{}", "z".repeat(32))));
        assert!(!is_well_formed_code(""));
    }

    // ---- TTL ---------------------------------------------------------------

    #[test]
    fn default_ttl_is_300_seconds() {
        assert_eq!(DEFAULT_TTL_SECS, 300);
        let (_dir, store, _devices) = stores();
        let (record, _code) = store
            .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
            .expect("create");
        let created = DateTime::parse_from_rfc3339(&record.created_at).expect("created");
        let expires = DateTime::parse_from_rfc3339(&record.expires_at).expect("expires");
        assert_eq!((expires - created).num_seconds(), 300);
    }

    #[test]
    fn ttl_outside_the_allowed_range_is_rejected() {
        let (_dir, store, _devices) = stores();
        assert!(matches!(
            store
                .create(Duration::from_secs(59), None)
                .expect_err("too short"),
            PairingStoreError::InvalidTtl { ttl_secs: 59 }
        ));
        assert!(matches!(
            store
                .create(Duration::from_secs(3601), None)
                .expect_err("too long"),
            PairingStoreError::InvalidTtl { ttl_secs: 3601 }
        ));
        // The boundaries are accepted.
        store.create(Duration::from_secs(60), None).expect("min");
        store.create(Duration::from_secs(3600), None).expect("max");
        assert_eq!(store.list().expect("list").len(), 2);
    }

    // ---- plaintext never reaches the disk ---------------------------------

    #[test]
    fn only_the_sha256_is_persisted() {
        let (dir, store, _devices) = stores();
        let (record, code) = store
            .create(Duration::from_secs(DEFAULT_TTL_SECS), None)
            .expect("create");

        let raw = fs::read_to_string(dir.path().join(PAIRING_STORE_FILE)).expect("read");
        assert!(!raw.contains(&code), "plaintext code leaked to disk");
        assert!(!raw.contains(code.trim_start_matches(CODE_PREFIX)));
        assert!(raw.contains(&record.code_sha256));
        assert!(raw.contains("\"code_sha256\""));
        assert!(raw.contains("\"created_at\""));
        assert!(raw.contains("\"expires_at\""));
        assert!(raw.contains("\"used_at\": null"));
        // The document shape is `{"codes": [...]}`.
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("json");
        assert!(parsed["codes"].is_array());
        // No `--device-name` → the five frozen fields only.
        let keys: Vec<&String> = parsed["codes"][0]
            .as_object()
            .expect("object")
            .keys()
            .collect();
        assert_eq!(
            keys,
            vec!["id", "code_sha256", "created_at", "expires_at", "used_at"]
        );
    }

    #[test]
    fn list_never_contains_code_material() {
        let (_dir, store, _devices) = stores();
        let (_record, code) = store.create(Duration::from_secs(60), None).expect("create");

        let serialized = serde_json::to_string(&store.list().expect("list")).expect("serialize");
        assert!(!serialized.contains(&code));
        assert!(!serialized.contains(code.trim_start_matches(CODE_PREFIX)));
        // Only the digest — not usable as a code — is exposed.
        assert!(serialized.contains(&hash_code(&code)));
    }

    // ---- redemption --------------------------------------------------------

    #[test]
    fn redeem_creates_a_device_and_burns_the_code() {
        let (_dir, store, devices) = stores();
        let (record, code) = store
            .create(Duration::from_secs(DEFAULT_TTL_SECS), Some("Pixel 8"))
            .expect("create");

        let redeemed = store.redeem(&code, None, &devices).expect("redeem");
        assert_eq!(redeemed.pairing_id, record.id);
        assert_eq!(redeemed.device.name, "Pixel 8");
        assert!(redeemed.device.id.starts_with("dev_"));
        assert!(redeemed.token.starts_with("qdi_"));
        assert_eq!(redeemed.device.token_sha256, hash_token(&redeemed.token));
        // The token really authenticates against the device table.
        assert!(devices.verify(&redeemed.token).is_some());

        // Marked used, and a second redemption is a 401.
        assert!(store.list().expect("list")[0].used_at.is_some());
        assert_eq!(
            store.redeem(&code, None, &devices).expect_err("second"),
            PairError::InvalidOrExpired
        );
        // The failed second attempt created no second device.
        assert_eq!(devices.list().expect("devices").len(), 1);
    }

    #[test]
    fn the_request_device_name_wins_over_the_stored_hint() {
        let (_dir, store, devices) = stores();
        let (_record, code) = store
            .create(Duration::from_secs(DEFAULT_TTL_SECS), Some("Pixel 8"))
            .expect("create");
        let redeemed = store
            .redeem(&code, Some("  Tablet  "), &devices)
            .expect("redeem");
        assert_eq!(redeemed.device.name, "Tablet");
    }

    #[test]
    fn a_missing_device_name_falls_back_to_the_default() {
        let (_dir, store, devices) = stores();
        let (_record, code) = store.create(Duration::from_secs(60), None).expect("create");
        let redeemed = store.redeem(&code, None, &devices).expect("redeem");
        assert_eq!(redeemed.device.name, DEFAULT_DEVICE_NAME);
    }

    #[test]
    fn an_unknown_code_is_invalid_or_expired() {
        let (_dir, store, devices) = stores();
        store.create(Duration::from_secs(60), None).expect("create");
        for candidate in [
            format!("pair_{}", "0".repeat(32)),
            String::new(),
            "pair_short".to_string(),
            hash_code("pair_x"),
        ] {
            assert_eq!(
                store
                    .redeem(&candidate, None, &devices)
                    .expect_err("must fail"),
                PairError::InvalidOrExpired,
                "candidate {candidate:?} must be rejected as invalid_or_expired"
            );
        }
        // Nothing was consumed and no device was created.
        assert!(store.list().expect("list")[0].used_at.is_none());
        assert!(devices.list().expect("devices").is_empty());
    }

    #[test]
    fn an_expired_code_is_invalid_or_expired() {
        let (_dir, store, devices) = stores();
        let (record, code) = store
            .create(Duration::from_secs(MIN_TTL_SECS), None)
            .expect("create");

        let expires = DateTime::parse_from_rfc3339(&record.expires_at)
            .expect("expires")
            .with_timezone(&Utc);
        // One second after the deadline: rejected, and not consumed.
        assert_eq!(
            store
                .redeem_at(
                    &code,
                    None,
                    &devices,
                    expires + chrono::Duration::seconds(1)
                )
                .expect_err("expired"),
            PairError::InvalidOrExpired
        );
        assert!(store.list().expect("list")[0].used_at.is_none());
        // One second before the deadline it still works.
        let redeemed = store
            .redeem_at(
                &code,
                None,
                &devices,
                expires - chrono::Duration::seconds(1),
            )
            .expect("redeem before expiry");
        assert!(redeemed.token.starts_with("qdi_"));
    }

    #[test]
    fn a_used_code_reports_the_same_error_as_an_expired_one() {
        let (_dir, store, devices) = stores();
        let (_record, used) = store.create(Duration::from_secs(60), None).expect("create");
        let (expired_record, expired) = store
            .create(Duration::from_secs(MIN_TTL_SECS), None)
            .expect("create");
        store.redeem(&used, None, &devices).expect("redeem");

        let expires = DateTime::parse_from_rfc3339(&expired_record.expires_at)
            .expect("expires")
            .with_timezone(&Utc);
        let now = expires + chrono::Duration::seconds(5);
        let used_error = store
            .redeem_at(&used, None, &devices, now)
            .expect_err("used");
        let expired_error = store
            .redeem_at(&expired, None, &devices, now)
            .expect_err("expired");
        let unknown_error = store
            .redeem_at(&format!("pair_{}", "f".repeat(32)), None, &devices, now)
            .expect_err("unknown");
        assert_eq!(used_error.to_string(), expired_error.to_string());
        assert_eq!(expired_error.to_string(), unknown_error.to_string());
        assert_eq!(used_error, PairError::InvalidOrExpired);
    }

    #[test]
    fn a_device_store_failure_does_not_consume_the_code() {
        let (dir, store, devices) = stores();
        let (_record, code) = store.create(Duration::from_secs(60), None).expect("create");
        let writes_before = store.write_count();

        // Make the device table unwritable: a directory cannot be replaced by
        // the atomic rename the device store performs.
        let device_path = dir.path().join("agent_devices.json");
        fs::create_dir(&device_path).expect("create blocking directory");

        let error = store
            .redeem(&code, None, &devices)
            .expect_err("device write must fail");
        assert!(matches!(error, PairError::Device(_)), "got {error:?}");
        assert_eq!(
            store.write_count(),
            writes_before,
            "the pairing table must not be written when the device row fails"
        );
        assert!(store.list().expect("list")[0].used_at.is_none());

        // Operator fixes the device table: the same code still works.
        fs::remove_dir(&device_path).expect("remove blocking directory");
        let redeemed = store
            .redeem(&code, None, &devices)
            .expect("retry after fixing the device table");
        assert!(redeemed.token.starts_with("qdi_"));
        assert!(store.list().expect("list")[0].used_at.is_some());
    }

    // ---- persistence / permissions ---------------------------------------

    #[cfg(unix)]
    #[test]
    fn file_is_0600_and_directory_is_0700() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("qidi-home").join(PAIRING_STORE_FILE);
        let store = PairingStore::load(&path).expect("load");
        store.create(Duration::from_secs(60), None).expect("create");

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
        let path = dir.path().join(PAIRING_STORE_FILE);
        let devices_path = dir.path().join("agent_devices.json");

        let (record, code) = {
            let store = PairingStore::load(&path).expect("load");
            store
                .create(Duration::from_secs(DEFAULT_TTL_SECS), Some("Pixel 8"))
                .expect("create")
        };

        let reloaded = PairingStore::load(&path).expect("reload");
        let listed = reloaded.list().expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], record);

        let devices = DeviceStore::load(&devices_path).expect("devices");
        let redeemed = reloaded.redeem(&code, None, &devices).expect("redeem");
        assert_eq!(redeemed.pairing_id, record.id);
    }

    #[test]
    fn a_missing_file_is_an_empty_table_not_an_error() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("nested").join(PAIRING_STORE_FILE);
        let store = PairingStore::load(&path).expect("missing file loads empty");
        assert!(store.list().expect("list").is_empty());
        // Loading never creates the file; only a write does.
        assert!(!path.exists());
        assert_eq!(store.write_count(), 0);
    }

    // ---- corruption is loud ----------------------------------------------

    #[test]
    fn a_corrupt_table_is_a_readable_error() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(PAIRING_STORE_FILE);
        fs::write(&path, b"{ this is not json").expect("write");

        let error = PairingStore::load(&path).expect_err("must fail");
        assert!(matches!(error, PairingStoreError::Corrupt { .. }));
        let message = error.to_string();
        assert!(message.contains("corrupt"), "got {message}");
        assert!(message.contains(PAIRING_STORE_FILE), "got {message}");
        // The broken file is left untouched — no silent reset.
        assert_eq!(
            fs::read_to_string(&path).expect("read"),
            "{ this is not json"
        );
    }

    #[test]
    fn a_bad_digest_is_corrupt() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(PAIRING_STORE_FILE);
        fs::write(
            &path,
            br#"{"codes":[{"id":"pair_1","code_sha256":"short","created_at":"2026-11-30T17:00:00Z","expires_at":"2026-11-30T17:05:00Z","used_at":null}]}"#,
        )
        .expect("write");

        let error = PairingStore::load(&path).expect_err("must fail");
        assert!(error.to_string().contains("invalid code_sha256"));
    }

    #[test]
    fn an_unparseable_timestamp_is_corrupt() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(PAIRING_STORE_FILE);
        let digest = "a".repeat(SHA256_HEX_LEN);
        fs::write(
            &path,
            format!(
                r#"{{"codes":[{{"id":"pair_1","code_sha256":"{digest}","created_at":"yesterday","expires_at":"2026-11-30T17:05:00Z","used_at":null}}]}}"#
            ),
        )
        .expect("write");

        let error = PairingStore::load(&path).expect_err("must fail");
        assert!(error.to_string().contains("invalid created_at"));
    }

    #[test]
    fn duplicate_ids_are_corrupt() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(PAIRING_STORE_FILE);
        let digest = "a".repeat(SHA256_HEX_LEN);
        let other = "b".repeat(SHA256_HEX_LEN);
        fs::write(
            &path,
            format!(
                r#"{{"codes":[
                    {{"id":"pair_1","code_sha256":"{digest}","created_at":"2026-11-30T17:00:00Z","expires_at":"2026-11-30T17:05:00Z","used_at":null}},
                    {{"id":"pair_1","code_sha256":"{other}","created_at":"2026-11-30T17:00:00Z","expires_at":"2026-11-30T17:05:00Z","used_at":null}}
                ]}}"#
            ),
        )
        .expect("write");

        let error = PairingStore::load(&path).expect_err("must fail");
        assert!(error.to_string().contains("duplicate pairing code id"));
    }

    // ---- external edits (CLI ↔ serve) ------------------------------------

    #[test]
    fn an_external_create_is_picked_up_by_mtime() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(PAIRING_STORE_FILE);
        let devices = DeviceStore::load(dir.path().join("agent_devices.json")).expect("devices");
        // A long-running handle, as `serve` holds it.
        let serve = PairingStore::load(&path).expect("load");
        assert!(serve.list().expect("list").is_empty());

        // A separate `qidi agent pairing create` process.
        let cli = PairingStore::load(&path).expect("load");
        let (_record, code) = cli.create(Duration::from_secs(60), None).expect("create");

        // The already-running handle re-reads before deciding.
        let redeemed = serve.redeem(&code, None, &devices).expect("redeem");
        assert!(redeemed.token.starts_with("qdi_"));
    }

    #[test]
    fn an_externally_corrupted_table_fails_closed() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join(PAIRING_STORE_FILE);
        let devices = DeviceStore::load(dir.path().join("agent_devices.json")).expect("devices");
        let store = PairingStore::load(&path).expect("load");
        let (_record, code) = store.create(Duration::from_secs(60), None).expect("create");

        fs::write(&path, b"garbage").expect("write");
        // Fail closed: an unreadable table redeems nothing.
        assert_eq!(
            store.redeem(&code, None, &devices).expect_err("must fail"),
            PairError::InvalidOrExpired
        );
        assert!(devices.list().expect("devices").is_empty());
    }

    // ---- rate limiter -----------------------------------------------------

    #[test]
    fn five_attempts_per_minute_then_429() {
        let limiter = PairAttemptLimiter::default();
        let source = ip(5001);
        for attempt in 1..=PAIR_RATE_MAX_ATTEMPTS {
            assert!(limiter.allow(&source), "attempt {attempt} must be allowed");
            assert_eq!(limiter.attempts(&source), attempt);
        }
        assert!(
            !limiter.allow(&source),
            "the sixth attempt must be rejected"
        );
        assert!(!limiter.allow(&source));
        // A rejected attempt is not counted, so the budget does not extend.
        assert_eq!(limiter.attempts(&source), PAIR_RATE_MAX_ATTEMPTS);
        // Another source is unaffected.
        assert!(limiter.allow(&ip(5002)));
    }

    #[test]
    fn the_budget_resets_when_the_window_expires() {
        let limiter = PairAttemptLimiter::new(2, Duration::from_secs(60));
        let source = ip(5003);
        let start = Instant::now();
        assert!(limiter.allow_at(&source, start));
        assert!(limiter.allow_at(&source, start + Duration::from_secs(1)));
        assert!(!limiter.allow_at(&source, start + Duration::from_secs(2)));
        assert!(limiter.allow_at(&source, start + Duration::from_secs(61)));
        assert_eq!(limiter.attempts(&source), 1);
        assert_eq!(limiter.max_attempts(), 2);
    }
}
