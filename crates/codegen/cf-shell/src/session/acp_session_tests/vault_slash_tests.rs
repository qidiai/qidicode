//! `/vault lock|unlock|status` execution-path tests through SessionActor.
use super::support::*;
use super::*;
use cf_vault::{AccountInput, MemoryKeyringStore, Vault};
use std::sync::Arc;
use std::time::Duration;

#[tokio::test(flavor = "current_thread")]
async fn vault_slash_lock_unlock_status_paths() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _gateway_rx) =
                tokio::sync::mpsc::unbounded_channel::<cf_acp_lib::AcpClientMessage>();
            let (persistence_tx, _persistence_rx) =
                tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
            let mut actor = create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await;
            let dir = tempfile::tempdir().unwrap();
            let keyring = Arc::new(MemoryKeyringStore::new());
            let mut vault = Vault::new(dir.path(), keyring, Duration::from_secs(0));
            vault.set_audit_enabled(false);
            vault
                .add_account(AccountInput {
                    name: "demo".to_string(),
                    username: "alice".to_string(),
                    password: "pw".to_string(),
                    ..Default::default()
                })
                .unwrap();
            let vault = Arc::new(vault);
            actor.tool_context.vault = Some(vault.clone());
            let actor = Arc::new(actor);

            let _ = actor
                .execute_builtin_slash_command(BuiltinAction::VaultLock)
                .await;
            assert!(vault.is_locked(), "/vault lock must latch the vault");
            assert!(
                matches!(vault.list_accounts(), Err(cf_vault::VaultError::Locked)),
                "locked vault must reject account access"
            );

            let _ = actor
                .execute_builtin_slash_command(BuiltinAction::VaultUnlock)
                .await;
            assert!(!vault.is_locked(), "/vault unlock must clear the latch");
            assert_eq!(
                vault.list_accounts().unwrap().len(),
                1,
                "unlocked vault must list accounts"
            );

            let _ = actor
                .execute_builtin_slash_command(BuiltinAction::VaultStatus)
                .await;
            assert!(!vault.is_locked(), "/vault status must not change lock state");
        })
        .await;
}
