//! RFC 6238 TOTP (SHA-1, 30s period, 6 digits) and Base32 decoding.

use crate::{Result, VaultError};
use hmac::{Hmac, Mac};
use sha1::Sha1;

type HmacSha1 = Hmac<Sha1>;

pub const PERIOD_SECS: u64 = 30;
pub const DIGITS: u32 = 6;

/// Normalize a TOTP secret: accepts raw Base32, spaced/hyphenated Base32, or
/// an `otpauth://` URI (extracts the `secret` query parameter).
pub fn normalize_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    let raw = if trimmed.to_ascii_lowercase().starts_with("otpauth://") {
        extract_otpauth_secret(trimmed).unwrap_or_default()
    } else {
        trimmed.to_string()
    };
    raw.chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .collect::<String>()
        .to_ascii_uppercase()
}

fn extract_otpauth_secret(uri: &str) -> Option<String> {
    let (_, query) = uri.split_once('?')?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=')?;
        if key.eq_ignore_ascii_case("secret") {
            return Some(value.to_string());
        }
    }
    None
}

fn base32_value(c: char) -> Option<u8> {
    match c {
        'A'..='Z' => Some(c as u8 - b'A'),
        '2'..='7' => Some(c as u8 - b'2' + 26),
        _ => None,
    }
}

/// Decode a normalized Base32 secret (RFC 4648 alphabet, padding optional).
pub fn decode_base32(secret: &str) -> Result<Vec<u8>> {
    let normalized = normalize_secret(secret);
    if normalized.is_empty() {
        return Err(VaultError::InvalidAccount("empty TOTP secret".to_string()));
    }
    let mut out = Vec::with_capacity(normalized.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for c in normalized.chars() {
        let value = base32_value(c).ok_or_else(|| {
            VaultError::InvalidAccount(format!("invalid Base32 character '{c}' in TOTP secret"))
        })? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

/// RFC 6238 TOTP code for the given Unix timestamp (seconds).
pub fn totp_code(secret: &str, unix_secs: u64) -> Result<String> {
    let key = decode_base32(secret)?;
    let counter = unix_secs / PERIOD_SECS;
    let mut mac = HmacSha1::new_from_slice(&key)
        .map_err(|e| VaultError::Crypto(format!("hmac init failed: {e}")))?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    if digest.len() != 20 {
        return Err(VaultError::Crypto("unexpected HMAC-SHA1 length".to_string()));
    }
    let offset = (digest[19] & 0x0f) as usize;
    let binary = u32::from_be_bytes([
        digest[offset],
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ]) & 0x7fff_ffff;
    let code = binary % 10u32.pow(DIGITS);
    Ok(format!("{code:0width$}", width = DIGITS as usize))
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
