# Component 07: LSP Client

## Component Overview

Manages Language Server Protocol subprocess instances (one per service, per language) and exposes `lsp_definition` and `lsp_references` as callable operations. Used by the extraction pipeline's agents and grounding engine. Falls back gracefully to tree-sitter if LSP is unavailable.

## Dependencies

- **External**: `gopls` (Go), `pyright` (Python), `rust-analyzer` (Rust), `typescript-language-server` (TypeScript/JavaScript) — must be installed and on PATH
- **Internal**: Component 08 (Tree-sitter Query Engine) — fallback when LSP unavailable

## Implementation Scope

### LSP Server Lifecycle

One LSP server instance per `(service_root_path, language)` pair:

```
LSPServerInstance {
  language:     "go" | "python" | "rust" | "typescript"
  service_path: string          // absolute path to service root
  process:      subprocess
  status:       "starting" | "ready" | "unavailable"
  fallback:     bool            // true when operating in tree-sitter fallback mode
}
```

**Launch sequence:**
1. Detect language from service root (go.mod, pyproject.toml, Cargo.toml, package.json)
2. Check for LSP binary availability (`gopls version`, etc.)
3. Launch LSP subprocess with stdio transport
4. Send `initialize` request; wait for `initialized` notification
5. Mark `status = "ready"`
6. If binary missing or launch fails: mark `status = "unavailable"`, `fallback = true`

**Shutdown:** send `shutdown` + `exit` notifications. Called at end of Phase 3 grounding.

### Language Detection

```
detect_language(service_path: string) → "go" | "python" | "rust" | "typescript" | null

Rules (in priority order):
  go.mod present           → "go"
  Cargo.toml present       → "rust"
  pyproject.toml present   → "python"
  package.json present     → "typescript"
  null if none detected
```

### Core Operations

```
lsp_definition(file: string, symbol: string, line?: int, character?: int)
  → { file: string, line: int, character: int } | null

  Resolves symbol definition location.
  If LSP unavailable: delegates to tree_sitter_definition_fallback(file, symbol).
  Returns null if unresolvable (UNRESOLVABLE grounding result).

lsp_references(file: string, symbol: string, line?: int, character?: int)
  → [{ file: string, line: int, character: int }]

  Finds all call sites for symbol.
  If LSP unavailable: delegates to tree_sitter_references_fallback(file, symbol).
  Returns [] if none found.
```

### Fallback Behavior

When `fallback = true`:
- `lsp_definition` → `tree_sitter_definition_fallback`: searches for symbol definition pattern using tree-sitter queries; less precise (name-based, not scope-aware)
- `lsp_references` → `tree_sitter_references_fallback`: text + structural search for symbol name

Both fallback results are tagged `{ via_fallback: true }` so the Grounding Engine can cap confidence appropriately for nodes extracted without LSP (see no-silent-failures constraint).

### Session Management

The LSP client is initialized once per extraction run (Phase 1) and kept alive through Phase 3. It is not re-created per-agent or per-symbol lookup. Multiple concurrent calls to `lsp_definition` are serialized per server instance (LSP protocol is request/response, not concurrent).

## Validation Requirements

All tests use the committed fixture at `../../temper/crates/temper-evolution/` (Rust, `Cargo.toml` present).
Exact symbol locations are in `test-fixtures/README.md`.

**MUST execute these exact validation steps:**

1. **Language detection**: `detect_language("../../temper/crates/temper-evolution/")` → `"rust"` (Cargo.toml present). `detect_language("../../temper/crates/temper-evolution/")` with a synthetic `go.mod` added → `"go"` (Go takes priority over Rust by convention; document the priority order explicitly).

2. **LSP unavailable fallback**: Override `rust-analyzer` binary path to `/nonexistent/rust-analyzer`. `initialize("../../temper/crates/temper-evolution/")` → `status == "unavailable"`, `fallback == true`. Call `lsp_definition("src/records.rs", "RecordStatus")` → returns a result tagged `{via_fallback: true}`. Result is non-null (tree-sitter fallback found something).

3. **Symbol resolution (exact)**: With real `rust-analyzer` running. `lsp_definition("../../temper/crates/temper-evolution/src/records.rs", "RecordStatus")` → `{file: ".../src/records.rs", line: 61, character: 10}` (line 61, where `RecordStatus` is declared — verify against `test-fixtures/README.md`).

4. **Method resolution**: `lsp_definition(".../src/records.rs", "RecordHeader::new")` → `{file: ".../src/records.rs", line: 285, character: <any>}`.

5. **Unresolvable symbol**: `lsp_definition(".../src/records.rs", "NonExistentSymbol_XYZ_8472")` → returns `null`. No error thrown. Response time < 5s (has timeout, does not hang).

6. **LSP error response (not-found vs. error)**: `lsp_references(".../src/records.rs", "RecordStatus")` → returns a list with at least 3 entries (RecordStatus is referenced in tests + multiple record structs). Each entry has `{file, line, character}`.

7. **Lifecycle**: Initialize, call `lsp_definition` successfully, call `shutdown()`. Subsequent `lsp_definition` call → raises `LSPShutdownError` with message identifying the server was shut down.

8. **Multiple language clients**: Initialize `rust-analyzer` for `temper-evolution` AND (if pyright available) `pyright` for a Python fixture. Both respond independently. `shutdown(rust_instance)` → Python instance still responds. `shutdown_all()` → both are terminated, confirmed via process list.

## Integration Points

**Exposes:**
```
LSPClient.initialize(service_path: string) → LSPServerInstance
LSPClient.lsp_definition(instance: LSPServerInstance, file: string, symbol: string, line?: int) → DefinitionResult | null
LSPClient.lsp_references(instance: LSPServerInstance, file: string, symbol: string, line?: int) → ReferenceResult[]
LSPClient.shutdown(instance: LSPServerInstance) → void
LSPClient.shutdown_all() → void
```

**Consumed by:**
- Component 09 (Service Extraction Agent) — as an agent tool
- Component 11 (Grounding Engine) — symbol existence verification
