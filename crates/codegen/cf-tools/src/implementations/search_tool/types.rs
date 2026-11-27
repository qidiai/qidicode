//! Types for the `search_tool`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Input for the `search_tool` tool.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct SearchToolInput {
    /// Keywords for tool names, servers, and descriptions
    /// (e.g. "linear create issue", "slack read thread history").
    pub query: String,
    /// Maximum results to return (default 5).
    #[serde(default = "default_limit")]
    pub limit: Option<u8>,
}

fn default_limit() -> Option<u8> {
    Some(5)
}
