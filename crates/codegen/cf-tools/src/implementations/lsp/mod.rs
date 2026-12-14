pub mod client;
pub mod config;
pub mod dispatch;
pub mod format;
pub mod manager;
pub mod restart;
mod types;

#[cfg(test)]
mod tests;

pub use dispatch::LspBackendAdapter;
pub use manager::{DiagnosticsSummary, LspManager, drain_lsp_diagnostics};
pub use restart::restart_monitor;
pub use types::{
    CallDirection, DiagnosticEntry, DiagnosticSeverityLevel, FileDiagnosticEntry, LspBackend,
    LspConfig, LspOperation, LspToolInput, LspToolResult,
};

// ── Shared types used across submodules ─────────────────────────────────

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_lsp::lsp_types::{
    Diagnostic, Position, TextDocumentIdentifier, TextDocumentPositionParams, Url,
};

#[derive(Debug, thiserror::Error)]
pub enum LspError {
    #[error("failed to spawn LSP server: {0}")]
    SpawnFailed(String),
    #[error("LSP server '{0}' timed out after {1:?}")]
    Timeout(String, std::time::Duration),
    #[error("LSP initialization failed: {0}")]
    InitFailed(String),
    #[error("LSP request failed: {0}")]
    RequestFailed(String),
    #[error("invalid file path")]
    InvalidPath,
}

/// Diagnostics published for a single document.
///
/// `version` is the `textDocument/version` the server reported (many servers
/// omit it). `seq` is a per-URI sequence number taken from a client-level
/// monotonic counter: it increases with every publish for this URI, so a
/// pending marker can tell "the server answered after my edit" apart from
/// "this is an old answer" even when `version` is missing.
#[derive(Debug, Clone, Default)]
pub struct FileDiagnostics {
    pub version: Option<i32>,
    pub seq: u64,
    pub items: Vec<Diagnostic>,
}

pub type DiagnosticsMap = Arc<std::sync::RwLock<HashMap<String, FileDiagnostics>>>;
pub type DiagnosticsNotify = Arc<tokio::sync::Notify>;
pub type LspMainLoop = async_lsp::MainLoop<async_lsp::router::Router<()>>;

pub fn file_uri(path: &Path) -> Result<Url, LspError> {
    Url::from_file_path(path).map_err(|_| LspError::InvalidPath)
}

/// Render a `file://` URI as a platform-native display path.
///
/// A manual `strip_prefix("file://")` leaves a leading slash on Windows
/// (`/G:/x.rs`) and does not percent-decode (`x%20y.rs`); both make the path
/// unusable for follow-up `read_file` calls and break `read_to_string` during
/// restart replay. Falls back to the raw strip for non-`file:` URIs.
pub fn uri_to_display_path(uri: &str) -> String {
    if let Ok(parsed) = Url::parse(uri)
        && let Ok(path) = parsed.to_file_path()
    {
        return path.display().to_string();
    }
    uri.strip_prefix("file://").unwrap_or(uri).to_string()
}

pub fn text_document_position(
    path: &Path,
    line: u32,
    column: u32,
) -> Result<TextDocumentPositionParams, LspError> {
    Ok(TextDocumentPositionParams {
        text_document: TextDocumentIdentifier {
            uri: file_uri(path)?,
        },
        position: Position {
            line,
            character: column,
        },
    })
}
