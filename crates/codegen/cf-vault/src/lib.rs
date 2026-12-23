//! `cf-vault` — local encrypted credential vault.
//!
//! - Whole vault file encrypted with AES-256-GCM under a scrypt-derived key.
//! - A random master key is stored in the OS keyring (no plaintext fallback).
//! - Lock state is per-instance and supports a "locked until explicit unlock"
//!   latch with an idle timeout.
//! - Cross-process writes are serialized by a file lock and atomic rename.

pub mod audit;
pub mod crypto;
pub mod keyring;
pub mod model;
pub mod sanitize;
pub mod store;
pub mod totp;

pub use audit::{append_audit, AuditEntry};
pub use keyring::{KeyringStore, MemoryKeyringStore, OsKeyringStore};
pub use model::{
    AccountInput, AccountMeta, AccountPatch, AccountRecord, VaultField, VaultFile, VaultStatus,
    VAULT_VERSION,
};
pub use store::VaultPaths;

use crate::store::FileLock;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroize;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("vault key missing from OS keyring: {0}")]
    KeyMissing(String),
    #[error("vault keyring error: {0}")]
    Keyring(String),
    #[error("vault decrypt failed: {0}")]
    Decrypt(String),
    #[error("vault deserialize failed: {0}")]
    Deserialize(String),
    #[error("vault serialization failed: {0}")]
    Serialize(String),
    #[error("unsupported vault version {0}")]
    VersionCheck(u8),
    #[error("vault is locked; run `/vault unlock` in the session or `qidi vault unlock`")]
    Locked,
    #[error("vault lock busy: {0}")]
    LockBusy(String),
    #[error("vault I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault crypto error: {0}")]
    Crypto(String),
    #[error("vault encryption failed")]
    Encrypt,
    #[error("account not found: {0}")]
    AccountNotFound(String),
    #[error("ambiguous account name '{0}' matches {1} accounts; use the account id")]
    AmbiguousAccount(String, usize),
    #[error("invalid account: {0}")]
    InvalidAccount(String),
    #[error("invalid vault field: {0}")]
    InvalidField(String),
}

impl VaultError {
    /// Stable machine-facing error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::KeyMissing(_) => "key_missing",
            Self::Keyring(_) => "keyring_load",
            Self::Decrypt(_) => "decrypt",
            Self::Deserialize(_) => "deserialize",
            Self::Serialize(_) => "file_write",
            Self::VersionCheck(_) => "version_check",
            Self::Locked => "locked",
            Self::LockBusy(_) => "lock_busy",
            Self::Io(_) => "file_write",
            Self::Crypto(_) => "crypto",
            Self::Encrypt => "crypto",
            Self::AccountNotFound(_) => "account_not_found",
            Self::AmbiguousAccount(_, _) => "ambiguous_account",
            Self::InvalidAccount(_) => "invalid_account",
            Self::InvalidField(_) => "invalid_field",
        }
    }
}

pub type Result<T> = std::result::Result<T, VaultError>;

struct UnlockedState {
    file: Arc<VaultFile>,
    envelope_hash: String,
    last_used: Instant,
}

#[derive(Default)]
struct InnerState {
    locked: bool,
    cache: Option<UnlockedState>,
}

/// Decrypted credentials for running a command with env injection.
#[derive(Debug, Clone, Default)]
pub struct ResolvedCredentials {
    pub account_name: String,
    pub username: String,
    pub password: String,
    pub totp: Option<String>,
    pub url: Option<String>,
    pub platform: Option<String>,
}

impl Drop for ResolvedCredentials {
    fn drop(&mut self) {
        self.password.zeroize();
        if let Some(totp) = self.totp.as_mut() {
            totp.zeroize();
        }
    }
}

/// A vault bound to one QIDI home and keyring store.
pub struct Vault {
    paths: VaultPaths,
    qidi_home: PathBuf,
    keyring: Arc<dyn KeyringStore>,
    inner: Mutex<InnerState>,
    idle_timeout: Duration,
    audit_enabled: bool,
}

impl Vault {
    pub fn new(
        qidi_home: impl Into<PathBuf>,
        keyring: Arc<dyn KeyringStore>,
        idle_timeout: Duration,
    ) -> Self {
        let qidi_home = qidi_home.into();
        Self {
            paths: VaultPaths::for_qidi_home(&qidi_home),
            qidi_home,
            keyring,
            inner: Mutex::new(InnerState::default()),
            idle_timeout,
            audit_enabled: true,
        }
    }

    /// Default idle timeout: `QIDI_VAULT_IDLE_TIMEOUT_SECS` (default 900s,
    /// `0` disables auto-lock).
    pub fn idle_timeout_from_env() -> Duration {
        let secs = std::env::var("QIDI_VAULT_IDLE_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(900);
        Duration::from_secs(secs)
    }

    pub fn from_qidi_home(qidi_home: impl Into<PathBuf>) -> Self {
        Self::new(
            qidi_home,
            Arc::new(OsKeyringStore),
            Self::idle_timeout_from_env(),
        )
    }

    pub fn open_default() -> Result<Self> {
        let qidi_home = cf_dirs::qidi_home();
        Ok(Self::from_qidi_home(qidi_home))
    }

    pub fn paths(&self) -> &VaultPaths {
        &self.paths
    }

    pub fn set_audit_enabled(&mut self, enabled: bool) {
        self.audit_enabled = enabled;
    }

    fn audit(&self, action: &str, account: Option<&str>, tool: Option<&str>, ok: bool, detail: Option<&str>) {
        if !self.audit_enabled {
            return;
        }
        let mut entry = AuditEntry::new(action, ok);
        if let Some(account) = account {
            entry.account = Some(account);
        }
        if let Some(tool) = tool {
            entry.tool = Some(tool);
        }
        if let Some(detail) = detail {
            entry.detail = Some(detail);
        }
        append_audit(&self.paths.audit_file, &entry);
    }

    /// Apply the idle timeout; returns true if currently locked.
    pub fn is_locked(&self) -> bool {
        let mut inner = self.inner.lock().expect("vault mutex poisoned");
        let expired = !inner.locked
            && !self.idle_timeout.is_zero()
            && inner
                .cache
                .as_ref()
                .is_some_and(|cache| cache.last_used.elapsed() >= self.idle_timeout);
        if expired {
            inner.locked = true;
            inner.cache = None;
        }
        inner.locked
    }

    /// Explicit session lock latch. Requires an explicit unlock before reuse.
    pub fn lock(&self) {
        let mut inner = self.inner.lock().expect("vault mutex poisoned");
        inner.locked = true;
        inner.cache = None;
        drop(inner);
        self.audit("lock", None, None, true, None);
    }

    /// Explicit unlock (also clears the locked-until-unlock latch and verifies
    /// the vault file can be decrypted, if present).
    pub fn unlock_explicit(&self) -> Result<()> {
        let file = self.load_from_disk()?;
        let envelope_hash = self.current_envelope_hash()?;
        let mut inner = self.inner.lock().expect("vault mutex poisoned");
        inner.locked = false;
        inner.cache = Some(UnlockedState {
            file: Arc::new(file),
            envelope_hash,
            last_used: Instant::now(),
        });
        drop(inner);
        self.audit("unlock", None, None, true, None);
        Ok(())
    }

    pub fn status(&self) -> VaultStatus {
        VaultStatus {
            locked: self.is_locked(),
            exists: self.paths.vault_file.exists(),
            vault_file: self.paths.vault_file.to_string_lossy().to_string(),
        }
    }

    fn ensure_unlocked(&self) -> Result<()> {
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        Ok(())
    }

    fn current_envelope_hash(&self) -> Result<String> {
        if !self.paths.vault_file.exists() {
            return Ok(String::new());
        }
        let bytes = fs::read(&self.paths.vault_file)?;
        Ok(hex_sha256(&bytes))
    }

    fn master_key(&self, create: bool) -> Result<Vec<u8>> {
        let account = keyring::master_key_account(&self.qidi_home);
        if let Some(encoded) = self.keyring.get(keyring::KEYRING_SERVICE, &account)? {
            let key = STANDARD
                .decode(encoded.as_bytes())
                .map_err(|e| VaultError::Keyring(format!("bad master key encoding: {e}")))?;
            if key.len() != 32 {
                return Err(VaultError::Keyring(format!(
                    "master key must be 32 bytes, got {}",
                    key.len()
                )));
            }
            return Ok(key);
        }
        if !create {
            return Err(VaultError::KeyMissing(account));
        }
        let key = crypto::generate_master_key();
        let encoded = STANDARD.encode(key);
        self.keyring
            .set(keyring::KEYRING_SERVICE, &account, &encoded)?;
        Ok(key.to_vec())
    }

    fn load_from_disk(&self) -> Result<VaultFile> {
        if !self.paths.vault_file.exists() {
            return Ok(VaultFile::default());
        }
        let envelope = fs::read_to_string(&self.paths.vault_file)?;
        let key = self.master_key(false)?;
        let plaintext = crypto::decrypt(&envelope, &key)?;
        let file: VaultFile = serde_json::from_slice(&plaintext)
            .map_err(|e| VaultError::Deserialize(e.to_string()))?;
        if file.version > VAULT_VERSION {
            return Err(VaultError::VersionCheck(file.version));
        }
        Ok(file)
    }

    fn load_unlocked_file(&self) -> Result<Arc<VaultFile>> {
        self.ensure_unlocked()?;
        if !self.paths.vault_file.exists() {
            return Ok(Arc::new(VaultFile::default()));
        }
        let envelope_hash = self.current_envelope_hash()?;
        {
            let mut inner = self.inner.lock().expect("vault mutex poisoned");
            if inner.locked {
                return Err(VaultError::Locked);
            }
            if let Some(cache) = inner.cache.as_mut() {
                if cache.envelope_hash == envelope_hash {
                    cache.last_used = Instant::now();
                    return Ok(Arc::clone(&cache.file));
                }
            }
        }
        let file = Arc::new(self.load_from_disk()?);
        let mut inner = self.inner.lock().expect("vault mutex poisoned");
        if inner.locked {
            return Err(VaultError::Locked);
        }
        inner.cache = Some(UnlockedState {
            file: Arc::clone(&file),
            envelope_hash,
            last_used: Instant::now(),
        });
        Ok(file)
    }

    fn mutate<T>(&self, f: impl FnOnce(&mut VaultFile) -> Result<T>) -> Result<T> {
        self.ensure_unlocked()?;
        self.paths.ensure_root()?;
        let _file_lock = FileLock::acquire(&self.paths.lock_file)?;
        // Re-check after waiting for the lock: another process may have
        // written while we waited; always load the latest on-disk state.
        self.ensure_unlocked()?;
        let (mut file, key) = if self.paths.vault_file.exists() {
            (self.load_from_disk()?, self.master_key(false)?)
        } else {
            (VaultFile::default(), self.master_key(true)?)
        };
        let out = f(&mut file)?;
        let plaintext = serde_json::to_vec(&file)
            .map_err(|e| VaultError::Serialize(e.to_string()))?;
        let envelope = crypto::encrypt(&plaintext, &key)?;
        store::atomic_write(&self.paths.vault_file, envelope.as_bytes())?;
        let envelope_hash = hex_sha256(envelope.as_bytes());
        let mut inner = self.inner.lock().expect("vault mutex poisoned");
        // Never clear a lock latch that another thread flipped while this
        // write was in flight (e.g. idle timeout or explicit lock()).
        if !inner.locked {
            inner.cache = Some(UnlockedState {
                file: Arc::new(file),
                envelope_hash,
                last_used: Instant::now(),
            });
        }
        Ok(out)
    }

    fn find_index(file: &VaultFile, account: &str) -> Result<usize> {
        let needle = account.trim();
        if needle.is_empty() {
            return Err(VaultError::AccountNotFound(String::new()));
        }
        if let Some(idx) = file.records.iter().position(|r| r.id == needle) {
            return Ok(idx);
        }
        let exact: Vec<usize> = file
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == needle)
            .map(|(i, _)| i)
            .collect();
        match exact.len() {
            1 => return Ok(exact[0]),
            0 => {}
            n => return Err(VaultError::AmbiguousAccount(needle.to_string(), n)),
        }
        let folded = needle.to_ascii_lowercase();
        let ci: Vec<usize> = file
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name.to_ascii_lowercase() == folded)
            .map(|(i, _)| i)
            .collect();
        match ci.len() {
            1 => Ok(ci[0]),
            0 => Err(VaultError::AccountNotFound(needle.to_string())),
            n => Err(VaultError::AmbiguousAccount(needle.to_string(), n)),
        }
    }

    pub fn list_accounts(&self) -> Result<Vec<AccountMeta>> {
        let file = self.load_unlocked_file()?;
        let metas: Vec<AccountMeta> = file.records.iter().map(AccountMeta::from_record).collect();
        self.audit("list", None, None, true, None);
        Ok(metas)
    }

    pub fn resolve_record(&self, account: &str) -> Result<AccountRecord> {
        let file = self.load_unlocked_file()?;
        let idx = Self::find_index(&file, account)?;
        Ok(file.records[idx].clone())
    }

    pub fn resolve_field(&self, account: &str, field: VaultField) -> Result<String> {
        let record = self.resolve_record(account)?;
        match field {
            VaultField::Username => Ok(record.username.clone()),
            VaultField::Password => Ok(record.password.clone()),
            VaultField::Url => record
                .url
                .clone()
                .filter(|u| !u.trim().is_empty())
                .ok_or_else(|| VaultError::InvalidField("account has no url".to_string())),
            VaultField::Totp => {
                let secret = record.totp_secret.as_deref().ok_or_else(|| {
                    VaultError::InvalidField("account has no TOTP secret".to_string())
                })?;
                totp::totp_code(secret, totp::now_unix())
            }
        }
    }

    pub fn resolve_for_run(&self, account: &str) -> Result<ResolvedCredentials> {
        let record = self.resolve_record(account)?;
        let totp = match record.totp_secret.as_deref() {
            Some(secret) if !secret.trim().is_empty() => {
                Some(totp::totp_code(secret, totp::now_unix())?)
            }
            _ => None,
        };
        Ok(ResolvedCredentials {
            account_name: record.name.clone(),
            username: record.username.clone(),
            password: record.password.clone(),
            totp,
            url: record.url.clone(),
            platform: record.platform.clone(),
        })
    }

    pub fn totp_for(&self, account: &str) -> Result<String> {
        let record = self.resolve_record(account)?;
        let secret = record
            .totp_secret
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| VaultError::InvalidField("account has no TOTP secret".to_string()))?;
        self.audit("use", Some(&record.name), None, true, Some("totp"));
        totp::totp_code(secret, totp::now_unix())
    }

    pub fn add_account(&self, input: AccountInput) -> Result<AccountMeta> {
        let name = input.name.trim().to_string();
        let username = input.username.trim().to_string();
        if name.is_empty() {
            return Err(VaultError::InvalidAccount("name must not be empty".to_string()));
        }
        if username.is_empty() {
            return Err(VaultError::InvalidAccount(
                "username must not be empty".to_string(),
            ));
        }
        let record = AccountRecord {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.clone(),
            platform: input.platform.clone().filter(|v| !v.trim().is_empty()),
            url: input.url.clone().filter(|v| !v.trim().is_empty()),
            username,
            password: input.password.clone(),
            totp_secret: input.totp_secret.clone().filter(|v| !v.trim().is_empty()),
            notes: input.notes.clone().filter(|v| !v.trim().is_empty()),
        };
        let meta = AccountMeta::from_record(&record);
        let name_for_audit = name.clone();
        let result = self.mutate(move |file| {
            if file
                .records
                .iter()
                .any(|existing| existing.name.eq_ignore_ascii_case(&name))
            {
                return Err(VaultError::InvalidAccount(format!(
                    "duplicate account name '{name}'"
                )));
            }
            file.records.push(record);
            Ok(())
        });
        match result {
            Ok(()) => {
                self.audit("add", Some(&name_for_audit), None, true, None);
                Ok(meta)
            }
            Err(err) => {
                self.audit("add", Some(&name_for_audit), None, false, Some(err.code()));
                Err(err)
            }
        }
    }

    pub fn update_account(&self, account: &str, patch: AccountPatch) -> Result<AccountMeta> {
        let account_key = account.trim().to_string();
        let meta = self.mutate(|file| {
            let idx = Self::find_index(file, &account_key)?;
            let record = &mut file.records[idx];
            if let Some(platform) = patch.platform.clone() {
                record.platform = platform.filter(|v| !v.trim().is_empty());
            }
            if let Some(url) = patch.url.clone() {
                record.url = url.filter(|v| !v.trim().is_empty());
            }
            if let Some(username) = patch.username.clone() {
                let trimmed = username.trim();
                if trimmed.is_empty() {
                    return Err(VaultError::InvalidAccount(
                        "username must not be empty".to_string(),
                    ));
                }
                record.username = trimmed.to_string();
            }
            if let Some(password) = patch.password.clone() {
                record.password = password;
            }
            if let Some(totp_secret) = patch.totp_secret.clone() {
                record.totp_secret = totp_secret.filter(|v| !v.trim().is_empty());
            }
            if let Some(notes) = patch.notes.clone() {
                record.notes = notes.filter(|v| !v.trim().is_empty());
            }
            Ok(AccountMeta::from_record(record))
        })?;
        self.audit("update", Some(&meta.name), None, true, None);
        Ok(meta)
    }

    pub fn remove_account(&self, account: &str) -> Result<String> {
        let account_key = account.trim().to_string();
        let removed = self.mutate(|file| {
            let idx = Self::find_index(file, &account_key)?;
            let record = file.records.remove(idx);
            Ok(record.name.clone())
        })?;
        self.audit("delete", Some(&removed), None, true, None);
        Ok(removed)
    }

    #[cfg(test)]
    pub fn force_idle_since(&self, age: Duration) {
        let mut inner = self.inner.lock().expect("vault mutex poisoned");
        if let Some(cache) = inner.cache.as_mut() {
            cache.last_used = Instant::now() - age;
        }
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Resolve a default vault path helper for callers that only have a home path.
pub fn vault_paths_for(qidi_home: &Path) -> VaultPaths {
    VaultPaths::for_qidi_home(qidi_home)
}

#[cfg(test)]
mod tests;
