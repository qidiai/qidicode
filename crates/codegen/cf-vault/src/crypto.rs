//! Versioned AES-256-GCM envelope with scrypt key derivation.

use crate::model::VAULT_VERSION;
use crate::VaultError;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};

const KDF_NAME: &str = "scrypt";
const LOG_N: u8 = 15;
const R: u32 = 8;
const P: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KdfParams {
    pub log_n: u8,
    pub r: u32,
    pub p: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u8,
    pub kdf: String,
    pub salt: String,
    pub params: KdfParams,
    pub nonce: String,
    pub ciphertext: String,
}

fn random_bytes(out: &mut [u8]) {
    rand::rng().fill_bytes(out);
}

fn derive_key(secret: &[u8], salt: &[u8]) -> Result<[u8; 32], VaultError> {
    let params = scrypt::Params::new(LOG_N, R, P, 32)
        .map_err(|e| VaultError::Crypto(format!("invalid scrypt params: {e}")))?;
    let mut key = [0u8; 32];
    scrypt::scrypt(secret, salt, &params, &mut key)
        .map_err(|e| VaultError::Crypto(format!("scrypt derivation failed: {e}")))?;
    Ok(key)
}

/// Encrypt plaintext bytes with a 32-byte master key.
pub fn encrypt(plaintext: &[u8], master_key: &[u8]) -> Result<String, VaultError> {
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    random_bytes(&mut salt);
    random_bytes(&mut nonce);
    let key = derive_key(master_key, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| VaultError::Crypto(format!("invalid key: {e}")))?;
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce), plaintext)
        .map_err(|_| VaultError::Encrypt)?;
    let envelope = Envelope {
        version: VAULT_VERSION,
        kdf: KDF_NAME.to_string(),
        salt: STANDARD.encode(salt),
        params: KdfParams {
            log_n: LOG_N,
            r: R,
            p: P,
        },
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(ciphertext),
    };
    serde_json::to_string(&envelope).map_err(|e| VaultError::Serialize(e.to_string()))
}

/// Decrypt an envelope string with the 32-byte master key.
pub fn decrypt(envelope_json: &str, master_key: &[u8]) -> Result<Vec<u8>, VaultError> {
    let envelope: Envelope =
        serde_json::from_str(envelope_json).map_err(|e| VaultError::Deserialize(e.to_string()))?;
    if envelope.version > VAULT_VERSION {
        return Err(VaultError::VersionCheck(envelope.version));
    }
    if envelope.kdf != KDF_NAME {
        return Err(VaultError::Crypto(format!(
            "unsupported kdf '{}'",
            envelope.kdf
        )));
    }
    if envelope.params.log_n != LOG_N || envelope.params.r != R || envelope.params.p != P {
        return Err(VaultError::Crypto(
            "unsupported scrypt parameter set".to_string(),
        ));
    }
    let salt = STANDARD
        .decode(envelope.salt.as_bytes())
        .map_err(|e| VaultError::Decrypt(format!("bad salt: {e}")))?;
    let nonce = STANDARD
        .decode(envelope.nonce.as_bytes())
        .map_err(|e| VaultError::Decrypt(format!("bad nonce: {e}")))?;
    if nonce.len() != 12 {
        return Err(VaultError::Decrypt("nonce must be 12 bytes".to_string()));
    }
    let ciphertext = STANDARD
        .decode(envelope.ciphertext.as_bytes())
        .map_err(|e| VaultError::Decrypt(format!("bad ciphertext: {e}")))?;
    let key = derive_key(master_key, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| VaultError::Crypto(format!("invalid key: {e}")))?;
    let nonce_arr: [u8; 12] = nonce
        .as_slice()
        .try_into()
        .map_err(|_| VaultError::Decrypt("nonce must be 12 bytes".to_string()))?;
    cipher
        .decrypt(&Nonce::from(nonce_arr), ciphertext.as_ref())
        .map_err(|_| VaultError::Decrypt("wrong key or corrupted ciphertext".to_string()))
}

/// Generate a random 32-byte master key.
pub fn generate_master_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    random_bytes(&mut key);
    key
}
