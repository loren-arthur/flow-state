# Component 08: Tree-sitter Query Engine

## Component Overview

Structural syntax queries against source files using tree-sitter. Used by extraction agents for targeted code queries and by the grounding engine for field existence, endpoint existence, and state reachability checks. Also serves as LSP fallback for definition and reference lookups.

## Dependencies

- **External**: `tree-sitter` library + language grammars for Go, Python, Rust, TypeScript/JavaScript

## Implementation Scope

### Core Operations

```
tree_sitter_query(file: string, query: string, language?: string)
  → [{ start_line: int, end_line: int, captures: { name: string, text: string }[] }]

  Execute a tree-sitter S-expression query against a source file.
  Language auto-detected from file extension if not provided.
  Returns all matches with line ranges and named captures.
```

### Grounding-Specific Queries

Pre-built queries for grounding operations (wraps `tree_sitter_query`):

```
find_field_declaration(file: string, field_name: string, type_name?: string)
  → { file, line, type_context } | null
  Searches struct/class field declarations.
  Patterns: struct fields (Go/Rust), class attributes (Python), interface properties (TS).

find_endpoint(file: string, route_pattern: string, framework?: string)
  → { file, line, method, path } | null
  Searches router registrations.
  Framework patterns: Express (app.get/post), FastAPI (@router.get), Gin (r.GET), Axum (get()), etc.

find_state_value(file: string, state_value: string)
  → [{ file, line, context }]
  Searches for an enum/const value being assigned or matched.
  Context = surrounding code snippet (for reachability check).

check_state_reachability(file: string, state_value: string)
  → { reachable: bool, at_line?: int }
  Whether a code path reaches the given state value.
  Implementation: find_state_value + check that it's not dead code (not guarded by always-false condition).
```

### LSP Fallback Queries

```
tree_sitter_definition_fallback(file: string, symbol: string)
  → { file: string, line: int } | null
  Name-based search for function/method definitions.
  Less precise than LSP — may return false positives in large files.
  Tagged { via_fallback: true } in results.

tree_sitter_references_fallback(file: string, symbol: string)
  → [{ file: string, line: int }]
  Name-based search for symbol usage across the service's files.
```

### Language Support

Auto-detect language from file extension:
```
.go  → Go grammar
.py  → Python grammar
.rs  → Rust grammar
.ts, .tsx, .js, .jsx → TypeScript grammar
```

Unsupported extension → returns empty results with a warning (not an error).

### File Scope

For queries that need to search across multiple files (e.g., `tree_sitter_references_fallback`), the engine accepts an optional `search_root: string` to scope the search directory. Default: same directory as the file.

## Validation Requirements

Tests 1–4 use committed fixture files. Tests 3–4 use `../../temper/crates/temper-evolution/src/records.rs`.
Exact line numbers in `test-fixtures/README.md`.

**MUST execute these exact validation steps:**

1. **Struct field detection (Rust)**: Run `find_field_declaration("../../temper/crates/temper-evolution/src/records.rs", "status", "RecordHeader")` → `{line: 56, type_context: "RecordHeader"}`. (Line 56: `pub status: RecordStatus,` in the `RecordHeader` struct).

2. **Enum variant detection (Rust)**: Run `find_field_declaration("src/records.rs", "Open", "RecordStatus")` → `{line: 63, type_context: "RecordStatus"}`.

3. **Endpoint detection (Express)**: Create a fixture file `test-fixtures/express-routes.js` containing `app.post('/temper/specs/load', handleLoad)`. `find_endpoint("test-fixtures/express-routes.js", "/temper/specs/load")` → `{method: "POST", path: "/temper/specs/load"}`.

4. **State reachability — present**: `check_state_reachability("src/records.rs", "RecordStatus::Open")` → `{reachable: true, at_line: 63}`. (The variant is declared and used.)

5. **State reachability — heuristic for guarded code**: NOTE: tree-sitter cannot do full dataflow analysis. The implementation must document its reachability heuristic (e.g., "a value is considered reachable if it appears in a non-`cfg(test)` context outside of `if false` literal"). Create a fixture Rust file with `RecordStatus::Phantom` appearing only inside `#[cfg(test)]`. `check_state_reachability(fixture, "RecordStatus::Phantom")` → `{reachable: false}` because it is test-only. This is the documented boundary of the heuristic.

6. **Unknown extension**: Run `tree_sitter_query("specs/model.csdl.xml", "any query")` → returns `[]` with a logged warning `"unsupported extension: .xml"`. No panic, no error thrown.

7. **Raw query passthrough (Rust)**: `tree_sitter_query("src/records.rs", "(enum_item name: (type_identifier) @name)")` → returns matches including `RecordType` at line 16 and `RecordStatus` at line 61.

8. **Python struct detection**: Create a fixture `test-fixtures/records.py` containing `class RecordHeader: status: str`. `find_field_declaration("test-fixtures/records.py", "status", "RecordHeader")` → `{line: 2, type_context: "RecordHeader"}`.

## Integration Points

**Exposes:**
```
TreeSitter.tree_sitter_query(file: string, query: string) → Match[]
TreeSitter.find_field_declaration(file: string, field_name: string, type_name?: string) → FieldDecl | null
TreeSitter.find_endpoint(file: string, route_pattern: string, framework?: string) → Endpoint | null
TreeSitter.check_state_reachability(file: string, state_value: string) → ReachabilityResult
TreeSitter.tree_sitter_definition_fallback(file: string, symbol: string) → DefResult | null
TreeSitter.tree_sitter_references_fallback(file: string, symbol: string) → RefResult[]
```

**Consumed by:**
- Component 07 (LSP Client) — fallback operations
- Component 09 (Service Extraction Agent) — agent tool
- Component 11 (Grounding Engine) — field, endpoint, state reachability verification
