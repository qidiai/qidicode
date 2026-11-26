#![allow(
    unused_imports,
    unused_variables,
    unused_mut,
    unreachable_code,
    dead_code
)]
//! Local data collection: per-turn event tracking, upload queueing, and
//! S3-compatible blob storage.
pub(crate) mod circuit_breaker_observer;
/// Wrap a raw client with [`cf_auth::AuthRetryMiddleware`] for automatic 401 retry.
pub fn with_auth_retry(
    client: reqwest::Client,
    credentials: std::sync::Arc<dyn cf_auth::AuthCredentialProvider>,
) -> reqwest_middleware::ClientWithMiddleware {
    reqwest_middleware::ClientBuilder::new(client)
        .with(cf_auth::AuthRetryMiddleware::new(credentials, 1))
        .build()
}
pub mod events;
pub mod gcs;
pub mod queue;
pub mod s3;
pub mod storage_client;
pub mod trace_context;
pub mod upload_config;
pub mod workspace_classifier;
pub use upload_config::*;
/// Compute SHA256 hash of content as a hex string.
pub fn sha256_hex(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(content);
    format!("{:x}", hasher.finalize())
}
/// Compute SHA256 hash of a file by streaming, without loading entire file into memory.
/// If `max_bytes` is set (> 0), only hash up to that many bytes.
pub fn sha256_hex_from_file(
    path: &std::path::Path,
    max_bytes: Option<u64>,
) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut reader: Box<dyn Read> = if let Some(limit) = max_bytes {
        Box::new(file.take(limit))
    } else {
        Box::new(file)
    };
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let bytes_read = reader.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Incremental SHA-256 hasher.
///
/// Lightweight wrapper over [`sha2::Sha256`] for hashing a stream of bytes as
/// they arrive (e.g. capturing terminal output chunk-by-chunk) without
/// buffering the whole stream. [`Self::clone`]-able so callers can snapshot
/// the running hash without consuming the hasher — e.g. to precompute a
/// "hash so far" while the stream continues.
#[derive(Clone)]
pub struct StreamingSha256 {
    hasher: sha2::Sha256,
}

impl Default for StreamingSha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingSha256 {
    pub fn new() -> Self {
        use sha2::Digest;
        Self {
            hasher: sha2::Sha256::new(),
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        use sha2::Digest;
        self.hasher.update(bytes);
    }

    /// Consume the hasher and return the lowercase hex digest.
    pub fn finalize(self) -> String {
        use sha2::Digest;
        format!("{:x}", self.hasher.finalize())
    }
}

#[cfg(test)]
mod streaming_sha256_tests {
    use super::*;

    #[test]
    fn streaming_sha256_empty_stream() {
        let h = StreamingSha256::new().finalize();
        // sha256("") = e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
        assert_eq!(
            h,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(h, sha256_hex(b""));
    }

    #[test]
    fn streaming_sha256_known_vector() {
        // sha256("abc") — FIPS 180-2 test vector.
        let mut h = StreamingSha256::new();
        h.update(b"abc");
        assert_eq!(
            h.finalize(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn streaming_sha256_chunked_matches_one_shot() {
        let data = b"chunk one | chunk two | chunk three | tail".to_vec();
        let mut h = StreamingSha256::new();
        for chunk in data.chunks(7) {
            h.update(chunk);
        }
        assert_eq!(h.finalize(), sha256_hex(&data));
    }

    #[test]
    fn streaming_sha256_clone_snapshot_does_not_consume() {
        let mut h = StreamingSha256::new();
        h.update(b"prefix-");
        let snapshot = h.clone().finalize();
        h.update(b"suffix");
        assert_ne!(snapshot, h.finalize());
        assert_eq!(snapshot, sha256_hex(b"prefix-"));
    }
}
