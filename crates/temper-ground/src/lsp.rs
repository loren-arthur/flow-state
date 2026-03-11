//! LSP client for symbol resolution via language server subprocesses.
//!
//! Manages rust-analyzer, gopls, pyright, and typescript-language-server instances.
//! Falls back to tree-sitter queries when an LSP binary is unavailable.
//! See Component 07 design doc.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write as IoWrite};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use crate::treesitter::{DefinitionFallback, ReferenceFallback, TreeSitterEngine};

// ── Constants ────────────────────────────────────────────────────

/// Timeout for individual LSP requests.
const LSP_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum number of concurrent LSP server instances.
const MAX_LSP_INSTANCES: usize = 8;

// ── Error types ──────────────────────────────────────────────────

/// Errors from LSP operations.
#[derive(Debug, thiserror::Error)]
pub enum LspError {
    /// LSP binary not found on PATH.
    #[error("LSP binary not found: {0}")]
    BinaryNotFound(String),
    /// LSP server process failed to start.
    #[error("LSP launch failed: {0}")]
    LaunchFailed(String),
    /// LSP request timed out.
    #[error("LSP request timed out after {0:?}")]
    Timeout(Duration),
    /// LSP server was shut down.
    #[error("LSP server was shut down")]
    Shutdown,
    /// JSON-RPC protocol error.
    #[error("JSON-RPC error: {0}")]
    JsonRpc(String),
    /// I/O error communicating with LSP process.
    #[error("LSP I/O error: {0}")]
    Io(String),
    /// Language could not be detected for the service path.
    #[error("could not detect language for: {0}")]
    LanguageDetectionFailed(String),
    /// Too many LSP instances.
    #[error("maximum LSP instances ({0}) exceeded")]
    TooManyInstances(usize),
}

// ── Result types ─────────────────────────────────────────────────

/// Result of a definition lookup.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DefinitionResult {
    /// File path where the symbol is defined.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// 0-based character offset.
    pub character: usize,
    /// Whether this came from tree-sitter fallback.
    pub via_fallback: bool,
}

/// Result of a references lookup.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReferenceResult {
    /// File path.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// 0-based character offset.
    pub character: usize,
    /// Whether this came from tree-sitter fallback.
    pub via_fallback: bool,
}

/// Detected language for a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedLanguage {
    /// Go (go.mod present).
    Go,
    /// Rust (Cargo.toml present).
    Rust,
    /// Python (pyproject.toml present).
    Python,
    /// TypeScript (package.json present).
    TypeScript,
}

impl DetectedLanguage {
    /// LSP binary name for this language.
    pub fn lsp_binary(&self) -> &'static str {
        match self {
            DetectedLanguage::Go => "gopls",
            DetectedLanguage::Rust => "rust-analyzer",
            DetectedLanguage::Python => "pyright-langserver",
            DetectedLanguage::TypeScript => "typescript-language-server",
        }
    }

    /// Language ID string for LSP protocol.
    pub fn language_id(&self) -> &'static str {
        match self {
            DetectedLanguage::Go => "go",
            DetectedLanguage::Rust => "rust",
            DetectedLanguage::Python => "python",
            DetectedLanguage::TypeScript => "typescript",
        }
    }
}

// ── LSP Server Instance ──────────────────────────────────────────

/// Status of an LSP server instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LspStatus {
    /// Server is starting up.
    Starting,
    /// Server is ready to accept requests.
    Ready,
    /// Server is unavailable (binary missing, launch failed).
    Unavailable,
    /// Server has been shut down.
    ShutDown,
}

/// A running (or failed) LSP server instance.
pub struct LspServerInstance {
    /// Detected language.
    pub language: DetectedLanguage,
    /// Absolute path to the service root.
    pub service_path: PathBuf,
    /// Server status.
    pub status: LspStatus,
    /// Whether operating in tree-sitter fallback mode.
    pub fallback: bool,
    /// LSP subprocess (None if fallback or shut down).
    process: Option<Child>,
    /// Next JSON-RPC request ID.
    next_id: AtomicI64,
    /// Custom binary path override (for testing).
    #[allow(dead_code)] // stored for diagnostics/debugging
    binary_override: Option<String>,
}

impl LspServerInstance {
    /// Get the current status.
    pub fn status(&self) -> LspStatus {
        self.status
    }

    /// Whether this instance is in fallback mode.
    pub fn is_fallback(&self) -> bool {
        self.fallback
    }
}

impl Drop for LspServerInstance {
    fn drop(&mut self) {
        if let Some(ref mut child) = self.process {
            let _ = child.kill();
        }
    }
}

// ── LSP Client ───────────────────────────────────────────────────

/// LSP client managing language server subprocess instances.
///
/// Provides `lsp_definition` and `lsp_references` with automatic
/// fallback to tree-sitter when LSP is unavailable.
pub struct LspClient {
    /// Active server instances keyed by service path.
    instances: BTreeMap<String, usize>,
    /// All instances (indexed).
    servers: Vec<LspServerInstance>,
    /// Tree-sitter engine for fallback.
    tree_sitter: TreeSitterEngine,
}

impl LspClient {
    /// Create a new LSP client.
    pub fn new() -> Self {
        Self {
            instances: BTreeMap::new(),
            servers: Vec::new(),
            tree_sitter: TreeSitterEngine::new(),
        }
    }

    /// Detect the primary language of a service from its root directory.
    ///
    /// Priority order: go.mod → Cargo.toml → pyproject.toml → package.json
    pub fn detect_language(service_path: &str) -> Option<DetectedLanguage> {
        let root = Path::new(service_path);
        if root.join("go.mod").exists() {
            Some(DetectedLanguage::Go)
        } else if root.join("Cargo.toml").exists() {
            Some(DetectedLanguage::Rust)
        } else if root.join("pyproject.toml").exists() {
            Some(DetectedLanguage::Python)
        } else if root.join("package.json").exists() {
            Some(DetectedLanguage::TypeScript)
        } else {
            None
        }
    }

    /// Initialize an LSP server for the given service path.
    ///
    /// Detects the language, checks for the LSP binary, and launches the subprocess.
    /// If the binary is missing or launch fails, enters fallback mode.
    ///
    /// # Errors
    ///
    /// Returns `LanguageDetectionFailed` if no language marker is found.
    /// Returns `TooManyInstances` if the instance limit is exceeded.
    pub fn initialize(&mut self, service_path: &str) -> Result<usize, LspError> {
        self.initialize_with_binary(service_path, None)
    }

    /// Initialize with an optional binary path override (for testing).
    pub fn initialize_with_binary(
        &mut self,
        service_path: &str,
        binary_override: Option<String>,
    ) -> Result<usize, LspError> {
        if self.servers.len() >= MAX_LSP_INSTANCES {
            return Err(LspError::TooManyInstances(MAX_LSP_INSTANCES));
        }

        let language = Self::detect_language(service_path)
            .ok_or_else(|| LspError::LanguageDetectionFailed(service_path.to_string()))?;

        let abs_path = std::fs::canonicalize(service_path)
            .map_err(|e| LspError::LaunchFailed(format!("canonicalize: {}", e)))?;

        let binary = binary_override
            .clone()
            .unwrap_or_else(|| language.lsp_binary().to_string());

        // Check if binary exists
        let binary_available = Command::new("which")
            .arg(&binary)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        if !binary_available {
            log::warn!("LSP binary '{}' not found, using tree-sitter fallback", binary);
            let idx = self.servers.len();
            self.servers.push(LspServerInstance {
                language,
                service_path: abs_path.clone(),
                status: LspStatus::Unavailable,
                fallback: true,
                process: None,
                next_id: AtomicI64::new(1),
                binary_override,
            });
            self.instances.insert(service_path.to_string(), idx);
            return Ok(idx);
        }

        // Launch LSP subprocess
        match self.launch_lsp(&binary, &abs_path, language, binary_override.clone()) {
            Ok(instance) => {
                let idx = self.servers.len();
                self.servers.push(instance);
                self.instances.insert(service_path.to_string(), idx);
                Ok(idx)
            }
            Err(e) => {
                log::warn!("LSP launch failed: {}, using fallback", e);
                let idx = self.servers.len();
                self.servers.push(LspServerInstance {
                    language,
                    service_path: abs_path,
                    status: LspStatus::Unavailable,
                    fallback: true,
                    process: None,
                    next_id: AtomicI64::new(1),
                    binary_override,
                });
                self.instances.insert(service_path.to_string(), idx);
                Ok(idx)
            }
        }
    }

    /// Resolve a symbol's definition location.
    ///
    /// Falls back to tree-sitter if the LSP server is unavailable.
    /// Returns `None` if the symbol cannot be resolved.
    ///
    /// # Errors
    ///
    /// Returns `Shutdown` if the server was shut down.
    /// Returns `Timeout` if the request exceeds 5 seconds.
    pub fn lsp_definition(
        &mut self,
        instance_idx: usize,
        file: &str,
        symbol: &str,
        line: Option<usize>,
        character: Option<usize>,
    ) -> Result<Option<DefinitionResult>, LspError> {
        let server = self
            .servers
            .get(instance_idx)
            .ok_or_else(|| LspError::JsonRpc("invalid instance index".to_string()))?;

        if server.status == LspStatus::ShutDown {
            return Err(LspError::Shutdown);
        }

        if server.fallback {
            return self.definition_via_fallback(file, symbol);
        }

        // Try LSP protocol
        let abs_file = resolve_file_path(&server.service_path, file);
        let (req_line, req_char) = match (line, character) {
            (Some(l), Some(c)) => (l.saturating_sub(1), c), // LSP is 0-based
            _ => find_symbol_position(&abs_file, symbol),
        };

        let server = self
            .servers
            .get_mut(instance_idx)
            .ok_or_else(|| LspError::JsonRpc("invalid instance index".to_string()))?;

        let id = server.next_id.fetch_add(1, Ordering::Relaxed);

        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "textDocument/definition",
            "params": {
                "textDocument": {
                    "uri": format!("file://{}", abs_file)
                },
                "position": {
                    "line": req_line,
                    "character": req_char
                }
            }
        });

        match self.send_request(instance_idx, &request) {
            Ok(response) => parse_definition_response(&response),
            Err(_) => {
                // Fallback to tree-sitter on LSP error
                self.definition_via_fallback(file, symbol)
            }
        }
    }

    /// Find all references to a symbol.
    ///
    /// Falls back to tree-sitter if the LSP server is unavailable.
    ///
    /// # Errors
    ///
    /// Returns `Shutdown` if the server was shut down.
    pub fn lsp_references(
        &mut self,
        instance_idx: usize,
        file: &str,
        symbol: &str,
        line: Option<usize>,
        character: Option<usize>,
    ) -> Result<Vec<ReferenceResult>, LspError> {
        let server = self
            .servers
            .get(instance_idx)
            .ok_or_else(|| LspError::JsonRpc("invalid instance index".to_string()))?;

        if server.status == LspStatus::ShutDown {
            return Err(LspError::Shutdown);
        }

        if server.fallback {
            return self.references_via_fallback(file, symbol);
        }

        let abs_file = resolve_file_path(&server.service_path, file);
        let (req_line, req_char) = match (line, character) {
            (Some(l), Some(c)) => (l.saturating_sub(1), c),
            _ => find_symbol_position(&abs_file, symbol),
        };

        let server = self
            .servers
            .get_mut(instance_idx)
            .ok_or_else(|| LspError::JsonRpc("invalid instance index".to_string()))?;

        let id = server.next_id.fetch_add(1, Ordering::Relaxed);

        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "textDocument/references",
            "params": {
                "textDocument": {
                    "uri": format!("file://{}", abs_file)
                },
                "position": {
                    "line": req_line,
                    "character": req_char
                },
                "context": {
                    "includeDeclaration": true
                }
            }
        });

        match self.send_request(instance_idx, &request) {
            Ok(response) => parse_references_response(&response),
            Err(_) => self.references_via_fallback(file, symbol),
        }
    }

    /// Shut down a specific LSP server instance.
    pub fn shutdown(&mut self, instance_idx: usize) {
        if let Some(server) = self.servers.get_mut(instance_idx) {
            if server.status == LspStatus::ShutDown {
                return;
            }
            // Send shutdown request
            if let Some(ref mut child) = server.process {
                let id = server.next_id.fetch_add(1, Ordering::Relaxed);
                let shutdown_req = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "shutdown",
                    "params": null
                });
                let _ = send_jsonrpc_to_process(child, &shutdown_req);
                // Send exit notification
                let exit_req = serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "exit",
                    "params": null
                });
                let _ = send_jsonrpc_to_process(child, &exit_req);
                let _ = child.kill();
            }
            server.status = LspStatus::ShutDown;
            server.process = None;
        }
    }

    /// Shut down all active LSP server instances.
    pub fn shutdown_all(&mut self) {
        let count = self.servers.len();
        for i in 0..count {
            self.shutdown(i);
        }
    }

    /// Get an instance by index.
    pub fn get_instance(&self, idx: usize) -> Option<&LspServerInstance> {
        self.servers.get(idx)
    }
}

// ── Private implementation ───────────────────────────────────────

impl LspClient {
    fn launch_lsp(
        &self,
        binary: &str,
        service_path: &Path,
        language: DetectedLanguage,
        binary_override: Option<String>,
    ) -> Result<LspServerInstance, LspError> {
        let mut cmd = Command::new(binary);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .current_dir(service_path);

        // Language-specific args
        match language {
            DetectedLanguage::Rust => {} // rust-analyzer uses no args for stdio
            DetectedLanguage::Go => {
                cmd.arg("serve");
            }
            DetectedLanguage::Python => {
                cmd.arg("--stdio");
            }
            DetectedLanguage::TypeScript => {
                cmd.arg("--stdio");
            }
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| LspError::LaunchFailed(format!("{}: {}", binary, e)))?;

        // Send initialize request
        let init_request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "rootUri": format!("file://{}", service_path.display()),
                "capabilities": {
                    "textDocument": {
                        "definition": { "dynamicRegistration": false },
                        "references": { "dynamicRegistration": false }
                    }
                }
            }
        });

        send_jsonrpc_to_process(&mut child, &init_request)
            .map_err(|e| LspError::LaunchFailed(format!("init send: {}", e)))?;

        // Wait for initialize response with timeout
        let response = read_jsonrpc_from_process(&mut child, LSP_TIMEOUT)
            .map_err(|e| LspError::LaunchFailed(format!("init response: {}", e)))?;

        // Check for error
        if response.get("error").is_some() {
            return Err(LspError::LaunchFailed(format!(
                "initialize error: {}",
                response["error"]
            )));
        }

        // Send initialized notification
        let initialized = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {}
        });
        send_jsonrpc_to_process(&mut child, &initialized)
            .map_err(|e| LspError::LaunchFailed(format!("initialized send: {}", e)))?;

        // Small delay to let the server process the notification
        std::thread::sleep(Duration::from_millis(100));

        Ok(LspServerInstance {
            language,
            service_path: service_path.to_path_buf(),
            status: LspStatus::Ready,
            fallback: false,
            process: Some(child),
            next_id: AtomicI64::new(1),
            binary_override,
        })
    }

    fn send_request(
        &mut self,
        instance_idx: usize,
        request: &serde_json::Value,
    ) -> Result<serde_json::Value, LspError> {
        let server = self
            .servers
            .get_mut(instance_idx)
            .ok_or_else(|| LspError::JsonRpc("invalid index".to_string()))?;

        let child = server
            .process
            .as_mut()
            .ok_or(LspError::Shutdown)?;

        send_jsonrpc_to_process(child, request)
            .map_err(|e| LspError::Io(e.to_string()))?;

        read_jsonrpc_from_process(child, LSP_TIMEOUT)
    }

    fn definition_via_fallback(
        &self,
        file: &str,
        symbol: &str,
    ) -> Result<Option<DefinitionResult>, LspError> {
        match self.tree_sitter.tree_sitter_definition_fallback(file, symbol) {
            Ok(Some(DefinitionFallback { file, line, via_fallback })) => {
                Ok(Some(DefinitionResult {
                    file,
                    line,
                    character: 0,
                    via_fallback,
                }))
            }
            Ok(None) => Ok(None),
            Err(e) => {
                log::warn!("tree-sitter fallback error: {}", e);
                Ok(None)
            }
        }
    }

    fn references_via_fallback(
        &self,
        file: &str,
        symbol: &str,
    ) -> Result<Vec<ReferenceResult>, LspError> {
        match self
            .tree_sitter
            .tree_sitter_references_fallback(file, symbol, None)
        {
            Ok(refs) => Ok(refs
                .into_iter()
                .map(|ReferenceFallback { file, line, via_fallback }| ReferenceResult {
                    file,
                    line,
                    character: 0,
                    via_fallback,
                })
                .collect()),
            Err(e) => {
                log::warn!("tree-sitter fallback error: {}", e);
                Ok(Vec::new())
            }
        }
    }
}

impl Default for LspClient {
    fn default() -> Self {
        Self::new()
    }
}

// ── JSON-RPC transport ───────────────────────────────────────────

/// Send a JSON-RPC message to an LSP subprocess via stdin.
fn send_jsonrpc_to_process(
    child: &mut Child,
    message: &serde_json::Value,
) -> Result<(), String> {
    let body = serde_json::to_string(message).map_err(|e| e.to_string())?;
    let header = format!("Content-Length: {}\r\n\r\n", body.len());

    let stdin = child
        .stdin
        .as_mut()
        .ok_or_else(|| "stdin not available".to_string())?;

    stdin
        .write_all(header.as_bytes())
        .map_err(|e| e.to_string())?;
    stdin
        .write_all(body.as_bytes())
        .map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;

    Ok(())
}

/// Read a JSON-RPC response from an LSP subprocess via stdout, with timeout.
fn read_jsonrpc_from_process(
    child: &mut Child,
    timeout: Duration,
) -> Result<serde_json::Value, LspError> {
    let stdout = child
        .stdout
        .as_mut()
        .ok_or_else(|| LspError::Io("stdout not available".to_string()))?;

    let mut reader = BufReader::new(stdout);
    let start = std::time::Instant::now();

    loop {
        if start.elapsed() > timeout {
            return Err(LspError::Timeout(timeout));
        }

        // Read Content-Length header
        let mut header_line = String::new();
        match reader.read_line(&mut header_line) {
            Ok(0) => return Err(LspError::Io("EOF from LSP".to_string())),
            Err(e) => return Err(LspError::Io(e.to_string())),
            Ok(_) => {}
        }

        let content_length = if header_line.starts_with("Content-Length:") {
            header_line
                .trim_start_matches("Content-Length:")
                .trim()
                .parse::<usize>()
                .map_err(|e| LspError::JsonRpc(format!("bad content-length: {}", e)))?
        } else {
            // Skip non-header lines (notifications, etc.)
            continue;
        };

        // Read the empty line separator
        let mut separator = String::new();
        let _ = reader.read_line(&mut separator);

        // Read the body
        let mut body = vec![0u8; content_length];
        std::io::Read::read_exact(&mut reader, &mut body)
            .map_err(|e| LspError::Io(e.to_string()))?;

        let response: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| LspError::JsonRpc(format!("invalid JSON: {}", e)))?;

        // Skip notifications (no "id" field) — only return responses
        if response.get("id").is_some() {
            return Ok(response);
        }
        // If it's a notification, loop to read the actual response
    }
}

/// Find the position of a symbol in a file (0-based line, 0-based character).
fn find_symbol_position(file: &str, symbol: &str) -> (usize, usize) {
    // Handle Type::method patterns
    let search_term = if symbol.contains("::") {
        symbol.rsplit("::").next().unwrap_or(symbol)
    } else {
        symbol
    };

    if let Ok(content) = std::fs::read_to_string(file) {
        for (i, line_text) in content.lines().enumerate() {
            if let Some(col) = line_text.find(search_term) {
                // Verify it's a definition-like context
                let trimmed = line_text.trim();
                if trimmed.contains("fn ")
                    || trimmed.contains("struct ")
                    || trimmed.contains("enum ")
                    || trimmed.contains("trait ")
                    || trimmed.contains("type ")
                {
                    return (i, col);
                }
            }
        }
        // Second pass: any occurrence
        for (i, line_text) in content.lines().enumerate() {
            if let Some(col) = line_text.find(search_term) {
                return (i, col);
            }
        }
    }
    (0, 0)
}

/// Resolve a possibly-relative file path against a service root.
fn resolve_file_path(service_path: &Path, file: &str) -> String {
    let file_path = Path::new(file);
    if file_path.is_absolute() {
        file.to_string()
    } else {
        service_path.join(file).to_string_lossy().to_string()
    }
}

/// Parse LSP definition response into our result type.
fn parse_definition_response(
    response: &serde_json::Value,
) -> Result<Option<DefinitionResult>, LspError> {
    let result = match response.get("result") {
        Some(r) if !r.is_null() => r,
        _ => return Ok(None),
    };

    // Result can be Location, Location[], or LocationLink[]
    let location = if result.is_array() {
        result.as_array().and_then(|arr| arr.first())
    } else {
        Some(result)
    };

    let loc = match location {
        Some(l) => l,
        None => return Ok(None),
    };

    // Handle LocationLink (has targetUri/targetRange) vs Location (has uri/range)
    let uri = loc
        .get("targetUri")
        .or_else(|| loc.get("uri"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let range = loc
        .get("targetRange")
        .or_else(|| loc.get("range"))
        .unwrap_or(loc);
    let start = range.get("start").unwrap_or(range);
    let line = start
        .get("line")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let character = start
        .get("character")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;

    let file = uri.strip_prefix("file://").unwrap_or(uri).to_string();

    Ok(Some(DefinitionResult {
        file,
        line: line + 1, // Convert to 1-based
        character,
        via_fallback: false,
    }))
}

/// Parse LSP references response into our result type.
fn parse_references_response(
    response: &serde_json::Value,
) -> Result<Vec<ReferenceResult>, LspError> {
    let result = match response.get("result") {
        Some(r) if r.is_array() => r.as_array().unwrap_or(&Vec::new()).clone(),
        _ => return Ok(Vec::new()),
    };

    let mut refs = Vec::new();
    for loc in &result {
        let uri = loc.get("uri").and_then(|v| v.as_str()).unwrap_or("");
        let range = loc.get("range").unwrap_or(loc);
        let start = range.get("start").unwrap_or(range);
        let line = start
            .get("line")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let character = start
            .get("character")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;

        let file = uri.strip_prefix("file://").unwrap_or(uri).to_string();

        refs.push(ReferenceResult {
            file,
            line: line + 1,
            character,
            via_fallback: false,
        });
    }
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_evolution_root() -> String {
        let manifest = env!("CARGO_MANIFEST_DIR");
        format!("{}/../../crates/temper-evolution", manifest)
    }

    fn fixture_records_rs() -> String {
        format!("{}/src/records.rs", fixture_evolution_root())
    }

    #[test]
    fn test_language_detection_rust() {
        let lang = LspClient::detect_language(&fixture_evolution_root());
        assert_eq!(lang, Some(DetectedLanguage::Rust));
    }

    #[test]
    fn test_language_detection_priority() {
        // Go takes priority over Rust when both markers present
        let dir = std::env::temp_dir().join("temper_ground_lang_detect");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname=\"test\"").expect("write");
        std::fs::write(dir.join("go.mod"), "module test").expect("write");

        let lang = LspClient::detect_language(dir.to_str().unwrap());
        assert_eq!(lang, Some(DetectedLanguage::Go));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_fallback_when_binary_not_found() {
        let mut client = LspClient::new();
        let idx = client
            .initialize_with_binary(
                &fixture_evolution_root(),
                Some("/nonexistent/rust-analyzer".to_string()),
            )
            .expect("should initialize in fallback mode");

        let server = client.get_instance(idx).expect("instance exists");
        assert_eq!(server.status(), LspStatus::Unavailable);
        assert!(server.is_fallback());

        // Definition should work via fallback
        let result = client
            .lsp_definition(idx, &fixture_records_rs(), "RecordStatus", None, None)
            .expect("should not error");
        let def = result.expect("should find via fallback");
        assert!(def.via_fallback);
        assert_eq!(def.line, 61);
    }

    #[test]
    fn test_fallback_references() {
        let mut client = LspClient::new();
        let idx = client
            .initialize_with_binary(
                &fixture_evolution_root(),
                Some("/nonexistent/rust-analyzer".to_string()),
            )
            .expect("should init");

        let refs = client
            .lsp_references(idx, &fixture_records_rs(), "RecordStatus", None, None)
            .expect("should not error");
        assert!(
            refs.len() >= 3,
            "expected >= 3 refs, got {}",
            refs.len()
        );
        assert!(refs.iter().all(|r| r.via_fallback));
    }

    #[test]
    fn test_nonexistent_symbol_returns_none() {
        let mut client = LspClient::new();
        let idx = client
            .initialize_with_binary(
                &fixture_evolution_root(),
                Some("/nonexistent/rust-analyzer".to_string()),
            )
            .expect("should init");

        let result = client
            .lsp_definition(
                idx,
                &fixture_records_rs(),
                "NonExistentSymbol_XYZ_8472",
                None,
                None,
            )
            .expect("should not error");
        assert!(result.is_none());
    }

    #[test]
    fn test_shutdown_then_call_errors() {
        let mut client = LspClient::new();
        let idx = client
            .initialize_with_binary(
                &fixture_evolution_root(),
                Some("/nonexistent/rust-analyzer".to_string()),
            )
            .expect("should init");

        client.shutdown(idx);

        let result = client.lsp_definition(idx, &fixture_records_rs(), "RecordStatus", None, None);
        assert!(matches!(result, Err(LspError::Shutdown)));
    }

    #[test]
    fn test_method_resolution_fallback() {
        let mut client = LspClient::new();
        let idx = client
            .initialize_with_binary(
                &fixture_evolution_root(),
                Some("/nonexistent/rust-analyzer".to_string()),
            )
            .expect("should init");

        let result = client
            .lsp_definition(idx, &fixture_records_rs(), "RecordHeader::new", None, None)
            .expect("should not error");
        let def = result.expect("should find RecordHeader::new");
        assert_eq!(def.line, 285);
        assert!(def.via_fallback);
    }
}
