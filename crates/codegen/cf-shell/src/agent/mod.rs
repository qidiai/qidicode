pub mod activity;
pub mod app;
pub mod auth_method;
pub mod chat_modes;
pub mod client_capabilities;
pub mod config;
pub mod config_model_override_parse;
pub mod device_store;
mod ext_parsers;
pub mod feedback_client;
pub mod folder_trust;
pub(crate) mod handlers;
pub mod init;
pub mod models;
pub mod mvp_agent;
pub mod pairing_store;
pub(crate) mod proxy;
pub mod relay;
pub(crate) mod restore_code;
pub mod roster;
pub mod server;
pub mod server_backpressure;
pub mod server_security;
pub mod session_config;
pub(crate) mod session_metrics;
pub mod session_registry_client;
pub(crate) mod subagent;
pub(crate) mod subscription_check;
pub mod unattended;
pub(crate) mod update_chunk_merge;
pub mod ws_adapter;

pub use device_store::{
    DEVICE_STORE_FILE, DeviceRecord, DeviceStore, DeviceStoreError, RevokeOutcome, TokenMatch,
    default_device_store_path, hash_token,
};
pub use mvp_agent::MvpAgent;
pub use pairing_store::{
    CODE_LEN, CODE_PREFIX, DEFAULT_TTL_SECS, PAIRING_STORE_FILE, PairAttemptLimiter, PairError,
    PairingRecord, PairingStore, PairingStoreError, RedeemedPairing, default_pairing_store_path,
    hash_code, is_well_formed_code,
};
pub use relay::{RelayConfig, RelayHandle, spawn_relay_connection};
pub use server::{ServerConfig, run_agent_server};
pub use server_backpressure::{
    BackpressurePolicy, DEFAULT_CHANNEL_CAPACITY, DEFAULT_PONG_TIMEOUT, DEFAULT_PONG_TIMEOUT_SECS,
    DEFAULT_WRITE_TIMEOUT, DEFAULT_WRITE_TIMEOUT_SECS, PongWatchdog,
};
pub use server_security::validate_secret;
pub use server_security::{
    AuthDecision, AuthGrant, AuthRateLimiter, OriginPolicy, SecretError, authorize,
    candidate_token, constant_time_eq,
};
pub use ws_adapter::{LeaderAttachment, run_ws_adapter};

#[cfg(test)]
mod storage_client_tests;
