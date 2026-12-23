//! `{{vault:<account>.<field>}}` placeholder resolution.
//!
//! Resolution happens in `prepare_tool_call` AFTER permission checks, and only
//! the `PreparedToolCall.parsed_args` copy is rewritten — hooks, permission
//! prompts, `tool_call_start` raw_input and logs keep the placeholder text.

use cf_vault::{Vault, VaultError, VaultField};
use serde_json::Value;

pub const PLACEHOLDER_PREFIX: &str = "{{vault:";
const PLACEHOLDER_SUFFIX: &str = "}}";

/// Does any string inside this JSON value contain a vault placeholder?
pub fn contains_placeholder(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains(PLACEHOLDER_PREFIX),
        Value::Array(items) => items.iter().any(contains_placeholder),
        Value::Object(map) => map.values().any(contains_placeholder),
        _ => false,
    }
}

/// Recursively replace vault placeholders in a cloned JSON value.
pub fn resolve_placeholders_in_value(value: &Value, vault: &Vault) -> Result<Value, VaultError> {
    Ok(resolve_placeholders_in_value_with_variants(value, vault)?.0)
}

/// Like [`resolve_placeholders_in_value`] but also returns the secret variants
/// (raw/base64/hex/URL forms) that must be scrubbed from the tool result.
pub fn resolve_placeholders_in_value_with_variants(
    value: &Value,
    vault: &Vault,
) -> Result<(Value, Vec<String>), VaultError> {
    let mut variants = Vec::new();
    let resolved = resolve_value_inner(value, vault, &mut variants)?;
    variants.sort_by(|a, b| b.len().cmp(&a.len()));
    variants.dedup();
    Ok((resolved, variants))
}

fn resolve_value_inner(
    value: &Value,
    vault: &Vault,
    variants: &mut Vec<String>,
) -> Result<Value, VaultError> {
    match value {
        Value::String(text) => Ok(Value::String(resolve_text_inner(text, vault, variants)?)),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(resolve_value_inner(item, vault, variants)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, item) in map {
                out.insert(key.clone(), resolve_value_inner(item, vault, variants)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

/// Recursively redact secret variants from every string inside a JSON value.
pub fn redact_json_strings(value: &mut Value, variants: &[String]) {
    if variants.is_empty() {
        return;
    }
    match value {
        Value::String(text) => {
            *text = cf_vault::sanitize::redact(text, variants);
        }
        Value::Array(items) => {
            for item in items {
                redact_json_strings(item, variants);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                redact_json_strings(item, variants);
            }
        }
        _ => {}
    }
}

/// Resolve all placeholders inside one string.
pub fn resolve_text(text: &str, vault: &Vault) -> Result<String, VaultError> {
    let mut variants = Vec::new();
    resolve_text_inner(text, vault, &mut variants)
}

fn resolve_text_inner(
    text: &str,
    vault: &Vault,
    variants: &mut Vec<String>,
) -> Result<String, VaultError> {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel_start) = text[cursor..].find(PLACEHOLDER_PREFIX) {
        let start = cursor + rel_start;
        out.push_str(&text[cursor..start]);
        let body_start = start + PLACEHOLDER_PREFIX.len();
        let Some(rel_end) = text[body_start..].find(PLACEHOLDER_SUFFIX) else {
            return Err(VaultError::InvalidField(
                "unterminated vault placeholder".to_string(),
            ));
        };
        let end = body_start + rel_end;
        let body = text[body_start..end].trim();
        let (account, field_raw) = body.rsplit_once('.').ok_or_else(|| {
            VaultError::InvalidField(format!(
                "placeholder '{body}' must be <account>.<field>"
            ))
        })?;
        let account = account.trim();
        if account.is_empty() {
            return Err(VaultError::InvalidField(
                "vault placeholder account is empty".to_string(),
            ));
        }
        let field = VaultField::parse(field_raw).ok_or_else(|| {
            VaultError::InvalidField(format!(
                "unknown vault field '{field_raw}' (expected username|password|totp|url)"
            ))
        })?;
        let resolved = vault.resolve_field(account, field)?;
        variants.extend(cf_vault::sanitize::secret_variants(&resolved));
        out.push_str(&resolved);
        cursor = end + PLACEHOLDER_SUFFIX.len();
    }
    out.push_str(&text[cursor..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cf_vault::{AccountInput, MemoryKeyringStore};
    use std::sync::Arc;

    fn test_vault() -> (tempfile::TempDir, Vault) {
        let dir = tempfile::tempdir().unwrap();
        let keyring = Arc::new(MemoryKeyringStore::new());
        let mut vault = Vault::new(dir.path(), keyring, std::time::Duration::from_secs(0));
        vault.set_audit_enabled(false);
        vault
            .add_account(AccountInput {
                name: "demo".to_string(),
                username: "alice".to_string(),
                password: "p@ss".to_string(),
                url: Some("https://example.com".to_string()),
                ..Default::default()
            })
            .unwrap();
        (dir, vault)
    }

    #[test]
    fn resolves_nested_json_placeholders_and_leaves_other_values() {
        let (_dir, vault) = test_vault();
        let input = serde_json::json!({
            "text": "login {{vault:demo.username}} / {{vault:demo.password}}",
            "nested": [{"url": "{{vault:demo.url}}"}],
            "count": 3,
        });
        assert!(contains_placeholder(&input));
        let resolved = resolve_placeholders_in_value(&input, &vault).unwrap();
        assert_eq!(
            resolved["text"],
            serde_json::Value::String("login alice / p@ss".to_string())
        );
        assert_eq!(resolved["nested"][0]["url"], "https://example.com");
        assert_eq!(resolved["count"], 3);
        // Original value is untouched.
        assert!(input["text"]
            .as_str()
            .unwrap()
            .contains("{{vault:demo.password}}"));
    }

    #[test]
    fn invalid_unknown_and_locked_errors() {
        let (_dir, vault) = test_vault();
        let unknown_field = resolve_text("{{vault:demo.secret}}", &vault).unwrap_err();
        assert!(matches!(unknown_field, VaultError::InvalidField(_)));
        let missing_account = resolve_text("{{vault:ghost.password}}", &vault).unwrap_err();
        assert!(matches!(missing_account, VaultError::AccountNotFound(_)));
        let unterminated = resolve_text("{{vault:demo.password", &vault).unwrap_err();
        assert!(matches!(unterminated, VaultError::InvalidField(_)));
        vault.lock();
        let locked = resolve_text("{{vault:demo.password}}", &vault).unwrap_err();
        assert!(matches!(locked, VaultError::Locked));
    }

    #[test]
    fn text_without_placeholders_roundtrips() {
        let (_dir, vault) = test_vault();
        assert_eq!(resolve_text("plain text {not} }}", &vault).unwrap(), "plain text {not} }}");
        assert!(!contains_placeholder(&serde_json::json!({"a": "plain"})));
    }

    #[test]
    fn resolves_with_variants_and_redacts_json() {
        let (_dir, vault) = test_vault();
        let input = serde_json::json!({"text": "{{vault:demo.password}}"});
        let (resolved, variants) =
            resolve_placeholders_in_value_with_variants(&input, &vault).unwrap();
        assert_eq!(resolved["text"], "p@ss");
        assert!(variants.iter().any(|v| v == "p@ss"));
        let mut output = serde_json::json!({
            "stdout": "password is p@ss and base64 cEBzcw==",
            "nested": ["p@ss"],
        });
        redact_json_strings(&mut output, &variants);
        let text = output.to_string();
        assert!(!text.contains("p@ss"), "{text}");
        assert!(!text.contains("cEBzcw=="), "{text}");
    }
}
