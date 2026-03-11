//! Provenance graph store — field-level ownership tracking.
//!
//! Lightweight directed graph answering who writes, reads, persists, and derives
//! each field. Event-sourced from the event log.
//! See docs/newton/components/component-04-provenance-graph.md.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::event_log::Event;

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

/// Errors produced by the provenance graph store.
#[derive(Debug, thiserror::Error)]
pub enum ProvenanceError {
    /// Edge not found.
    #[error("provenance edge not found: {0}")]
    EdgeNotFound(String),
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A provenance node: (service, field_name, state_or_transition) tuple.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvenanceNode {
    /// Unique node identifier (e.g. "payment-svc:authorize:payment_status").
    pub id: String,
    /// Service name (parsed from id).
    pub service: String,
    /// Field name (parsed from id).
    pub field_name: String,
    /// State or transition name (parsed from id).
    pub state_or_transition: String,
}

/// Provenance edge kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProvenanceEdgeKind {
    /// Service writes a field at a transition.
    Writes,
    /// Service reads a field in a state.
    Reads,
    /// Field is persisted to a store.
    Persists,
    /// One field is derived from another.
    Derives,
}

impl ProvenanceEdgeKind {
    /// Parse a kind string.
    pub fn from_str_value(s: &str) -> Option<Self> {
        match s {
            "WRITES" => Some(Self::Writes),
            "READS" => Some(Self::Reads),
            "PERSISTS" => Some(Self::Persists),
            "DERIVES" => Some(Self::Derives),
            _ => None,
        }
    }

    /// Return the string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Writes => "WRITES",
            Self::Reads => "READS",
            Self::Persists => "PERSISTS",
            Self::Derives => "DERIVES",
        }
    }
}

/// A provenance edge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvenanceEdge {
    /// Unique edge identifier.
    pub id: String,
    /// Edge kind.
    pub kind: String,
    /// Source node ID.
    pub from_node: String,
    /// Target node ID.
    pub to_node: String,
    /// Whether the edge has been removed.
    pub removed: bool,
}

/// A write record returned by `find_writes`.
#[derive(Debug, Clone)]
pub struct WriteRecord {
    /// Service that performs the write.
    pub service: String,
    /// Transition name.
    pub transition: String,
    /// Provenance node ID.
    pub prov_node_id: String,
}

/// A read record returned by `find_reads`.
#[derive(Debug, Clone)]
pub struct ReadRecord {
    /// Service that performs the read.
    pub service: String,
    /// State name.
    pub state: String,
    /// Provenance node ID.
    pub prov_node_id: String,
}

/// A cross-service dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossServiceDep {
    /// Writing service.
    pub writer: String,
    /// Reading service.
    pub reader: String,
}

/// An ambiguous write.
#[derive(Debug, Clone)]
pub struct AmbiguousWrite {
    /// Transition that writes.
    pub transition: String,
    /// Service that writes.
    pub service: String,
}

/// A subgraph of provenance edges and nodes for a field.
#[derive(Debug, Clone)]
pub struct ProvenanceSubgraph {
    /// Edges in this subgraph.
    pub edges: Vec<ProvenanceEdge>,
    /// Nodes in this subgraph.
    pub nodes: Vec<ProvenanceNode>,
}

// ---------------------------------------------------------------------------
// ProvenanceGraph
// ---------------------------------------------------------------------------

/// Lightweight directed graph of field-level ownership.
pub struct ProvenanceGraph {
    /// All edges by ID.
    edges: BTreeMap<String, ProvenanceEdge>,
    /// All nodes by ID (auto-created when referenced by edges).
    nodes: BTreeMap<String, ProvenanceNode>,
    /// Index: field_name → set of edge IDs involving that field.
    field_index: BTreeMap<String, BTreeSet<String>>,
    /// Index: (field_name, state) for WRITES edges.
    writes_index: BTreeMap<(String, String), BTreeSet<String>>,
    /// Index: (field_name, state) for READS edges.
    reads_index: BTreeMap<(String, String), BTreeSet<String>>,
    /// Index: source_field → set of edge IDs for DERIVES edges.
    derives_index: BTreeMap<String, BTreeSet<String>>,
}

impl Default for ProvenanceGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl ProvenanceGraph {
    /// Create a new empty provenance graph.
    pub fn new() -> Self {
        Self {
            edges: BTreeMap::new(),
            nodes: BTreeMap::new(),
            field_index: BTreeMap::new(),
            writes_index: BTreeMap::new(),
            reads_index: BTreeMap::new(),
            derives_index: BTreeMap::new(),
        }
    }

    /// Apply an event to update the provenance graph.
    pub fn apply_event(&mut self, event: &Event) {
        match event {
            Event::ProvenanceEdgeAdded {
                edge_id,
                kind,
                from_node,
                to_node,
            } => {
                // Create nodes if they don't exist
                self.ensure_node(from_node);
                self.ensure_node(to_node);

                let edge = ProvenanceEdge {
                    id: edge_id.clone(),
                    kind: kind.clone(),
                    from_node: from_node.clone(),
                    to_node: to_node.clone(),
                    removed: false,
                };
                self.edges.insert(edge_id.clone(), edge);

                // Index by fields referenced in from_node and to_node
                let from_field = extract_field_name(from_node);
                let to_field = extract_field_name(to_node);

                if let Some(f) = &from_field {
                    self.field_index
                        .entry(f.clone())
                        .or_default()
                        .insert(edge_id.clone());
                }
                if let Some(f) = &to_field {
                    self.field_index
                        .entry(f.clone())
                        .or_default()
                        .insert(edge_id.clone());
                }

                // Build kind-specific indices
                match kind.as_str() {
                    "WRITES" => {
                        // to_node is "field:state"
                        if let Some((field, state)) = parse_field_state(to_node) {
                            self.writes_index
                                .entry((field, state))
                                .or_default()
                                .insert(edge_id.clone());
                        }
                    }
                    "READS" => {
                        // to_node is "field:state"
                        if let Some((field, state)) = parse_field_state(to_node) {
                            self.reads_index
                                .entry((field, state))
                                .or_default()
                                .insert(edge_id.clone());
                        }
                    }
                    "DERIVES" => {
                        // from_node is the source field
                        let source = extract_field_name(from_node)
                            .unwrap_or_else(|| from_node.clone());
                        self.derives_index
                            .entry(source)
                            .or_default()
                            .insert(edge_id.clone());
                    }
                    _ => {}
                }
            }
            Event::ProvenanceEdgeRemoved { edge_id } => {
                if let Some(edge) = self.edges.get_mut(edge_id) {
                    edge.removed = true;
                    // Remove from all indices
                    for set in self.field_index.values_mut() {
                        set.remove(edge_id);
                    }
                    for set in self.writes_index.values_mut() {
                        set.remove(edge_id);
                    }
                    for set in self.reads_index.values_mut() {
                        set.remove(edge_id);
                    }
                    for set in self.derives_index.values_mut() {
                        set.remove(edge_id);
                    }
                }
            }
            _ => {}
        }
    }

    /// Get the full provenance subgraph for a field.
    /// If `node_id` is provided, scope to edges involving that node's context (service).
    pub fn get_provenance(
        &self,
        field_name: &str,
        node_id: Option<&str>,
    ) -> ProvenanceSubgraph {
        let edge_ids = match self.field_index.get(field_name) {
            Some(ids) => ids,
            None => {
                return ProvenanceSubgraph {
                    edges: Vec::new(),
                    nodes: Vec::new(),
                }
            }
        };

        let mut edges: Vec<ProvenanceEdge> = edge_ids
            .iter()
            .filter_map(|eid| self.edges.get(eid))
            .filter(|e| !e.removed)
            .cloned()
            .collect();

        // If node_id is provided, filter to edges involving that node's service context
        if let Some(nid) = node_id {
            let service = extract_service(nid).unwrap_or_default();
            edges.retain(|e| {
                let from_svc = extract_service(&e.from_node).unwrap_or_default();
                let to_svc = extract_service(&e.to_node).unwrap_or_default();
                from_svc == service || to_svc == service
            });
        }

        // Collect referenced nodes
        let mut node_ids = BTreeSet::new();
        for e in &edges {
            node_ids.insert(e.from_node.clone());
            node_ids.insert(e.to_node.clone());
        }
        let nodes: Vec<ProvenanceNode> = node_ids
            .iter()
            .filter_map(|nid| self.nodes.get(nid))
            .cloned()
            .collect();

        ProvenanceSubgraph { edges, nodes }
    }

    /// Find all WRITES edges for a (field, state) pair.
    pub fn find_writes(&self, field_name: &str, state: &str) -> Vec<WriteRecord> {
        let key = (field_name.to_string(), state.to_string());
        match self.writes_index.get(&key) {
            Some(edge_ids) => edge_ids
                .iter()
                .filter_map(|eid| self.edges.get(eid))
                .filter(|e| !e.removed)
                .map(|e| {
                    let (service, transition) = parse_service_transition(&e.from_node);
                    WriteRecord {
                        service,
                        transition,
                        prov_node_id: e.from_node.clone(),
                    }
                })
                .collect(),
            None => Vec::new(),
        }
    }

    /// Find all READS edges for a (field, state) pair.
    pub fn find_reads(&self, field_name: &str, state: &str) -> Vec<ReadRecord> {
        let key = (field_name.to_string(), state.to_string());
        match self.reads_index.get(&key) {
            Some(edge_ids) => edge_ids
                .iter()
                .filter_map(|eid| self.edges.get(eid))
                .filter(|e| !e.removed)
                .map(|e| {
                    let (service, read_state) = parse_service_transition(&e.from_node);
                    ReadRecord {
                        service,
                        state: read_state,
                        prov_node_id: e.from_node.clone(),
                    }
                })
                .collect(),
            None => Vec::new(),
        }
    }

    /// Find cross-service dependencies for a (field, state) pair.
    pub fn find_cross_service_deps(
        &self,
        field_name: &str,
        state: &str,
    ) -> Vec<CrossServiceDep> {
        let writers = self.find_writes(field_name, state);
        let readers = self.find_reads(field_name, state);
        let mut deps = Vec::new();

        for w in &writers {
            for r in &readers {
                if w.service != r.service {
                    let dep = CrossServiceDep {
                        writer: w.service.clone(),
                        reader: r.service.clone(),
                    };
                    if !deps.contains(&dep) {
                        deps.push(dep);
                    }
                }
            }
        }
        deps
    }

    /// Find ambiguous writes for a (field, state) pair.
    /// Multiple WRITES from different transitions = ambiguous.
    pub fn find_ambiguous_writes(
        &self,
        field_name: &str,
        state: &str,
    ) -> Vec<AmbiguousWrite> {
        let writes = self.find_writes(field_name, state);
        if writes.len() > 1 {
            writes
                .into_iter()
                .map(|w| AmbiguousWrite {
                    transition: w.transition,
                    service: w.service,
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Get the transitive DERIVES chain for a field.
    pub fn get_lineage(&self, field_name: &str) -> Vec<String> {
        let mut visited = BTreeSet::new();
        let mut result = Vec::new();
        self.collect_lineage(field_name, &mut visited, &mut result);
        result
    }

    /// Recursively collect DERIVES sources.
    fn collect_lineage(
        &self,
        field_name: &str,
        visited: &mut BTreeSet<String>,
        result: &mut Vec<String>,
    ) {
        if !visited.insert(field_name.to_string()) {
            return;
        }
        // Find all DERIVES edges where to_node contains this field
        for edge in self.edges.values() {
            if edge.removed {
                continue;
            }
            if edge.kind != "DERIVES" {
                continue;
            }
            let to_field = extract_field_name(&edge.to_node)
                .unwrap_or_else(|| edge.to_node.clone());
            if to_field == field_name {
                let from_field = extract_field_name(&edge.from_node)
                    .unwrap_or_else(|| edge.from_node.clone());
                if !result.contains(&from_field) {
                    result.push(from_field.clone());
                }
                // Recurse to find transitive sources
                self.collect_lineage(&from_field, visited, result);
            }
        }
    }

    /// Ensure a provenance node exists, creating it from the ID if needed.
    fn ensure_node(&mut self, node_id: &str) {
        if self.nodes.contains_key(node_id) {
            return;
        }
        let parts: Vec<&str> = node_id.splitn(3, ':').collect();
        let (service, field_name, state_or_transition) = match parts.len() {
            3 => (
                parts[0].to_string(),
                parts[1].to_string(),
                parts[2].to_string(),
            ),
            2 => (String::new(), parts[0].to_string(), parts[1].to_string()),
            _ => (String::new(), node_id.to_string(), String::new()),
        };
        self.nodes.insert(
            node_id.to_string(),
            ProvenanceNode {
                id: node_id.to_string(),
                service,
                field_name,
                state_or_transition,
            },
        );
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Extract the field name from a provenance node ID.
/// ID format: "service:transition:field" or "field:state"
fn extract_field_name(node_id: &str) -> Option<String> {
    let parts: Vec<&str> = node_id.split(':').collect();
    match parts.len() {
        3 => Some(parts[2].to_string()),
        2 => Some(parts[0].to_string()),
        _ => Some(node_id.to_string()),
    }
}

/// Parse "field:state" from a provenance node ID.
fn parse_field_state(node_id: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = node_id.splitn(2, ':').collect();
    if parts.len() == 2 {
        Some((parts[0].to_string(), parts[1].to_string()))
    } else {
        None
    }
}

/// Parse (service, transition) from a "service:transition:field" node ID.
fn parse_service_transition(node_id: &str) -> (String, String) {
    let parts: Vec<&str> = node_id.splitn(3, ':').collect();
    match parts.len() {
        3 => (parts[0].to_string(), parts[1].to_string()),
        2 => (parts[0].to_string(), parts[1].to_string()),
        _ => (node_id.to_string(), String::new()),
    }
}

/// Extract service name from a node ID (first segment before ':').
fn extract_service(node_id: &str) -> Option<String> {
    node_id.split(':').next().map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn prov_edge(id: &str, kind: &str, from: &str, to: &str) -> Event {
        Event::ProvenanceEdgeAdded {
            edge_id: id.to_string(),
            kind: kind.to_string(),
            from_node: from.to_string(),
            to_node: to.to_string(),
        }
    }

    // Validation 1: Basic edge creation
    #[test]
    fn test_basic_edge_creation() {
        let mut graph = ProvenanceGraph::new();
        graph.apply_event(&prov_edge(
            "e1",
            "WRITES",
            "payment-svc:authorize:payment_status",
            "payment_status:AUTHORIZED",
        ));

        let writes = graph.find_writes("payment_status", "AUTHORIZED");
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].service, "payment-svc");
    }

    // Validation 2: Cross-service detection
    #[test]
    fn test_cross_service_detection() {
        let mut graph = ProvenanceGraph::new();
        graph.apply_event(&prov_edge(
            "e1",
            "WRITES",
            "temper-evolution:create_record:status",
            "status:Open",
        ));
        graph.apply_event(&prov_edge(
            "e2",
            "READS",
            "temper-jit:build_table:status",
            "status:Open",
        ));

        let deps = graph.find_cross_service_deps("status", "Open");
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].writer, "temper-evolution");
        assert_eq!(deps[0].reader, "temper-jit");
    }

    // Validation 3: Ambiguous write detection
    #[test]
    fn test_ambiguous_write_detection() {
        let mut graph = ProvenanceGraph::new();
        graph.apply_event(&prov_edge(
            "e1",
            "WRITES",
            "svc:create_observation:derived_from",
            "derived_from:Open",
        ));
        graph.apply_event(&prov_edge(
            "e2",
            "WRITES",
            "svc:create_problem:derived_from",
            "derived_from:Open",
        ));

        let ambiguous = graph.find_ambiguous_writes("derived_from", "Open");
        assert_eq!(ambiguous.len(), 2);
    }

    // Validation 4: PERSISTS edge
    #[test]
    fn test_persists_edge() {
        let mut graph = ProvenanceGraph::new();
        graph.apply_event(&prov_edge(
            "e1",
            "PERSISTS",
            "status:Open",
            "postgres:evolution_records",
        ));

        let subgraph = graph.get_provenance("status", None);
        assert!(
            subgraph.edges.iter().any(|e| e.kind == "PERSISTS"
                && e.to_node == "postgres:evolution_records")
        );
    }

    // Validation 5: DERIVES chain (transitive)
    #[test]
    fn test_derives_chain() {
        let mut graph = ProvenanceGraph::new();
        // source → evidence_query
        graph.apply_event(&prov_edge("e1", "DERIVES", "source", "evidence_query"));
        // classification → evidence_query
        graph.apply_event(&prov_edge(
            "e2",
            "DERIVES",
            "classification",
            "evidence_query",
        ));

        let lineage = graph.get_lineage("evidence_query");
        assert!(lineage.contains(&"source".to_string()));
        assert!(lineage.contains(&"classification".to_string()));

        // Transitive: A → B, B → C => lineage(C) = [B, A]
        let mut graph2 = ProvenanceGraph::new();
        graph2.apply_event(&prov_edge("e1", "DERIVES", "A", "B"));
        graph2.apply_event(&prov_edge("e2", "DERIVES", "B", "C"));

        let lineage = graph2.get_lineage("C");
        assert!(lineage.contains(&"B".to_string()));
        assert!(lineage.contains(&"A".to_string()));
    }

    // Validation 6: get_provenance with node_id scope
    #[test]
    fn test_get_provenance_scoped() {
        let mut graph = ProvenanceGraph::new();
        graph.apply_event(&prov_edge(
            "e1",
            "READS",
            "temper-evolution:read_status:status",
            "status:Open",
        ));
        graph.apply_event(&prov_edge(
            "e2",
            "READS",
            "temper-jit:read_status:status",
            "status:Open",
        ));

        // Scope to temper-evolution
        let subgraph =
            graph.get_provenance("status", Some("temper-evolution:component:status"));
        // Should only contain edges from temper-evolution context
        assert!(
            subgraph.edges.iter().all(|e| {
                let from_svc = e.from_node.split(':').next().unwrap_or("");
                let to_svc = e.to_node.split(':').next().unwrap_or("");
                from_svc == "temper-evolution" || to_svc == "temper-evolution"
            }),
            "scoped subgraph should only contain temper-evolution edges"
        );
        assert!(!subgraph.edges.is_empty());
    }

    // Validation 7: Edge removal
    #[test]
    fn test_edge_removal() {
        let mut graph = ProvenanceGraph::new();
        graph.apply_event(&prov_edge(
            "e1",
            "WRITES",
            "payment-svc:authorize:payment_status",
            "payment_status:AUTHORIZED",
        ));
        assert_eq!(graph.find_writes("payment_status", "AUTHORIZED").len(), 1);

        graph.apply_event(&Event::ProvenanceEdgeRemoved {
            edge_id: "e1".to_string(),
        });
        assert_eq!(graph.find_writes("payment_status", "AUTHORIZED").len(), 0);
    }
}
