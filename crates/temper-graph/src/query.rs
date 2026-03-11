//! Graph query engine — full-text and structured search across the property graph.
//!
//! BM25-style text matching with confidence weighting and proximity ranking.
//! See docs/newton/components/component-05-graph-query.md.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::event_log::Event;
use crate::property_graph::{PropertyGraph, GAP_CONFIDENCE_THRESHOLD};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Default result limit.
const DEFAULT_LIMIT: usize = 10;

/// Maximum result limit.
const MAX_LIMIT: usize = 50;

/// BM25 parameter: term frequency saturation.
const BM25_K1: f64 = 1.2;

/// BM25 parameter: document length normalization.
const BM25_B: f64 = 0.75;

// ---------------------------------------------------------------------------
// Query types
// ---------------------------------------------------------------------------

/// Structured query filters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueryFilters {
    /// Filter by node layer.
    pub layer: Option<String>,
    /// Filter by node type.
    pub node_type: Option<String>,
    /// Minimum confidence threshold.
    pub confidence_min: Option<f64>,
    /// Scope to a service subgraph.
    pub service: Option<String>,
    /// Only nodes with active probe bindings.
    pub has_probe: Option<bool>,
    /// Only gap nodes (confidence < 0.3).
    pub has_gap: Option<bool>,
    /// Maximum number of results.
    pub limit: Option<usize>,
}

/// A single query result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResult {
    /// Node ID.
    pub node_id: String,
    /// Node layer.
    pub layer: String,
    /// Node type.
    pub node_type: String,
    /// Human-readable name derived from layer_binding or impl_ref.
    pub name: String,
    /// One-sentence summary.
    pub summary: String,
    /// Effective confidence score.
    pub confidence: f64,
    /// Relevance score [0, 1].
    pub score: f64,
}

// ---------------------------------------------------------------------------
// Index entry
// ---------------------------------------------------------------------------

/// Indexed text content for a single node.
#[derive(Debug, Clone)]
struct IndexEntry {
    /// Individual terms for BM25.
    terms: Vec<String>,
}

// ---------------------------------------------------------------------------
// GraphQuery
// ---------------------------------------------------------------------------

/// Full-text and structured search engine over the property graph.
pub struct GraphQuery {
    /// Per-node text index.
    index: BTreeMap<String, IndexEntry>,
    /// Average document length (in terms).
    avg_doc_len: f64,
    /// Total number of indexed documents.
    doc_count: usize,
    /// Term → number of documents containing this term.
    term_doc_freq: BTreeMap<String, usize>,
}

impl Default for GraphQuery {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphQuery {
    /// Create a new empty query engine.
    pub fn new() -> Self {
        Self {
            index: BTreeMap::new(),
            avg_doc_len: 0.0,
            doc_count: 0,
            term_doc_freq: BTreeMap::new(),
        }
    }

    /// Search the graph with a query string and optional filters.
    ///
    /// Returns results ranked by relevance. If `context_node_id` is provided,
    /// proximity to that node in the CONTAINS hierarchy boosts ranking.
    pub fn search(
        &self,
        query: &str,
        filters: &QueryFilters,
        context_node_id: Option<&str>,
        graph: &PropertyGraph,
    ) -> Vec<QueryResult> {
        let limit = filters
            .limit
            .unwrap_or(DEFAULT_LIMIT)
            .min(MAX_LIMIT);
        let query_terms = tokenize(query);

        let mut results: Vec<QueryResult> = Vec::new();

        for node in graph.all_nodes() {
            // Apply structural filters
            if !self.matches_filters(&node.id, filters, graph) {
                continue;
            }

            // Calculate text relevance score
            let text_score = if query_terms.is_empty() {
                // No text query — return all matching nodes with base score
                0.5
            } else {
                self.bm25_score(&node.id, &query_terms)
            };

            if text_score <= 0.0 && !query_terms.is_empty() {
                continue;
            }

            let confidence = graph.effective_confidence(&node.id);

            // Compute proximity boost if context_node_id is provided
            let proximity_boost = match context_node_id {
                Some(ctx_id) => compute_proximity(graph, &node.id, ctx_id),
                None => 0.0,
            };

            // Combined score: text (primary) + confidence (secondary) + proximity (tertiary)
            let combined = text_score * 0.7 + confidence * 0.2 + proximity_boost * 0.1;
            let final_score = combined.min(1.0).max(0.001);

            let name = derive_name(&node.id, graph);
            let summary = derive_summary(&node.id, graph);

            results.push(QueryResult {
                node_id: node.id.clone(),
                layer: node.layer.clone(),
                node_type: node.node_type.clone(),
                name,
                summary,
                confidence,
                score: final_score,
            });
        }

        // Sort by score descending
        results.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        results.truncate(limit);
        results
    }

    /// Rebuild the full index from the property graph.
    pub fn rebuild_index(&mut self, graph: &PropertyGraph) {
        self.index.clear();
        self.term_doc_freq.clear();
        self.doc_count = 0;
        self.avg_doc_len = 0.0;

        let mut total_terms = 0usize;

        for node in graph.all_nodes() {
            let entry = build_index_entry(&node.id, graph);
            // Update term doc frequency
            let mut seen_terms = std::collections::BTreeSet::new();
            for term in &entry.terms {
                if seen_terms.insert(term.clone()) {
                    *self.term_doc_freq.entry(term.clone()).or_default() += 1;
                }
            }
            total_terms += entry.terms.len();
            self.index.insert(node.id.clone(), entry);
            self.doc_count += 1;
        }

        if self.doc_count > 0 {
            self.avg_doc_len = total_terms as f64 / self.doc_count as f64;
        }
    }

    /// Incrementally update the index for a single event.
    pub fn on_event(&mut self, event: &Event, graph: &PropertyGraph) {
        let node_id = match event {
            Event::NodeCreated { id, .. } => Some(id.clone()),
            Event::NodeDataShapeSet { node_id, .. } => Some(node_id.clone()),
            Event::NodeLayerBound { node_id, .. } => Some(node_id.clone()),
            Event::NodeImplRefSet { node_id, .. } => Some(node_id.clone()),
            Event::NodeRemoved { node_id, .. } => {
                // Remove from index
                if let Some(old) = self.index.remove(node_id) {
                    self.doc_count = self.doc_count.saturating_sub(1);
                    // Decrement term doc freq
                    let mut seen = std::collections::BTreeSet::new();
                    for term in &old.terms {
                        if seen.insert(term.clone()) {
                            if let Some(count) = self.term_doc_freq.get_mut(term) {
                                *count = count.saturating_sub(1);
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        };

        if let Some(nid) = node_id {
            // Re-index this node
            let was_present = self.index.contains_key(&nid);
            if was_present {
                // Remove old term frequencies
                if let Some(old) = self.index.get(&nid) {
                    let mut seen = std::collections::BTreeSet::new();
                    for term in &old.terms {
                        if seen.insert(term.clone()) {
                            if let Some(count) = self.term_doc_freq.get_mut(term) {
                                *count = count.saturating_sub(1);
                            }
                        }
                    }
                }
            }

            let entry = build_index_entry(&nid, graph);
            let mut seen = std::collections::BTreeSet::new();
            for term in &entry.terms {
                if seen.insert(term.clone()) {
                    *self.term_doc_freq.entry(term.clone()).or_default() += 1;
                }
            }

            self.index.insert(nid, entry);
            if !was_present {
                self.doc_count += 1;
            }

            // Recalculate avg doc length
            let total: usize = self.index.values().map(|e| e.terms.len()).sum();
            if self.doc_count > 0 {
                self.avg_doc_len = total as f64 / self.doc_count as f64;
            }
        }
    }

    /// Check if a node matches the structural filters.
    fn matches_filters(
        &self,
        node_id: &str,
        filters: &QueryFilters,
        graph: &PropertyGraph,
    ) -> bool {
        let node = match graph.load_node(node_id) {
            Some(n) => n,
            None => return false,
        };

        if let Some(ref layer) = filters.layer {
            if node.layer != *layer {
                return false;
            }
        }

        if let Some(ref nt) = filters.node_type {
            if node.node_type != *nt {
                return false;
            }
        }

        if let Some(min_conf) = filters.confidence_min {
            let effective = graph.effective_confidence(node_id);
            if effective < min_conf {
                return false;
            }
        }

        if let Some(true) = filters.has_probe {
            if !node
                .probe_bindings
                .iter()
                .any(|b| b.state == "active")
            {
                return false;
            }
        }

        if let Some(true) = filters.has_gap {
            let effective = graph.effective_confidence(node_id);
            if effective >= GAP_CONFIDENCE_THRESHOLD {
                return false;
            }
        }

        if let Some(ref service) = filters.service {
            // Check if node is within the service's subgraph
            if !is_in_service_subgraph(graph, node_id, service) {
                return false;
            }
        }

        true
    }

    /// Compute BM25 score for a node against query terms.
    fn bm25_score(&self, node_id: &str, query_terms: &[String]) -> f64 {
        let entry = match self.index.get(node_id) {
            Some(e) => e,
            None => return 0.0,
        };

        let doc_len = entry.terms.len() as f64;
        let avg_dl = if self.avg_doc_len > 0.0 {
            self.avg_doc_len
        } else {
            1.0
        };
        let n = self.doc_count as f64;

        let mut score = 0.0;
        for qt in query_terms {
            // Term frequency in this document
            let tf = entry.terms.iter().filter(|t| *t == qt).count() as f64;
            if tf == 0.0 {
                continue;
            }
            // Document frequency
            let df = self.term_doc_freq.get(qt).copied().unwrap_or(0) as f64;
            // IDF component
            let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
            // BM25 TF component
            let tf_norm = (tf * (BM25_K1 + 1.0))
                / (tf + BM25_K1 * (1.0 - BM25_B + BM25_B * doc_len / avg_dl));

            score += idf * tf_norm;
        }
        // Normalize to [0, 1] range (approximate)
        let max_possible = query_terms.len() as f64 * 2.0;
        if max_possible > 0.0 {
            (score / max_possible).min(1.0)
        } else {
            0.0
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Tokenize a string into lowercase terms, splitting on non-alphanumeric
/// boundaries and camelCase/PascalCase boundaries.
fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    // First split on non-alphanumeric boundaries
    for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if word.is_empty() {
            continue;
        }
        // Split camelCase/PascalCase
        let sub_tokens = split_camel_case(word);
        for t in sub_tokens {
            let lower = t.to_lowercase();
            if !lower.is_empty() {
                tokens.push(lower);
            }
        }
    }
    tokens
}

/// Split a word on camelCase/PascalCase boundaries.
/// All-uppercase words (like "SERVICE") are kept as a single token.
fn split_camel_case(word: &str) -> Vec<String> {
    let has_lower = word.chars().any(|c| c.is_lowercase());
    let has_upper = word.chars().any(|c| c.is_uppercase());
    if !has_lower || !has_upper {
        return vec![word.to_string()];
    }

    let mut parts = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = word.chars().collect();

    for i in 0..chars.len() {
        let c = chars[i];
        if c.is_uppercase() && !current.is_empty() {
            parts.push(current.clone());
            current.clear();
        }
        current.push(c);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// Build an index entry for a node from the property graph.
fn build_index_entry(node_id: &str, graph: &PropertyGraph) -> IndexEntry {
    let mut parts = Vec::new();

    if let Some(node) = graph.load_node(node_id) {
        parts.push(node.id.clone());
        parts.push(node.layer.clone());
        parts.push(node.node_type.clone());

        // Data shape field names
        for field in &node.data_shape_fields {
            if let Some(name) = field.get("name").and_then(|v| v.as_str()) {
                parts.push(name.to_string());
            }
        }

        // Impl ref function names
        for imp in &node.impl_refs {
            parts.push(imp.function.clone());
            parts.push(imp.file.clone());
        }

        // Layer binding
        if let Some(ref binding) = node.layer_binding {
            parts.push(binding.entity.clone());
            if let Some(ref state) = binding.state {
                parts.push(state.clone());
            }
            if let Some(ref action) = binding.action {
                parts.push(action.clone());
            }
        }
    }

    // Tokenize each part individually to preserve camelCase boundaries
    let terms: Vec<String> = parts.iter().flat_map(|p| tokenize(p)).collect();

    IndexEntry { terms }
}

/// Derive a human-readable name for a node.
fn derive_name(node_id: &str, graph: &PropertyGraph) -> String {
    if let Some(node) = graph.load_node(node_id) {
        if let Some(ref binding) = node.layer_binding {
            let mut name = binding.entity.clone();
            if let Some(ref state) = binding.state {
                name = format!("{name}:{state}");
            }
            return name;
        }
        if let Some(first_impl) = node.impl_refs.first() {
            return first_impl.function.clone();
        }
    }
    node_id.to_string()
}

/// Derive a one-sentence summary for a node.
fn derive_summary(node_id: &str, graph: &PropertyGraph) -> String {
    if let Some(node) = graph.load_node(node_id) {
        let layer = &node.layer;
        let node_type = &node.node_type;
        let name = derive_name(node_id, graph);
        return format!("{layer} {node_type} node: {name}");
    }
    format!("Node {node_id}")
}

/// Compute proximity boost between two nodes in the CONTAINS hierarchy.
/// Returns a value in [0, 1] where 1 = same node, decaying with distance.
fn compute_proximity(graph: &PropertyGraph, node_id: &str, context_id: &str) -> f64 {
    // Find common ancestor distance
    let node_ancestors = collect_ancestors(graph, node_id);
    let ctx_ancestors = collect_ancestors(graph, context_id);

    // Check if they share an ancestor
    for (i, na) in node_ancestors.iter().enumerate() {
        for (j, ca) in ctx_ancestors.iter().enumerate() {
            if na == ca {
                let distance = (i + j) as f64;
                return 1.0 / (1.0 + distance);
            }
        }
    }
    0.0
}

/// Collect ancestors of a node (including itself) walking up parent_id chain.
fn collect_ancestors(graph: &PropertyGraph, node_id: &str) -> Vec<String> {
    let mut ancestors = vec![node_id.to_string()];
    let mut current = node_id.to_string();
    let mut depth = 0;
    while depth < 20 {
        match graph.load_node(&current).and_then(|n| n.parent_id.clone()) {
            Some(pid) => {
                ancestors.push(pid.clone());
                current = pid;
                depth += 1;
            }
            None => break,
        }
    }
    ancestors
}

/// Check if a node is within a service's subgraph.
fn is_in_service_subgraph(graph: &PropertyGraph, node_id: &str, service: &str) -> bool {
    let ancestors = collect_ancestors(graph, node_id);
    for aid in &ancestors {
        if let Some(node) = graph.load_node(aid) {
            if node.layer == "SERVICE" {
                if let Some(ref binding) = node.layer_binding {
                    if binding.entity == service {
                        return true;
                    }
                }
                // Also check if the node ID matches the service name
                if *aid == service {
                    return true;
                }
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_log::Event;
    use crate::property_graph::PropertyGraph;

    fn node_event(id: &str, layer: &str, node_type: &str) -> Event {
        Event::NodeCreated {
            id: id.to_string(),
            parent_id: None,
            layer: layer.to_string(),
            node_type: node_type.to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn layer_bind(node_id: &str, entity: &str, state: Option<&str>) -> Event {
        Event::NodeLayerBound {
            node_id: node_id.to_string(),
            spec: "test.ioa.toml".to_string(),
            entity: entity.to_string(),
            state_or_action: state.map(|s| s.to_string()),
        }
    }

    fn confidence_set(node_id: &str, score: f64) -> Event {
        Event::NodeConfidenceSet {
            node_id: node_id.to_string(),
            score,
            reason: None,
        }
    }

    fn setup_decoy_graph() -> PropertyGraph {
        let mut graph = PropertyGraph::new();

        // Target node
        graph.apply_event(&node_event("target", "ENTITY", "STATE")).ok();
        graph.apply_event(&layer_bind("target", "EvolutionRecord", Some("Open"))).ok();

        // 24 decoy nodes with unrelated names
        for i in 0..24 {
            let id = format!("decoy_{i}");
            graph.apply_event(&node_event(&id, "SERVICE", "STATE")).ok();
            graph.apply_event(&layer_bind(&id, &format!("Decoy{i}"), None)).ok();
        }
        graph
    }

    // Validation 1: Basic text search with decoys
    #[test]
    fn test_basic_text_search_with_decoys() {
        let graph = setup_decoy_graph();
        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        let results = engine.search(
            "evolution record open",
            &QueryFilters::default(),
            None,
            &graph,
        );
        assert!(!results.is_empty(), "should have results");
        // Target should be at position 0 or 1
        let target_pos = results.iter().position(|r| r.node_id == "target");
        assert!(
            target_pos.is_some() && target_pos.expect("pos") <= 1,
            "target should be at position 0 or 1, got: {target_pos:?}"
        );
        let target = results.iter().find(|r| r.node_id == "target").expect("target");
        assert!(target.score > 0.5, "target score should be > 0.5, got {}", target.score);
        // Position 0 should not be a decoy
        assert!(!results[0].node_id.starts_with("decoy_"));
    }

    // Validation 2: Layer filter
    #[test]
    fn test_layer_filter() {
        let mut graph = PropertyGraph::new();
        for i in 0..3 {
            let id = format!("svc_{i}");
            graph.apply_event(&node_event(&id, "SERVICE", "STATE")).ok();
            graph.apply_event(&layer_bind(&id, "alpha", None)).ok();
        }
        for i in 0..3 {
            let id = format!("comp_{i}");
            graph.apply_event(&node_event(&id, "COMPONENT", "STATE")).ok();
            graph.apply_event(&layer_bind(&id, "alpha", None)).ok();
        }
        for i in 0..3 {
            let id = format!("ent_{i}");
            graph.apply_event(&node_event(&id, "ENTITY", "STATE")).ok();
            graph.apply_event(&layer_bind(&id, "alpha", None)).ok();
        }

        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        let results = engine.search(
            "alpha",
            &QueryFilters {
                layer: Some("COMPONENT".to_string()),
                ..Default::default()
            },
            None,
            &graph,
        );
        assert_eq!(results.len(), 3);
        for r in &results {
            assert_eq!(r.layer, "COMPONENT");
        }
    }

    // Validation 3: Confidence filter
    #[test]
    fn test_confidence_filter() {
        let mut graph = PropertyGraph::new();
        for (id, conf) in &[("high", 0.9), ("mid", 0.5), ("low", 0.2)] {
            graph.apply_event(&node_event(id, "SERVICE", "STATE")).ok();
            graph.apply_event(&layer_bind(id, "beta", None)).ok();
            graph.apply_event(&confidence_set(id, *conf)).ok();
        }

        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        let results = engine.search(
            "beta",
            &QueryFilters {
                confidence_min: Some(0.6),
                ..Default::default()
            },
            None,
            &graph,
        );
        assert_eq!(results.len(), 1);
        assert!((results[0].confidence - 0.9).abs() < f64::EPSILON);
    }

    // Validation 4: Proximity ranking
    #[test]
    fn test_proximity_ranking() {
        let mut graph = PropertyGraph::new();
        // Two service trees
        graph.apply_event(&node_event("svc-evolution", "SERVICE", "STATE")).ok();
        graph.apply_event(&node_event("svc-jit", "SERVICE", "STATE")).ok();
        graph.apply_event(&node_event("ctx-evo", "COMPONENT", "STATE")).ok();
        graph.apply_event(&node_event("ctx-jit", "COMPONENT", "STATE")).ok();
        graph.apply_event(&Event::ContainsRelAdded {
            parent_id: "svc-evolution".to_string(),
            child_id: "ctx-evo".to_string(),
        }).ok();
        graph.apply_event(&Event::ContainsRelAdded {
            parent_id: "svc-jit".to_string(),
            child_id: "ctx-jit".to_string(),
        }).ok();

        // Two nodes both named "authorize"
        graph.apply_event(&node_event("a-evo", "FUNCTION", "STATE")).ok();
        graph.apply_event(&Event::ContainsRelAdded {
            parent_id: "ctx-evo".to_string(),
            child_id: "a-evo".to_string(),
        }).ok();
        graph.apply_event(&layer_bind("a-evo", "authorize", None)).ok();

        graph.apply_event(&node_event("a-jit", "FUNCTION", "STATE")).ok();
        graph.apply_event(&Event::ContainsRelAdded {
            parent_id: "ctx-jit".to_string(),
            child_id: "a-jit".to_string(),
        }).ok();
        graph.apply_event(&layer_bind("a-jit", "authorize", None)).ok();

        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        // Context in svc-evolution → a-evo should score higher
        let results = engine.search(
            "authorize",
            &QueryFilters::default(),
            Some("ctx-evo"),
            &graph,
        );
        let a_evo_score = results.iter().find(|r| r.node_id == "a-evo").map(|r| r.score);
        let a_jit_score = results.iter().find(|r| r.node_id == "a-jit").map(|r| r.score);
        assert!(
            a_evo_score > a_jit_score,
            "a-evo should rank higher with evo context: {a_evo_score:?} vs {a_jit_score:?}"
        );

        // Swap context to svc-jit → a-jit should score higher
        let results2 = engine.search(
            "authorize",
            &QueryFilters::default(),
            Some("ctx-jit"),
            &graph,
        );
        let a_evo_score2 = results2.iter().find(|r| r.node_id == "a-evo").map(|r| r.score);
        let a_jit_score2 = results2.iter().find(|r| r.node_id == "a-jit").map(|r| r.score);
        assert!(
            a_jit_score2 > a_evo_score2,
            "a-jit should rank higher with jit context: {a_jit_score2:?} vs {a_evo_score2:?}"
        );
    }

    // Validation 5: Empty results
    #[test]
    fn test_empty_results() {
        let graph = setup_decoy_graph();
        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        let results = engine.search(
            "xyzzy_nonexistent_8472",
            &QueryFilters::default(),
            None,
            &graph,
        );
        assert!(results.is_empty());
    }

    // Validation 6: has_gap filter
    #[test]
    fn test_has_gap_filter() {
        let mut graph = PropertyGraph::new();
        for (id, conf) in &[("high", 0.9), ("mid", 0.5), ("gap", 0.2)] {
            graph.apply_event(&node_event(id, "SERVICE", "STATE")).ok();
            graph.apply_event(&layer_bind(id, "gamma", None)).ok();
            graph.apply_event(&confidence_set(id, *conf)).ok();
        }

        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        let results = engine.search(
            "",
            &QueryFilters {
                has_gap: Some(true),
                ..Default::default()
            },
            None,
            &graph,
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].node_id, "gap");
    }

    // Validation 7: Index update on event (incremental)
    #[test]
    fn test_index_update_on_event() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_event("n1", "SERVICE", "STATE")).ok();

        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        // Before binding, "record chain" should not find n1
        let results = engine.search("record chain", &QueryFilters::default(), None, &graph);
        assert!(
            !results.iter().any(|r| r.node_id == "n1"),
            "n1 should not match before binding"
        );

        // Apply layer binding event
        let bind_event = Event::NodeLayerBound {
            node_id: "n1".to_string(),
            spec: "chain.ioa.toml".to_string(),
            entity: "RecordChain".to_string(),
            state_or_action: None,
        };
        graph.apply_event(&bind_event).ok();
        engine.on_event(&bind_event, &graph);

        // Now "record chain" should find n1 without calling rebuild_index
        let results = engine.search("record chain", &QueryFilters::default(), None, &graph);
        assert!(
            results.iter().any(|r| r.node_id == "n1"),
            "n1 should match after incremental update"
        );
    }

    // Validation 8: Result schema completeness
    #[test]
    fn test_result_schema_completeness() {
        let graph = setup_decoy_graph();
        let mut engine = GraphQuery::new();
        engine.rebuild_index(&graph);

        let results = engine.search("evolution", &QueryFilters::default(), None, &graph);
        for r in &results {
            assert!(!r.node_id.is_empty(), "node_id must be non-empty");
            assert!(!r.layer.is_empty(), "layer must be non-empty");
            assert!(!r.node_type.is_empty(), "type must be non-empty");
            assert!(!r.summary.is_empty(), "summary must be non-empty");
            assert!(
                (0.0..=1.0).contains(&r.confidence),
                "confidence must be in [0,1], got {}",
                r.confidence
            );
            assert!(
                r.score > 0.0 && r.score <= 1.0,
                "score must be in (0,1], got {}",
                r.score
            );
        }
    }
}
