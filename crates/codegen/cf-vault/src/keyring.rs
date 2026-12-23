//! OS keyring access behind a testable trait.

use crate::{Result, VaultError};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub const KEYRING_SERVICE: &str = "qidi";

/// Keyring abstraction so tests never depend on a real OS keyring.
pub trait KeyringStore: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>>;
    fn set(&self, service: &str, account: &str, value: &str) -> Result<()>;
    fn delete(&self, service: &str, account: &str) -> Result<()>;
}

/// Real OS keyring (Windows Credential Manager, macOS Keychain, Linux Secret
/// Service). Any unavailability is reported as an error — never a plaintext
/// fallback.
#[derive(Debug, Default)]
pub struct OsKeyringStore;

impl KeyringStore for OsKeyringStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| VaultError::Keyring(e.to_string()))?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(VaultError::Keyring(e.to_string())),
        }
    }

    fn set(&self, service: &str, account: &str, value: &str) -> Result<()> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| VaultError::Keyring(e.to_string()))?;
        entry
            .set_password(value)
            .map_err(|e| VaultError::Keyring(e.to_string()))
    }

    fn delete(&self, service: &str, account: &str) -> Result<()> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| VaultError::Keyring(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(VaultError::Keyring(e.to_string())),
        }
    }
}

/// In-memory keyring for tests and headless CLI verification.
#[derive(Debug, Clone, Default)]
pub struct MemoryKeyringStore {
    entries: Arc<Mutex<HashMap<(String, String), String>>>,
}

impl MemoryKeyringStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl KeyringStore for MemoryKeyringStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>> {
        Ok(self
            .entries
            .lock()
            .expect("keyring mutex poisoned")
            .get(&(service.to_string(), account.to_string()))
            .cloned())
    }

    fn set(&self, service: &str, account: &str, value: &str) -> Result<()> {
        self.entries
            .lock()
            .expect("keyring mutex poisoned")
            .insert((service.to_string(), account.to_string()), value.to_string());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<()> {
        self.entries
            .lock()
            .expect("keyring mutex poisoned")
            .remove(&(service.to_string(), account.to_string()));
        Ok(())
    }
}

/// Keyring account name derived from the canonical QIDI home path.
pub fn master_key_account(qidi_home: &Path) -> String {
    let canonical =
        std::fs::canonicalize(qidi_home).unwrap_or_else(|_| qidi_home.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("vault|{hex}")
}
