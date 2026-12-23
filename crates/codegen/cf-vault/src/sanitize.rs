//! Secret redaction helpers.

use crate::model::AccountRecord;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;

pub const REDACTED: &str = "[已隐藏的凭据]";

/// Build all textual variants of the account's secrets that must be scrubbed
/// from tool output: raw, base64 (standard/url), hex (lower/upper), and
/// URL-encoded forms.
pub fn secret_variants(secret: &str) -> Vec<String> {
    let mut variants = Vec::new();
    if secret.is_empty() {
        return variants;
    }
    variants.push(secret.to_string());
    variants.push(STANDARD.encode(secret.as_bytes()));
    variants.push(URL_SAFE_NO_PAD.encode(secret.as_bytes()));
    let hex: String = secret.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    variants.push(hex.clone());
    variants.push(hex.to_ascii_uppercase());
    let encoded = url_encode(secret);
    if encoded != secret {
        variants.push(encoded);
    }
    variants
}

pub fn collect_variants(account: &AccountRecord, totp: Option<&str>) -> Vec<String> {
    let mut variants = Vec::new();
    let mut push_secret = |secret: &str| {
        variants.extend(secret_variants(secret));
    };
    push_secret(&account.password);
    if let Some(totp) = totp {
        push_secret(totp);
    }
    if let Some(secret) = account.totp_secret.as_deref() {
        push_secret(secret);
    }
    variants.sort_by(|a, b| b.len().cmp(&a.len()));
    variants.dedup();
    variants
}

/// Marsenne-style percent encoding for URL query/form values.
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Replace every occurrence of the given secret variants with [`REDACTED`].
pub fn redact(text: &str, variants: &[String]) -> String {
    let mut out = text.to_string();
    for variant in variants {
        if variant.is_empty() {
            continue;
        }
        if out.contains(variant) {
            out = out.replace(variant, REDACTED);
        }
    }
    out
}

/// Convenience: redact all variants for `account` plus a current TOTP code.
pub fn redact_account_output(text: &str, account: &AccountRecord, totp: Option<&str>) -> String {
    let variants = collect_variants(account, totp);
    redact(text, &variants)
}
