//! Data model for the encrypted credential vault.

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// On-disk plaintext schema version (stored inside the encrypted envelope).
pub const VAULT_VERSION: u8 = 1;

/// A stored account record. Serialized only inside the encrypted vault file.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct AccountRecord {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub username: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl Drop for AccountRecord {
    fn drop(&mut self) {
        self.password.zeroize();
        if let Some(secret) = self.totp_secret.as_mut() {
            secret.zeroize();
        }
    }
}

/// User-supplied fields for creating a new account.
#[derive(Debug, Clone, Default)]
pub struct AccountInput {
    pub name: String,
    pub platform: Option<String>,
    pub url: Option<String>,
    pub username: String,
    pub password: String,
    pub totp_secret: Option<String>,
    pub notes: Option<String>,
}

/// Optional fields to update on an existing account. `None` leaves the
/// existing value untouched.
#[derive(Debug, Clone, Default)]
pub struct AccountPatch {
    pub platform: Option<Option<String>>,
    pub url: Option<Option<String>>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub totp_secret: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

/// Metadata safe to expose to the model: never includes password or TOTP secret.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountMeta {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub has_totp: bool,
}

impl AccountMeta {
    pub fn from_record(record: &AccountRecord) -> Self {
        Self {
            id: record.id.clone(),
            name: record.name.clone(),
            platform: record.platform.clone(),
            url: record.url.clone(),
            username: record.username.clone(),
            notes: record.notes.clone(),
            has_totp: record.totp_secret.as_deref().is_some_and(|s| !s.trim().is_empty()),
        }
    }
}

/// Plaintext payload encrypted inside the envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultFile {
    pub version: u8,
    pub records: Vec<AccountRecord>,
}

impl Default for VaultFile {
    fn default() -> Self {
        Self {
            version: VAULT_VERSION,
            records: Vec::new(),
        }
    }
}

/// Supported placeholder fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultField {
    Username,
    Password,
    Totp,
    Url,
}

impl VaultField {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "username" => Some(Self::Username),
            "password" => Some(Self::Password),
            "totp" => Some(Self::Totp),
            "url" => Some(Self::Url),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Username => "username",
            Self::Password => "password",
            Self::Totp => "totp",
            Self::Url => "url",
        }
    }
}

/// Secret-free status summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultStatus {
    pub locked: bool,
    pub exists: bool,
    pub vault_file: String,
}
