//! Tree-sitter query engine for structural code analysis.
//!
//! Provides grounding-specific queries (field declarations, endpoints, state reachability)
//! and LSP fallback operations (definition/reference search by name).
//! Serves as the foundation for Component 08 in the Newton extraction pipeline.

use std::collections::BTreeMap;
use std::path::Path;

use tree_sitter::{Language, Parser, Query, QueryCursor};

// ── Error types ──────────────────────────────────────────────────

/// Errors from tree-sitter operations.
#[derive(Debug, thiserror::Error)]
pub enum TreeSitterError {
    /// File could not be read.
    #[error("failed to read file: {0}")]
    FileRead(String),
    /// Language grammar not available for this extension.
    #[error("unsupported extension: {0}")]
    UnsupportedExtension(String),
    /// Tree-sitter parse failure.
    #[error("parse failed for {0}")]
    ParseFailed(String),
    /// Query compilation error.
    #[error("query error: {0}")]
    QueryError(String),
}

// ── Result types ─────────────────────────────────────────────────

/// A single match from a tree-sitter query.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QueryMatch {
    /// 1-based start line of the match.
    pub start_line: usize,
    /// 1-based end line of the match.
    pub end_line: usize,
    /// Named captures: capture_name → captured text.
    pub captures: BTreeMap<String, String>,
}

/// Result of a field declaration search.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FieldDeclaration {
    /// File path where the field was found.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// The enclosing type name (struct/class/interface).
    pub type_context: String,
}

/// Result of an endpoint search.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EndpointMatch {
    /// File path.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// HTTP method (GET, POST, etc.).
    pub method: String,
    /// Route path.
    pub path: String,
}

/// Result of a state reachability check.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReachabilityResult {
    /// Whether the state value is reachable in production code.
    pub reachable: bool,
    /// Line where the value was found (if reachable).
    pub at_line: Option<usize>,
}

/// Definition fallback result.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DefinitionFallback {
    /// File path.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// Always true for fallback results.
    pub via_fallback: bool,
}

/// Reference fallback result.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReferenceFallback {
    /// File path.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// Always true for fallback results.
    pub via_fallback: bool,
}

// ── Engine ───────────────────────────────────────────────────────

/// Tree-sitter based structural code query engine.
///
/// Supports Rust and Go grammars. Unsupported extensions return empty
/// results with a warning (no panic).
pub struct TreeSitterEngine;

impl TreeSitterEngine {
    /// Create a new engine instance.
    pub fn new() -> Self {
        Self
    }

    /// Execute a raw tree-sitter S-expression query against a source file.
    ///
    /// Language is auto-detected from file extension if not provided.
    /// Returns all matches with line ranges and named captures.
    ///
    /// # Errors
    ///
    /// Returns `UnsupportedExtension` for unknown file types,
    /// `FileRead` if the file cannot be read, `ParseFailed` if parsing fails.
    pub fn tree_sitter_query(
        &self,
        file: &str,
        query_str: &str,
        language: Option<&str>,
    ) -> Result<Vec<QueryMatch>, TreeSitterError> {
        let lang = match language {
            Some(l) => language_from_name(l)?,
            None => language_from_extension(file)?,
        };

        let source = read_file(file)?;
        let tree = parse_source(&source, &lang)?;
        let query = Query::new(&lang, query_str)
            .map_err(|e| TreeSitterError::QueryError(e.to_string()))?;

        let mut cursor = QueryCursor::new();
        let matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
        let capture_names = query.capture_names();

        let mut results = Vec::new();
        for m in matches {
            let mut captures = BTreeMap::new();
            for cap in m.captures {
                let name = &capture_names[cap.index as usize];
                let text = cap.node.utf8_text(source.as_bytes()).unwrap_or_default();
                captures.insert(name.to_string(), text.to_string());
            }
            // Use the first capture's node for line range, or root if none
            let node = m.captures.first().map(|c| c.node).unwrap_or(tree.root_node());
            results.push(QueryMatch {
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
                captures,
            });
        }
        Ok(results)
    }

    /// Find a struct/class field declaration by name.
    ///
    /// Optionally scoped to a specific type name.
    pub fn find_field_declaration(
        &self,
        file: &str,
        field_name: &str,
        type_name: Option<&str>,
    ) -> Result<Option<FieldDeclaration>, TreeSitterError> {
        let ext = extension_of(file);
        match ext.as_str() {
            "rs" => self.find_field_declaration_rust(file, field_name, type_name),
            "py" => self.find_field_declaration_python(file, field_name, type_name),
            "go" => self.find_field_declaration_go(file, field_name, type_name),
            other => {
                log::warn!("unsupported extension for field search: .{}", other);
                Ok(None)
            }
        }
    }

    /// Find a router/endpoint registration matching a route pattern.
    ///
    /// Searches for common framework patterns (Express, Axum, Gin, FastAPI).
    pub fn find_endpoint(
        &self,
        file: &str,
        route_pattern: &str,
        _framework: Option<&str>,
    ) -> Result<Option<EndpointMatch>, TreeSitterError> {
        // Use a text-based search for route strings in the file
        let source = read_file(file)?;
        for (i, line_text) in source.lines().enumerate() {
            if line_text.contains(route_pattern) {
                let method = detect_http_method(line_text);
                return Ok(Some(EndpointMatch {
                    file: file.to_string(),
                    line: i + 1,
                    method,
                    path: route_pattern.to_string(),
                }));
            }
        }
        Ok(None)
    }

    /// Check whether a state value is reachable in production code.
    ///
    /// Heuristic: a value is considered reachable if it appears in a
    /// non-`#[cfg(test)]` context AND is not inside a literal `if false { }` block.
    /// This is a structural heuristic, not full dataflow analysis.
    pub fn check_state_reachability(
        &self,
        file: &str,
        state_value: &str,
    ) -> Result<ReachabilityResult, TreeSitterError> {
        let source = read_file(file)?;
        // The bare variant name (after ::)
        let bare_name = state_value.rsplit("::").next().unwrap_or(state_value);

        // Track #[cfg(test)] regions
        let cfg_test_ranges = find_cfg_test_ranges(&source, file)?;

        let mut found_line: Option<usize> = None;

        for (i, line_text) in source.lines().enumerate() {
            let line_num = i + 1; // 1-based
            if !line_text.contains(bare_name) {
                continue;
            }
            // Skip lines inside #[cfg(test)] ranges
            if cfg_test_ranges.iter().any(|(start, end)| line_num >= *start && line_num <= *end) {
                continue;
            }
            // Skip lines inside `if false { }` blocks (simple heuristic)
            if is_inside_if_false(&source, i) {
                continue;
            }
            found_line = Some(line_num);
            break;
        }

        match found_line {
            Some(line) => Ok(ReachabilityResult {
                reachable: true,
                at_line: Some(line),
            }),
            None => Ok(ReachabilityResult {
                reachable: false,
                at_line: None,
            }),
        }
    }

    /// Fallback definition search: find where a symbol is defined by name.
    ///
    /// Less precise than LSP — name-based, not scope-aware.
    /// Results are tagged `via_fallback: true`.
    pub fn tree_sitter_definition_fallback(
        &self,
        file: &str,
        symbol: &str,
    ) -> Result<Option<DefinitionFallback>, TreeSitterError> {
        let ext = extension_of(file);
        if ext != "rs" && ext != "go" && ext != "py" && ext != "ts" && ext != "js" {
            log::warn!("unsupported extension: .{}", ext);
            return Ok(None);
        }

        // Handle `Type::method` patterns
        let (type_part, method_part) = if symbol.contains("::") {
            let parts: Vec<&str> = symbol.splitn(2, "::").collect();
            (Some(parts[0]), Some(parts[1]))
        } else {
            (None, None)
        };

        let source = read_file(file)?;

        // For Rust: look for fn, struct, enum, trait, type, const declarations
        if let (Some(type_name), Some(method_name)) = (type_part, method_part) {
            // Search for `impl TypeName` block containing `fn method_name`
            return find_method_in_impl(&source, file, type_name, method_name);
        }

        // Simple symbol definition search
        for (i, line_text) in source.lines().enumerate() {
            if is_definition_line(line_text, symbol, &ext) {
                return Ok(Some(DefinitionFallback {
                    file: file.to_string(),
                    line: i + 1,
                    via_fallback: true,
                }));
            }
        }
        Ok(None)
    }

    /// Fallback reference search: find all usages of a symbol by name.
    ///
    /// Results are tagged `via_fallback: true`.
    pub fn tree_sitter_references_fallback(
        &self,
        file: &str,
        symbol: &str,
        search_root: Option<&str>,
    ) -> Result<Vec<ReferenceFallback>, TreeSitterError> {
        let root = search_root.unwrap_or_else(|| {
            Path::new(file).parent().map(|p| p.to_str().unwrap_or(".")).unwrap_or(".")
        });

        let mut results = Vec::new();
        let files = collect_source_files(root);

        for source_file in &files {
            let content = match std::fs::read_to_string(source_file) {
                Ok(c) => c,
                Err(_) => continue,
            };
            for (i, line_text) in content.lines().enumerate() {
                if line_text.contains(symbol) {
                    results.push(ReferenceFallback {
                        file: source_file.clone(),
                        line: i + 1,
                        via_fallback: true,
                    });
                }
            }
        }
        Ok(results)
    }
}

impl Default for TreeSitterEngine {
    fn default() -> Self {
        Self::new()
    }
}

// ── Rust-specific field search ───────────────────────────────────

impl TreeSitterEngine {
    fn find_field_declaration_rust(
        &self,
        file: &str,
        field_name: &str,
        type_name: Option<&str>,
    ) -> Result<Option<FieldDeclaration>, TreeSitterError> {
        let source = read_file(file)?;
        let lang = tree_sitter_rust::LANGUAGE.into();
        let tree = parse_source(&source, &lang)?;

        // For enum variants, search differently
        if let Some(tn) = type_name {
            // First try: is field_name an enum variant?
            if let Some(result) = find_enum_variant(&source, &tree, file, field_name, tn)? {
                return Ok(Some(result));
            }
        }

        // Search struct fields
        let query_str = "(field_declaration name: (field_identifier) @field_name) @field";
        let query = Query::new(&lang, query_str)
            .map_err(|e| TreeSitterError::QueryError(e.to_string()))?;

        let mut cursor = QueryCursor::new();
        let matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
        let capture_names = query.capture_names();

        for m in matches {
            let mut found_name = "";
            let mut field_line = 0;
            for cap in m.captures {
                let cname = &capture_names[cap.index as usize];
                if *cname == "field_name" {
                    found_name = cap.node.utf8_text(source.as_bytes()).unwrap_or_default();
                    field_line = cap.node.start_position().row + 1;
                }
            }
            if found_name == field_name {
                // Check type context if specified
                if let Some(tn) = type_name {
                    let context = find_enclosing_type(&source, &tree, field_line);
                    if let Some(ctx) = &context {
                        if ctx != tn {
                            continue;
                        }
                    }
                }
                let context = find_enclosing_type(&source, &tree, field_line)
                    .unwrap_or_default();
                return Ok(Some(FieldDeclaration {
                    file: file.to_string(),
                    line: field_line,
                    type_context: context,
                }));
            }
        }
        Ok(None)
    }

    fn find_field_declaration_python(
        &self,
        file: &str,
        field_name: &str,
        type_name: Option<&str>,
    ) -> Result<Option<FieldDeclaration>, TreeSitterError> {
        // Python: search for `field_name: type` inside class body
        let source = read_file(file)?;
        let mut current_class = String::new();

        for (i, line_text) in source.lines().enumerate() {
            let trimmed = line_text.trim();
            if trimmed.starts_with("class ") {
                current_class = trimmed
                    .trim_start_matches("class ")
                    .split([':', '('])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
            // Match `field_name: type` or `field_name = value`
            if trimmed.starts_with(field_name)
                && (trimmed[field_name.len()..].starts_with(':')
                    || trimmed[field_name.len()..].starts_with(" ="))
            {
                if let Some(tn) = type_name {
                    if current_class != tn {
                        continue;
                    }
                }
                return Ok(Some(FieldDeclaration {
                    file: file.to_string(),
                    line: i + 1,
                    type_context: current_class,
                }));
            }
        }
        Ok(None)
    }

    fn find_field_declaration_go(
        &self,
        file: &str,
        field_name: &str,
        type_name: Option<&str>,
    ) -> Result<Option<FieldDeclaration>, TreeSitterError> {
        let source = read_file(file)?;
        let lang: Language = tree_sitter_go::LANGUAGE.into();
        let tree = parse_source(&source, &lang)?;

        let query_str = "(field_declaration name: (field_identifier) @field_name) @field";
        let query = Query::new(&lang, query_str)
            .map_err(|e| TreeSitterError::QueryError(e.to_string()))?;

        let mut cursor = QueryCursor::new();
        let matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
        let capture_names = query.capture_names();

        for m in matches {
            for cap in m.captures {
                let cname = &capture_names[cap.index as usize];
                if *cname == "field_name" {
                    let found_name = cap.node.utf8_text(source.as_bytes()).unwrap_or_default();
                    if found_name == field_name {
                        let line = cap.node.start_position().row + 1;
                        let context = type_name.unwrap_or("").to_string();
                        return Ok(Some(FieldDeclaration {
                            file: file.to_string(),
                            line,
                            type_context: context,
                        }));
                    }
                }
            }
        }
        Ok(None)
    }
}

// ── Helper functions ─────────────────────────────────────────────

/// Read a file to string with a clear error.
fn read_file(file: &str) -> Result<String, TreeSitterError> {
    std::fs::read_to_string(file)
        .map_err(|e| TreeSitterError::FileRead(format!("{}: {}", file, e)))
}

/// Get file extension (lowercase, no dot).
fn extension_of(file: &str) -> String {
    Path::new(file)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
}

/// Map file extension to tree-sitter language.
fn language_from_extension(file: &str) -> Result<Language, TreeSitterError> {
    let ext = extension_of(file);
    language_from_name(&ext)
}

/// Map language name to tree-sitter Language.
fn language_from_name(name: &str) -> Result<Language, TreeSitterError> {
    match name {
        "rs" | "rust" => Ok(tree_sitter_rust::LANGUAGE.into()),
        "go" => Ok(tree_sitter_go::LANGUAGE.into()),
        other => Err(TreeSitterError::UnsupportedExtension(format!(".{}", other))),
    }
}

/// Parse source code into a tree-sitter Tree.
fn parse_source(source: &str, lang: &Language) -> Result<tree_sitter::Tree, TreeSitterError> {
    let mut parser = Parser::new();
    parser.set_language(lang).map_err(|e| TreeSitterError::ParseFailed(e.to_string()))?;
    parser
        .parse(source, None)
        .ok_or_else(|| TreeSitterError::ParseFailed("tree-sitter returned None".to_string()))
}

/// Detect HTTP method from a line of code.
fn detect_http_method(line: &str) -> String {
    let lower = line.to_lowercase();
    if lower.contains(".post(") || lower.contains(".post '") || lower.contains("@post") {
        "POST".to_string()
    } else if lower.contains(".put(") || lower.contains("@put") {
        "PUT".to_string()
    } else if lower.contains(".delete(") || lower.contains("@delete") {
        "DELETE".to_string()
    } else if lower.contains(".patch(") {
        "PATCH".to_string()
    } else {
        "GET".to_string()
    }
}

/// Find #[cfg(test)] module ranges (start_line, end_line) — 1-based.
fn find_cfg_test_ranges(
    source: &str,
    file: &str,
) -> Result<Vec<(usize, usize)>, TreeSitterError> {
    let ext = extension_of(file);
    if ext != "rs" {
        return Ok(Vec::new());
    }

    let mut ranges = Vec::new();
    let lines: Vec<&str> = source.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed == "#[cfg(test)]" {
            // The next non-empty line should be a `mod tests {` or similar
            let start = i + 1; // 0-based
            // Find the matching closing brace
            if let Some(end) = find_block_end(source, start) {
                ranges.push((start + 1, end + 1)); // convert to 1-based
            }
        }
        i += 1;
    }
    Ok(ranges)
}

/// Find the end line (0-based) of a block starting near `start_line` (0-based).
fn find_block_end(source: &str, start_line: usize) -> Option<usize> {
    let lines: Vec<&str> = source.lines().collect();
    let mut brace_depth = 0;
    let mut found_open = false;

    for i in start_line..lines.len() {
        for ch in lines[i].chars() {
            if ch == '{' {
                brace_depth += 1;
                found_open = true;
            } else if ch == '}' {
                brace_depth -= 1;
                if found_open && brace_depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// Simple heuristic: check if line index is inside an `if false { }` block.
fn is_inside_if_false(source: &str, line_idx: usize) -> bool {
    let lines: Vec<&str> = source.lines().collect();
    // Look backward for `if false {` pattern
    for i in (0..=line_idx).rev() {
        let trimmed = lines[i].trim();
        if trimmed.contains("if false") && trimmed.contains('{') {
            // Check if we're still inside this block
            let mut depth = 0;
            for j in i..=line_idx {
                for ch in lines[j].chars() {
                    if ch == '{' {
                        depth += 1;
                    } else if ch == '}' {
                        depth -= 1;
                    }
                }
            }
            if depth > 0 {
                return true;
            }
        }
    }
    false
}

/// Find the enclosing struct/enum name for a given line.
fn find_enclosing_type(
    source: &str,
    _tree: &tree_sitter::Tree,
    target_line: usize,
) -> Option<String> {
    let lines: Vec<&str> = source.lines().collect();
    // Walk backward from target_line looking for `struct Name` or `enum Name`
    for i in (0..target_line).rev() {
        let trimmed = lines[i].trim();
        if let Some(name) = extract_type_name(trimmed) {
            return Some(name);
        }
    }
    None
}

/// Extract type name from a `pub struct Foo` / `pub enum Foo` / `struct Foo` line.
fn extract_type_name(line: &str) -> Option<String> {
    let line = line.trim();
    for prefix in &["pub struct ", "struct ", "pub enum ", "enum ", "pub(crate) struct ", "pub(crate) enum "] {
        if line.starts_with(prefix) {
            let rest = &line[prefix.len()..];
            let name = rest.split([' ', '{', '(', '<']).next().unwrap_or("").trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// Find an enum variant inside a specific enum.
fn find_enum_variant(
    source: &str,
    _tree: &tree_sitter::Tree,
    file: &str,
    variant_name: &str,
    enum_name: &str,
) -> Result<Option<FieldDeclaration>, TreeSitterError> {
    let lines: Vec<&str> = source.lines().collect();
    let mut in_target_enum = false;
    let mut brace_depth = 0;

    for (i, line_text) in lines.iter().enumerate() {
        let trimmed = line_text.trim();

        // Check if this is the start of our target enum
        if !in_target_enum {
            if let Some(name) = extract_type_name(trimmed) {
                if name == enum_name && trimmed.contains("enum") {
                    in_target_enum = true;
                    brace_depth = 0;
                }
            }
        }

        if in_target_enum {
            for ch in trimmed.chars() {
                if ch == '{' {
                    brace_depth += 1;
                } else if ch == '}' {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        in_target_enum = false;
                    }
                }
            }
            // Check if this line contains the variant
            if trimmed.starts_with(variant_name)
                || trimmed.starts_with(&format!("/// "))
                    && false // skip doc comment lines
            {
                // More precise: check that the trimmed line starts with the variant name
                // followed by a comma, paren, brace, or nothing
                let after = &trimmed[variant_name.len()..];
                if trimmed.starts_with(variant_name)
                    && (after.is_empty()
                        || after.starts_with(',')
                        || after.starts_with('(')
                        || after.starts_with('{')
                        || after.starts_with(' '))
                {
                    return Ok(Some(FieldDeclaration {
                        file: file.to_string(),
                        line: i + 1,
                        type_context: enum_name.to_string(),
                    }));
                }
            }
        }
    }
    Ok(None)
}

/// Check if a line is a definition of the given symbol.
fn is_definition_line(line: &str, symbol: &str, ext: &str) -> bool {
    let trimmed = line.trim();
    match ext {
        "rs" => {
            // fn symbol(, struct Symbol, enum Symbol, trait Symbol, type Symbol, const Symbol
            for keyword in &["fn ", "struct ", "enum ", "trait ", "type ", "const "] {
                let pattern = format!("{}{}", keyword, symbol);
                if trimmed.contains(&pattern) {
                    // Make sure it's a word boundary (followed by non-alphanumeric)
                    if let Some(pos) = trimmed.find(&pattern) {
                        let after_pos = pos + pattern.len();
                        if after_pos >= trimmed.len()
                            || !trimmed.as_bytes()[after_pos].is_ascii_alphanumeric()
                        {
                            return true;
                        }
                    }
                }
            }
            false
        }
        "go" => {
            trimmed.starts_with("func ") && trimmed.contains(symbol)
                || trimmed.starts_with("type ") && trimmed.contains(symbol)
        }
        "py" => {
            (trimmed.starts_with("def ") || trimmed.starts_with("class "))
                && trimmed.contains(symbol)
        }
        "ts" | "js" => {
            (trimmed.contains("function ") || trimmed.contains("class ") || trimmed.contains("const "))
                && trimmed.contains(symbol)
        }
        _ => false,
    }
}

/// Find a method inside an `impl TypeName` block.
fn find_method_in_impl(
    source: &str,
    file: &str,
    type_name: &str,
    method_name: &str,
) -> Result<Option<DefinitionFallback>, TreeSitterError> {
    let lines: Vec<&str> = source.lines().collect();
    let impl_pattern = format!("impl {}", type_name);
    let fn_pattern = format!("fn {}", method_name);

    let mut in_impl = false;
    let mut brace_depth: i32 = 0;

    for (i, line_text) in lines.iter().enumerate() {
        let trimmed = line_text.trim();

        if !in_impl {
            if trimmed.contains(&impl_pattern) {
                in_impl = true;
                brace_depth = 0;
            }
            continue;
        }

        for ch in trimmed.chars() {
            if ch == '{' {
                brace_depth += 1;
            } else if ch == '}' {
                brace_depth -= 1;
                if brace_depth == 0 {
                    in_impl = false;
                }
            }
        }

        if in_impl && trimmed.contains(&fn_pattern) {
            // Verify word boundary after fn name
            if let Some(pos) = trimmed.find(&fn_pattern) {
                let after = pos + fn_pattern.len();
                if after >= trimmed.len()
                    || !trimmed.as_bytes()[after].is_ascii_alphanumeric()
                {
                    return Ok(Some(DefinitionFallback {
                        file: file.to_string(),
                        line: i + 1,
                        via_fallback: true,
                    }));
                }
            }
        }
    }
    Ok(None)
}

/// Collect all source files under a directory.
fn collect_source_files(root: &str) -> Vec<String> {
    let mut files = Vec::new();
    collect_files_recursive(Path::new(root), &mut files);
    files.sort(); // deterministic order
    files
}

/// Recursively collect source files (.rs, .go, .py, .ts, .js).
fn collect_files_recursive(dir: &Path, files: &mut Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if path.is_dir() {
            // Skip hidden directories and target
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            collect_files_recursive(&path, files);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if matches!(ext, "rs" | "go" | "py" | "ts" | "js") {
                if let Some(p) = path.to_str() {
                    files.push(p.to_string());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: path to the temper-evolution fixture.
    fn fixture_records_rs() -> String {
        let manifest = env!("CARGO_MANIFEST_DIR");
        format!("{}/../../crates/temper-evolution/src/records.rs", manifest)
    }

    #[test]
    fn test_find_field_declaration_status_in_record_header() {
        let engine = TreeSitterEngine::new();
        let result = engine
            .find_field_declaration(&fixture_records_rs(), "status", Some("RecordHeader"))
            .expect("should not error");
        let decl = result.expect("should find 'status' field");
        assert_eq!(decl.line, 56);
        assert_eq!(decl.type_context, "RecordHeader");
    }

    #[test]
    fn test_find_enum_variant_open_in_record_status() {
        let engine = TreeSitterEngine::new();
        let result = engine
            .find_field_declaration(&fixture_records_rs(), "Open", Some("RecordStatus"))
            .expect("should not error");
        let decl = result.expect("should find 'Open' variant");
        assert_eq!(decl.line, 63);
        assert_eq!(decl.type_context, "RecordStatus");
    }

    #[test]
    fn test_state_reachability_open() {
        let engine = TreeSitterEngine::new();
        let result = engine
            .check_state_reachability(&fixture_records_rs(), "RecordStatus::Open")
            .expect("should not error");
        assert!(result.reachable);
        assert_eq!(result.at_line, Some(63));
    }

    #[test]
    fn test_state_reachability_cfg_test_only() {
        // Create a temp file with a variant only inside #[cfg(test)]
        let dir = std::env::temp_dir().join("temper_ground_test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("reachability_test.rs");
        std::fs::write(
            &file,
            r#"
pub enum RecordStatus {
    Open,
    Resolved,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn uses_phantom() {
        let _ = RecordStatus::Phantom;
    }
}
"#,
        )
        .expect("write fixture");

        let engine = TreeSitterEngine::new();
        let result = engine
            .check_state_reachability(file.to_str().unwrap(), "RecordStatus::Phantom")
            .expect("should not error");
        assert!(!result.reachable, "Phantom should not be reachable (test-only)");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_unsupported_extension_returns_empty() {
        let engine = TreeSitterEngine::new();
        let dir = std::env::temp_dir().join("temper_ground_ext_test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("model.csdl.xml");
        std::fs::write(&file, "<xml>test</xml>").expect("write fixture");

        let result = engine.tree_sitter_query(file.to_str().unwrap(), "(source_file)", None);
        // Should return UnsupportedExtension error (not panic)
        assert!(result.is_err());
        match result.unwrap_err() {
            TreeSitterError::UnsupportedExtension(ext) => {
                assert!(ext.contains("xml"));
            }
            other => panic!("expected UnsupportedExtension, got {:?}", other),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_raw_query_enum_items() {
        let engine = TreeSitterEngine::new();
        let results = engine
            .tree_sitter_query(
                &fixture_records_rs(),
                "(enum_item name: (type_identifier) @name)",
                None,
            )
            .expect("query should succeed");

        let names: Vec<&str> = results
            .iter()
            .filter_map(|m| m.captures.get("name").map(|s| s.as_str()))
            .collect();

        assert!(names.contains(&"RecordType"), "should find RecordType");
        assert!(names.contains(&"RecordStatus"), "should find RecordStatus");
    }

    #[test]
    fn test_definition_fallback_record_status() {
        let engine = TreeSitterEngine::new();
        let result = engine
            .tree_sitter_definition_fallback(&fixture_records_rs(), "RecordStatus")
            .expect("should not error");
        let def = result.expect("should find RecordStatus");
        assert_eq!(def.line, 61);
        assert!(def.via_fallback);
    }

    #[test]
    fn test_definition_fallback_record_header_new() {
        let engine = TreeSitterEngine::new();
        let result = engine
            .tree_sitter_definition_fallback(&fixture_records_rs(), "RecordHeader::new")
            .expect("should not error");
        let def = result.expect("should find RecordHeader::new");
        assert_eq!(def.line, 285);
        assert!(def.via_fallback);
    }

    #[test]
    fn test_definition_fallback_nonexistent() {
        let engine = TreeSitterEngine::new();
        let result = engine
            .tree_sitter_definition_fallback(&fixture_records_rs(), "NonExistentSymbol_XYZ_8472")
            .expect("should not error");
        assert!(result.is_none());
    }

    #[test]
    fn test_references_fallback() {
        let engine = TreeSitterEngine::new();
        let fixture = fixture_records_rs();
        let results = engine
            .tree_sitter_references_fallback(&fixture, "RecordStatus", None)
            .expect("should not error");
        // RecordStatus is referenced many times in records.rs
        assert!(
            results.len() >= 3,
            "expected at least 3 references, got {}",
            results.len()
        );
        assert!(results.iter().all(|r| r.via_fallback));
    }

    #[test]
    fn test_python_field_declaration() {
        let dir = std::env::temp_dir().join("temper_ground_py_test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("records.py");
        std::fs::write(
            &file,
            "class RecordHeader:\n    status: str\n    name: str\n",
        )
        .expect("write fixture");

        let engine = TreeSitterEngine::new();
        let result = engine
            .find_field_declaration(file.to_str().unwrap(), "status", Some("RecordHeader"))
            .expect("should not error");
        let decl = result.expect("should find status field");
        assert_eq!(decl.line, 2);
        assert_eq!(decl.type_context, "RecordHeader");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_endpoint_detection_express() {
        let dir = std::env::temp_dir().join("temper_ground_endpoint_test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("express-routes.js");
        std::fs::write(
            &file,
            "const app = express();\napp.post('/temper/specs/load', handleLoad);\napp.get('/health', healthCheck);\n",
        )
        .expect("write fixture");

        let engine = TreeSitterEngine::new();
        let result = engine
            .find_endpoint(file.to_str().unwrap(), "/temper/specs/load", None)
            .expect("should not error");
        let ep = result.expect("should find endpoint");
        assert_eq!(ep.method, "POST");
        assert_eq!(ep.path, "/temper/specs/load");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
