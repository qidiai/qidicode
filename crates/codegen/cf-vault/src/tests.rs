use super::*;
use crate::sanitize::{collect_variants, redact};
use std::sync::Arc;

fn test_vault(keyring: Arc<dyn KeyringStore>, idle: Duration) -> (tempfile::TempDir, Vault) {
    let dir = tempfile::tempdir().unwrap();
    let vault = Vault::new(dir.path(), keyring, idle);
    (dir, vault)
}

fn sample_input(name: &str, password: &str, totp_secret: Option<&str>) -> AccountInput {
    AccountInput {
        name: name.to_string(),
        platform: Some("example".to_string()),
        url: Some("https://example.com/login".to_string()),
        username: format!("{name}-user"),
        password: password.to_string(),
        totp_secret: totp_secret.map(str::to_string),
        notes: Some("note".to_string()),
    }
}

#[test]
fn crypto_roundtrip_and_wrong_key() {
    let key = crypto::generate_master_key();
    let plaintext = b"{\"version\":1,\"records\":[]}";
    let envelope = crypto::encrypt(plaintext, &key).unwrap();
    assert_ne!(envelope.as_bytes(), plaintext);
    let decrypted = crypto::decrypt(&envelope, &key).unwrap();
    assert_eq!(decrypted, plaintext);

    let other = crypto::generate_master_key();
    assert!(matches!(
        crypto::decrypt(&envelope, &other),
        Err(VaultError::Decrypt(_))
    ));
}

#[test]
fn crypto_rejects_future_version() {
    let key = crypto::generate_master_key();
    let envelope = crypto::encrypt(b"{}", &key).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&envelope).unwrap();
    value["version"] = serde_json::json!(99);
    let tampered = serde_json::to_string(&value).unwrap();
    assert!(matches!(
        crypto::decrypt(&tampered, &key),
        Err(VaultError::VersionCheck(99))
    ));
}

#[test]
fn totp_rfc6238_vectors() {
    // RFC 6238 Appendix B SHA-1 seed "12345678901234567890".
    let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    assert_eq!(totp::totp_code(secret, 59).unwrap(), "287082");
    assert_eq!(totp::totp_code(secret, 1_111_111_109).unwrap(), "081804");
    assert_eq!(totp::totp_code(secret, 1_234_567_890).unwrap(), "005924");
    assert_eq!(
        totp::totp_code("otpauth://totp/test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=x", 59)
            .unwrap(),
        "287082"
    );
    assert_eq!(totp::normalize_secret("gezd gnbv-gy3t"), "GEZDGNBVGY3T");
}

#[test]
fn sanitize_redacts_all_variants() {
    let mut record = AccountRecord::default();
    record.password = "s3cret!pass".to_string();
    record.totp_secret = Some("GEZDGNBVGY3TQOJQ".to_string());
    let variants = collect_variants(&record, Some("287082"));
    let text = format!(
        "pw={} b64={} hex={} totp=287082 secret=GEZDGNBVGY3TQOJQ",
        "s3cret!pass",
        base64::engine::general_purpose::STANDARD.encode(b"s3cret!pass"),
        "s3cret!pass".bytes().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let redacted = redact(&text, &variants);
    assert!(!redacted.contains("s3cret!pass"));
    assert!(!redacted.contains("287082"));
    assert!(!redacted.contains("GEZDGNBVGY3TQOJQ"));
    assert!(redacted.contains(sanitize::REDACTED));
    let _ = record;
}

#[test]
fn add_list_resolve_remove_and_file_is_encrypted() {
    let keyring = Arc::new(MemoryKeyringStore::new());
    let (_dir, vault) = test_vault(keyring, Duration::from_secs(0));
    let meta = vault
        .add_account(sample_input("demo", "p@ssw0rd", Some("GEZDGNBVGY3TQOJQ")))
        .unwrap();
    assert_eq!(meta.name, "demo");
    assert!(meta.has_totp);
    assert!(!meta.username.is_empty());

    let accounts = vault.list_accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].name, "demo");

    assert_eq!(
        vault
            .resolve_field("demo", VaultField::Password)
            .unwrap(),
        "p@ssw0rd"
    );
    assert_eq!(
        vault.resolve_field(&meta.id, VaultField::Username).unwrap(),
        "demo-user"
    );
    assert!(vault.resolve_field("demo", VaultField::Totp).unwrap().len() == 6);

    // On-disk file must be ciphertext and must never contain the password.
    let raw = std::fs::read_to_string(&vault.paths().vault_file).unwrap();
    assert!(!raw.contains("p@ssw0rd"));
    assert!(!raw.contains("demo"));
    assert!(raw.contains("ciphertext"));

    // Update and remove.
    let updated = vault
        .update_account(
            "demo",
            {
                let mut patch = AccountPatch::default();
                patch.password = Some("new-password".to_string());
                patch
            },
        )
        .unwrap();
    assert_eq!(updated.name, "demo");
    assert_eq!(
        vault.resolve_field("demo", VaultField::Password).unwrap(),
        "new-password"
    );
    let removed = vault.remove_account("demo").unwrap();
    assert_eq!(removed, "demo");
    assert!(vault.list_accounts().unwrap().is_empty());
}

#[test]
fn keyring_missing_fails_closed() {
    let keyring = Arc::new(MemoryKeyringStore::new());
    let (_dir, vault) = test_vault(keyring, Duration::from_secs(0));
    vault
        .add_account(sample_input("demo", "pw", None))
        .unwrap();
    // A fresh keyring without the master key must refuse to decrypt.
    let empty = Arc::new(MemoryKeyringStore::new());
    let (dir, _) = test_vault(Arc::clone(&empty) as Arc<dyn KeyringStore>, Duration::from_secs(0));
    let vault2 = Vault::new(dir.path(), empty, Duration::from_secs(0));
    std::fs::create_dir_all(vault2.paths().root_dir.clone()).unwrap();
    std::fs::copy(
        &vault.paths().vault_file,
        &vault2.paths().vault_file,
    )
    .unwrap();
    assert!(matches!(
        vault2.list_accounts(),
        Err(VaultError::KeyMissing(_))
    ));
}

#[test]
fn lock_latch_requires_explicit_unlock_and_idle_timeout_autolocks() {
    let keyring = Arc::new(MemoryKeyringStore::new());
    let (_dir, vault) = test_vault(keyring, Duration::from_secs(0));
    vault
        .add_account(sample_input("demo", "pw", None))
        .unwrap();
    vault.lock();
    assert!(vault.is_locked());
    assert!(matches!(vault.list_accounts(), Err(VaultError::Locked)));
    vault.unlock_explicit().unwrap();
    assert!(!vault.is_locked());
    assert_eq!(vault.list_accounts().unwrap().len(), 1);

    // Idle timeout: force an old last-used timestamp.
    let keyring = Arc::new(MemoryKeyringStore::new());
    let (_dir2, vault2) = test_vault(keyring, Duration::from_millis(10));
    vault2
        .add_account(sample_input("idle", "pw", None))
        .unwrap();
    vault2.force_idle_since(Duration::from_secs(5));
    assert!(vault2.is_locked());
    assert!(matches!(vault2.list_accounts(), Err(VaultError::Locked)));
    vault2.unlock_explicit().unwrap();
    assert_eq!(vault2.list_accounts().unwrap().len(), 1);
}

#[test]
fn concurrent_writers_use_file_lock_without_lost_updates() {
    let keyring = Arc::new(MemoryKeyringStore::new());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    // Seed the master key through one vault instance.
    let seed = Vault::new(&path, Arc::clone(&keyring) as Arc<dyn KeyringStore>, Duration::from_secs(0));
    seed.add_account(sample_input("seed", "pw", None)).unwrap();

    let mut handles = Vec::new();
    for i in 0..4 {
        let path = path.clone();
        let keyring = Arc::clone(&keyring);
        handles.push(std::thread::spawn(move || {
            let vault = Vault::new(&path, keyring as Arc<dyn KeyringStore>, Duration::from_secs(0));
            vault
                .add_account(sample_input(&format!("acct-{i}"), "pw", None))
                .unwrap();
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let names: Vec<String> = seed
        .list_accounts()
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    for i in 0..4 {
        assert!(names.contains(&format!("acct-{i}")), "missing acct-{i}: {names:?}");
    }
    assert_eq!(names.len(), 5);
}

#[test]
fn duplicate_names_and_ambiguous_lookup() {
    let keyring = Arc::new(MemoryKeyringStore::new());
    let (_dir, vault) = test_vault(keyring, Duration::from_secs(0));
    vault.add_account(sample_input("dup", "pw", None)).unwrap();
    assert!(matches!(
        vault.add_account(sample_input("DUP", "pw", None)),
        Err(VaultError::InvalidAccount(_))
    ));
    assert!(matches!(
        vault.resolve_record("missing"),
        Err(VaultError::AccountNotFound(_))
    ));
}
