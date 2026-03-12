//! stdio MCP server exposing Temper Code Mode tools.

use std::path::PathBuf;

mod convert;
pub mod graph_tools;
mod protocol;
mod runtime;

pub mod repl;
pub use graph_tools::GraphContext;
pub use runtime::run_stdio_server;

#[cfg(test)]
use protocol::dispatch_json_value;
use runtime::RuntimeContext;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MCP_SERVER_NAME: &str = "temper-mcp";

/// Runtime config for the stdio MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpConfig {
    /// Port where a local Temper server is running.
    /// Mutually exclusive with `temper_url`.
    pub temper_port: Option<u16>,
    /// Full URL of a remote Temper server (e.g. `https://api.temper.build`).
    /// Mutually exclusive with `temper_port`.
    pub temper_url: Option<String>,
    /// Agent instance ID (`X-Temper-Principal-Id`). Auto-derived from
    /// hostname + `CLAUDE_SESSION_ID` when not explicitly set.
    pub agent_id: Option<String>,
    /// Agent software classification (`X-Temper-Agent-Type`), e.g. `claude-code`.
    pub agent_type: Option<String>,
    /// Session ID (`X-Session-Id`). Auto-derived from `CLAUDE_SESSION_ID`.
    pub session_id: Option<String>,
    /// Bearer token for API authentication (`TEMPER_API_KEY`).
    /// When set, all requests include `Authorization: Bearer <key>`.
    pub api_key: Option<String>,
    pub temper_port: u16,
    pub apps: Vec<AppConfig>,
    /// Enable Newton graph tools (graph_query, load_node, write_node, etc.).
    /// Creates a fresh in-memory `GraphContext` on startup.
    pub enable_graph: bool,
    /// Optional data directory for persistent graph storage (e.g. `.temper/`).
    /// When set, the event log is persisted as JSONL and replayed on startup.
    pub data_dir: Option<PathBuf>,
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graph_tools_tests.rs"]
mod graph_tools_tests;
