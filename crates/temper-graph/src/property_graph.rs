//! Property graph store — traversable in-memory model of the system.
//!
//! Event-sourced from the event log. Supports lazy subgraph loading and
//! confidence-aware traversal. See docs/newton/components/component-02-property-graph.md.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::event_log::Event;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Default confidence threshold for subgraph loading.
pub const DEFAULT_CONFIDENCE_THRESHOLD: f64 = 0.5;

/// Gap threshold — nodes below this are considered "gap" nodes.
pub const GAP_CONFIDENCE_THRESHOLD: f64 = 0.3;

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

/// Errors produced by the property graph store.
#[derive(Debug, thiserror::Error)]
pub enum PropertyGraphError {
    /// Attempted to load a subgraph for a node with low confidence.
    #[error("low confidence on node '{node_id}': {confidence} < threshold {threshold}")]
    LowConfidence {
        /// The node whose confidence is below threshold.
        node_id: String,
        /// The node's effective confidence.
        confidence: f64,
        /// The threshold that was not met.
        threshold: f64,
    },

    /// Attempted to create a CONTAINS cycle.
    #[error("cyclic containment: {path:?}")]
    CyclicContainment {
        /// The cycle path from child back to parent.
        path: Vec<String>,
    },

    /// Node not found.
    #[error("node not found: {0}")]
    NodeNotFound(String),

    /// Edge not found.
    #[error("edge not found: {0}")]
    EdgeNotFound(String),

    /// Parent already set (immutable).
    #[error("parent already set for node '{node_id}': current parent is '{current_parent}'")]
    ParentAlreadySet {
        /// The node whose parent was already set.
        node_id: String,
        /// The existing parent id.
        current_parent: String,
    },
}

// ---------------------------------------------------------------------------
// Node types
// ---------------------------------------------------------------------------

/// Valid node layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeLayer {
    /// UI state layer.
    UiState,
    /// Service layer.
    Service,
    /// Component layer.
    Component,
    /// Entity layer.
    Entity,
    /// Function layer.
    Function,
}

impl NodeLayer {
    /// Parse a layer string into a `NodeLayer`.
    pub fn from_str_value(s: &str) -> Option<Self> {
        match s {
            "UI_STATE" => Some(Self::UiState),
            "SERVICE" => Some(Self::Service),
            "COMPONENT" => Some(Self::Component),
            "ENTITY" => Some(Self::Entity),
            "FUNCTION" => Some(Self::Function),
            _ => None,
        }
    }

    /// Return the string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::UiState => "UI_STATE",
            Self::Service => "SERVICE",
            Self::Component => "COMPONENT",
            Self::Entity => "ENTITY",
            Self::Function => "FUNCTION",
        }
    }
}

/// Valid node types.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeType {
    /// A state node.
    State,
    /// A probe point node.
    ProbePoint,
    /// An integration point node.
    IntegrationPoint,
}

impl NodeType {
    /// Parse a type string into a `NodeType`.
    pub fn from_str_value(s: &str) -> Option<Self> {
        match s {
            "STATE" => Some(Self::State),
            "PROBE_POINT" => Some(Self::ProbePoint),
            "INTEGRATION_POINT" => Some(Self::IntegrationPoint),
            _ => None,
        }
    }

    /// Return the string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::State => "STATE",
            Self::ProbePoint => "PROBE_POINT",
            Self::IntegrationPoint => "INTEGRATION_POINT",
        }
    }
}

/// An implementation reference — pointer to source code location.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImplRef {
    /// Source file path.
    pub file: String,
    /// Line number.
    pub line: u32,
    /// Function name.
    pub function: String,
    /// Git blob hash at extraction time.
    pub blob_hash: String,
}

/// A probe binding on a node — references a probe in the registry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeBinding {
    /// Probe ID referencing the probe registry.
    pub probe_id: String,
    /// Assertion specification.
    pub assertion: serde_json::Value,
    /// Binding state.
    pub state: String,
    /// Reason (populated when pending).
    pub reason: Option<String>,
}

/// Layer binding — ties a node to a spec entity/state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerBinding {
    /// Spec file name.
    pub spec: String,
    /// Entity name.
    pub entity: String,
    /// State name (optional).
    pub state: Option<String>,
    /// Action name (optional).
    pub action: Option<String>,
}

/// A node in the property graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    /// Unique node identifier.
    pub id: String,
    /// Parent node ID (null for root service nodes).
    pub parent_id: Option<String>,
    /// Node layer.
    pub layer: String,
    /// Node type.
    pub node_type: String,
    /// Own confidence score [0, 1].
    pub confidence: f64,
    /// Whether immediate children have been materialized.
    pub loaded: bool,
    /// Subgraph reference (root of interior subgraph; null for leaves).
    pub subgraph_ref: Option<String>,
    /// Implementation references.
    pub impl_refs: Vec<ImplRef>,
    /// Probe bindings.
    pub probe_bindings: Vec<ProbeBinding>,
    /// Data shape fields.
    pub data_shape_fields: Vec<serde_json::Value>,
    /// Layer binding.
    pub layer_binding: Option<LayerBinding>,
    /// Creation timestamp.
    pub timestamp: String,
    /// Whether the node has been removed.
    pub removed: bool,
}

// ---------------------------------------------------------------------------
// Edge types
// ---------------------------------------------------------------------------

/// Valid edge types.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdgeType {
    /// Flow edge (transition between states).
    Flow,
    /// Containment edge (parent-child hierarchy).
    Contains,
    /// Cross-branch dependency edge.
    CrossBranchDep,
}

impl EdgeType {
    /// Parse an edge type string.
    pub fn from_str_value(s: &str) -> Option<Self> {
        match s {
            "FLOW" => Some(Self::Flow),
            "CONTAINS" => Some(Self::Contains),
            "CROSS_BRANCH_DEP" => Some(Self::CrossBranchDep),
            _ => None,
        }
    }

    /// Return the string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Flow => "FLOW",
            Self::Contains => "CONTAINS",
            Self::CrossBranchDep => "CROSS_BRANCH_DEP",
        }
    }
}

/// Edge layer binding — ties an edge to a spec entity/transition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeLayerBinding {
    /// Spec file name.
    pub spec: String,
    /// Entity name.
    pub entity: String,
    /// Transition name.
    pub transition: String,
}

/// An edge in the property graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    /// Unique edge identifier.
    pub id: String,
    /// Edge type.
    pub edge_type: String,
    /// Source node ID.
    pub from_id: String,
    /// Target node ID.
    pub to_id: String,
    /// Action label (for FLOW edges).
    pub action: Option<String>,
    /// Concurrency mode.
    pub concurrency: Option<String>,
    /// Branch ID (groups co-firing parallel edges).
    pub branch_id: Option<String>,
    /// Edge layer binding.
    pub layer_binding: Option<EdgeLayerBinding>,
    /// Creation timestamp.
    pub timestamp: String,
    /// Whether the edge has been removed.
    pub removed: bool,
}

// ---------------------------------------------------------------------------
// PropertyGraph
// ---------------------------------------------------------------------------

/// The in-memory property graph store. Event-sourced from the event log.
///
/// Supports lazy subgraph loading and confidence-aware traversal.
pub struct PropertyGraph {
    /// All nodes by ID.
    nodes: BTreeMap<String, Node>,
    /// All edges by ID.
    edges: BTreeMap<String, Edge>,
    /// Children index: parent_id → set of child node IDs.
    children: BTreeMap<String, BTreeSet<String>>,
    /// Adjacency index: (node_id, edge_type_str) → set of edge IDs.
    adjacency: BTreeMap<(String, String), BTreeSet<String>>,
    /// Confidence threshold for subgraph loading.
    confidence_threshold: f64,
}

impl Default for PropertyGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl PropertyGraph {
    /// Create a new empty property graph.
    pub fn new() -> Self {
        Self {
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
            children: BTreeMap::new(),
            adjacency: BTreeMap::new(),
            confidence_threshold: DEFAULT_CONFIDENCE_THRESHOLD,
        }
    }

    /// Set the confidence threshold for subgraph loading.
    pub fn set_confidence_threshold(&mut self, threshold: f64) {
        debug_assert!((0.0..=1.0).contains(&threshold));
        self.confidence_threshold = threshold;
    }

    /// Apply an event to update the graph state.
    ///
    /// Returns any events emitted as side-effects (e.g. confidence propagation).
    ///
    /// # Errors
    ///
    /// Returns `PropertyGraphError` if the event violates graph invariants
    /// (e.g., cyclic containment, parent already set).
    pub fn apply_event(&mut self, event: &Event) -> Result<Vec<Event>, PropertyGraphError> {
        let mut emitted = Vec::new();
        match event {
            Event::NodeCreated {
                id,
                parent_id,
                layer,
                node_type,
                timestamp,
            } => {
                let node = Node {
                    id: id.clone(),
                    parent_id: parent_id.clone(),
                    layer: layer.clone(),
                    node_type: node_type.clone(),
                    confidence: 1.0,
                    loaded: false,
                    subgraph_ref: None,
                    impl_refs: Vec::new(),
                    probe_bindings: Vec::new(),
                    data_shape_fields: Vec::new(),
                    layer_binding: None,
                    timestamp: timestamp.clone(),
                    removed: false,
                };
                self.nodes.insert(id.clone(), node);
                if let Some(pid) = parent_id {
                    self.children
                        .entry(pid.clone())
                        .or_default()
                        .insert(id.clone());
                }
            }
            Event::NodeRemoved { node_id, .. } => {
                if let Some(node) = self.nodes.get_mut(node_id) {
                    node.removed = true;
                }
            }
            Event::ContainsRelAdded {
                parent_id,
                child_id,
            } => {
                // Check parent already set
                if let Some(child) = self.nodes.get(child_id) {
                    if let Some(ref current) = child.parent_id {
                        if current != parent_id {
                            return Err(PropertyGraphError::ParentAlreadySet {
                                node_id: child_id.clone(),
                                current_parent: current.clone(),
                            });
                        }
                    }
                }
                // Acyclicity check
                self.check_contains_acyclicity(parent_id, child_id)?;
                // Set parent on child
                if let Some(child) = self.nodes.get_mut(child_id) {
                    child.parent_id = Some(parent_id.clone());
                }
                self.children
                    .entry(parent_id.clone())
                    .or_default()
                    .insert(child_id.clone());
            }
            Event::EdgeCreated {
                id,
                from_id,
                to_id,
                edge_type,
                action,
                concurrency,
                branch_id,
                timestamp,
            } => {
                let edge = Edge {
                    id: id.clone(),
                    edge_type: edge_type.clone(),
                    from_id: from_id.clone(),
                    to_id: to_id.clone(),
                    action: action.clone(),
                    concurrency: concurrency.clone(),
                    branch_id: branch_id.clone(),
                    layer_binding: None,
                    timestamp: timestamp.clone(),
                    removed: false,
                };
                self.edges.insert(id.clone(), edge);
                self.adjacency
                    .entry((from_id.clone(), edge_type.clone()))
                    .or_default()
                    .insert(id.clone());
            }
            Event::EdgeRemoved { edge_id, .. } => {
                if let Some(edge) = self.edges.get_mut(edge_id) {
                    edge.removed = true;
                    let key = (edge.from_id.clone(), edge.edge_type.clone());
                    if let Some(set) = self.adjacency.get_mut(&key) {
                        set.remove(edge_id);
                    }
                }
            }
            Event::NodeDataShapeSet { node_id, fields } => {
                if let Some(node) = self.nodes.get_mut(node_id) {
                    node.data_shape_fields = fields.clone();
                }
            }
            Event::NodeProbeBindingSet {
                node_id,
                probe_id,
                assertion,
                state,
                reason,
            } => {
                if let Some(node) = self.nodes.get_mut(node_id) {
                    let binding = ProbeBinding {
                        probe_id: probe_id.clone(),
                        assertion: assertion.clone(),
                        state: state.clone(),
                        reason: reason.clone(),
                    };
                    if let Some(existing) = node
                        .probe_bindings
                        .iter_mut()
                        .find(|b| b.probe_id == *probe_id)
                    {
                        *existing = binding;
                    } else {
                        node.probe_bindings.push(binding);
                    }
                }
            }
            Event::NodeImplRefSet {
                node_id,
                impl_refs,
            } => {
                if let Some(node) = self.nodes.get_mut(node_id) {
                    node.impl_refs = impl_refs
                        .iter()
                        .filter_map(|v| serde_json::from_value(v.clone()).ok())
                        .collect();
                }
            }
            Event::NodeConfidenceSet {
                node_id,
                score,
                reason: _,
            } => {
                if let Some(node) = self.nodes.get_mut(node_id) {
                    node.confidence = *score;
                }
                // Propagate to loaded children only
                let child_ids: Vec<String> = self
                    .children
                    .get(node_id)
                    .map(|c| c.iter().cloned().collect())
                    .unwrap_or_default();
                let parent_effective = self.effective_confidence(node_id);
                for cid in child_ids {
                    if let Some(child) = self.nodes.get(&cid) {
                        // Only propagate to children that are loaded
                        if child.loaded {
                            let child_own = child.confidence;
                            let new_effective = child_own.min(parent_effective);
                            if (new_effective - child_own).abs() > f64::EPSILON {
                                emitted.push(Event::NodeConfidenceSet {
                                    node_id: cid.clone(),
                                    score: new_effective,
                                    reason: Some(format!(
                                        "propagated from parent {node_id}"
                                    )),
                                });
                            }
                        }
                    }
                }
            }
            Event::NodeLayerBound {
                node_id,
                spec,
                entity,
                state_or_action,
            } => {
                if let Some(node) = self.nodes.get_mut(node_id) {
                    node.layer_binding = Some(LayerBinding {
                        spec: spec.clone(),
                        entity: entity.clone(),
                        state: state_or_action.clone(),
                        action: None,
                    });
                }
            }
            Event::EdgeLayerBound {
                edge_id,
                spec,
                entity,
                transition,
            } => {
                if let Some(edge) = self.edges.get_mut(edge_id) {
                    edge.layer_binding = Some(EdgeLayerBinding {
                        spec: spec.clone(),
                        entity: entity.clone(),
                        transition: transition.clone(),
                    });
                }
            }
            _ => {}
        }
        Ok(emitted)
    }

    /// Load a node by ID (returns None if not found or removed).
    pub fn load_node(&self, node_id: &str) -> Option<&Node> {
        self.nodes.get(node_id).filter(|n| !n.removed)
    }

    /// Compute the effective confidence for a node.
    /// `effective = min(own, parent.effective_confidence)`
    pub fn effective_confidence(&self, node_id: &str) -> f64 {
        let node = match self.nodes.get(node_id) {
            Some(n) => n,
            None => return 0.0,
        };
        let own = node.confidence;
        match &node.parent_id {
            Some(pid) => own.min(self.effective_confidence(pid)),
            None => own,
        }
    }

    /// Load a subgraph — mark a node as loaded (children materialized).
    ///
    /// # Errors
    ///
    /// Returns `LowConfidence` if effective confidence is below threshold
    /// and `override_confidence` is false.
    pub fn load_subgraph(
        &mut self,
        node_id: &str,
        override_confidence: bool,
    ) -> Result<(), PropertyGraphError> {
        let effective = self.effective_confidence(node_id);
        if !override_confidence && effective < self.confidence_threshold {
            return Err(PropertyGraphError::LowConfidence {
                node_id: node_id.to_string(),
                confidence: effective,
                threshold: self.confidence_threshold,
            });
        }
        if let Some(node) = self.nodes.get_mut(node_id) {
            node.loaded = true;
        } else {
            return Err(PropertyGraphError::NodeNotFound(node_id.to_string()));
        }
        Ok(())
    }

    /// Get adjacent edges of a given type from a node.
    pub fn get_adjacent(&self, node_id: &str, edge_type: &str) -> Vec<&Edge> {
        let key = (node_id.to_string(), edge_type.to_string());
        match self.adjacency.get(&key) {
            Some(edge_ids) => edge_ids
                .iter()
                .filter_map(|eid| self.edges.get(eid))
                .filter(|e| !e.removed)
                .collect(),
            None => Vec::new(),
        }
    }

    /// Get the parent node of a node.
    pub fn get_parent(&self, node_id: &str) -> Option<&Node> {
        let node = self.nodes.get(node_id)?;
        let pid = node.parent_id.as_ref()?;
        self.nodes.get(pid).filter(|n| !n.removed)
    }

    /// Get all children of a node.
    pub fn get_children(&self, node_id: &str) -> Vec<&Node> {
        match self.children.get(node_id) {
            Some(child_ids) => child_ids
                .iter()
                .filter_map(|cid| self.nodes.get(cid))
                .filter(|n| !n.removed)
                .collect(),
            None => Vec::new(),
        }
    }

    /// Get all non-removed nodes.
    pub fn all_nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values().filter(|n| !n.removed)
    }

    /// Get all non-removed edges.
    pub fn all_edges(&self) -> impl Iterator<Item = &Edge> {
        self.edges.values().filter(|e| !e.removed)
    }

    /// Check if adding parent → child would create a CONTAINS cycle.
    fn check_contains_acyclicity(
        &self,
        parent_id: &str,
        child_id: &str,
    ) -> Result<(), PropertyGraphError> {
        let mut current = Some(parent_id.to_string());
        let mut path = vec![child_id.to_string(), parent_id.to_string()];
        while let Some(ref cid) = current {
            if cid == child_id {
                return Err(PropertyGraphError::CyclicContainment { path });
            }
            current = self
                .nodes
                .get(cid.as_str())
                .and_then(|n| n.parent_id.clone());
            if let Some(ref next) = current {
                path.push(next.clone());
            }
        }
        Ok(())
    }

    /// Serialize the graph to a deterministic JSON structure.
    /// Nodes sorted by id (BTreeMap iteration order), edges sorted by id.
    pub fn to_deterministic_json(&self) -> serde_json::Value {
        // BTreeMap guarantees sorted iteration by key
        let nodes: Vec<serde_json::Value> = self
            .nodes
            .values()
            .map(|n| serde_json::to_value(n).expect("node serialization is infallible for in-memory data"))
            .collect();
        let edges: Vec<serde_json::Value> = self
            .edges
            .values()
            .map(|e| serde_json::to_value(e).expect("edge serialization is infallible for in-memory data"))
            .collect();
        serde_json::json!({
            "edges": edges,
            "nodes": nodes,
        })
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_log::Event;

    fn node_created(id: &str, parent_id: Option<&str>) -> Event {
        Event::NodeCreated {
            id: id.to_string(),
            parent_id: parent_id.map(|s| s.to_string()),
            layer: "SERVICE".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn edge_created(id: &str, from: &str, to: &str, edge_type: &str) -> Event {
        Event::EdgeCreated {
            id: id.to_string(),
            from_id: from.to_string(),
            to_id: to.to_string(),
            edge_type: edge_type.to_string(),
            action: None,
            concurrency: None,
            branch_id: None,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn contains_rel(parent: &str, child: &str) -> Event {
        Event::ContainsRelAdded {
            parent_id: parent.to_string(),
            child_id: child.to_string(),
        }
    }

    fn confidence_set(node_id: &str, score: f64) -> Event {
        Event::NodeConfidenceSet {
            node_id: node_id.to_string(),
            score,
            reason: None,
        }
    }

    #[test]
    fn test_node_creation_and_parent_id() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("P", None)).ok();
        graph.apply_event(&node_created("C", None)).ok();
        graph.apply_event(&contains_rel("P", "C")).ok();

        let child = graph.load_node("C").expect("child must exist");
        assert_eq!(child.parent_id.as_deref(), Some("P"));

        // Re-parenting to a different node must be rejected
        graph.apply_event(&node_created("Q", None)).ok();
        let result = graph.apply_event(&contains_rel("Q", "C"));
        assert!(matches!(
            result,
            Err(PropertyGraphError::ParentAlreadySet { .. })
        ));
    }

    #[test]
    fn test_lazy_loading() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("S", None)).ok();
        graph.apply_event(&node_created("C1", None)).ok();
        graph.apply_event(&node_created("C2", None)).ok();
        graph.apply_event(&contains_rel("S", "C1")).ok();
        graph.apply_event(&contains_rel("S", "C2")).ok();

        assert!(!graph.load_node("S").expect("S").loaded);
        graph.load_subgraph("S", false).ok();
        assert!(graph.load_node("S").expect("S").loaded);
        assert!(!graph.load_node("C1").expect("C1").loaded);
        assert!(!graph.load_node("C2").expect("C2").loaded);

        graph.load_subgraph("C1", false).ok();
        assert!(graph.load_node("C1").expect("C1").loaded);
    }

    #[test]
    fn test_confidence_propagation_loaded_children() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("P", None)).ok();
        graph.apply_event(&confidence_set("P", 0.9)).ok();
        graph.apply_event(&node_created("C", None)).ok();
        graph.apply_event(&contains_rel("P", "C")).ok();
        graph.apply_event(&confidence_set("C", 0.8)).ok();
        // Mark C as loaded so propagation works
        graph.load_subgraph("P", false).ok();
        graph.load_subgraph("C", false).ok();

        assert!((graph.effective_confidence("C") - 0.8).abs() < f64::EPSILON);

        let emitted = graph.apply_event(&confidence_set("P", 0.3)).expect("ok");
        assert!(
            emitted.iter().any(|e| matches!(e,
                Event::NodeConfidenceSet { node_id, score, .. }
                if node_id == "C" && (*score - 0.3).abs() < f64::EPSILON
            )),
            "expected propagation event for C, got: {emitted:?}"
        );
        assert!((graph.effective_confidence("C") - 0.3).abs() < f64::EPSILON);
    }

    #[test]
    fn test_confidence_propagation_unloaded_lazy() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("P", None)).ok();
        graph.apply_event(&confidence_set("P", 0.5)).ok();
        graph.apply_event(&node_created("C", None)).ok();
        graph.apply_event(&contains_rel("P", "C")).ok();
        graph.apply_event(&confidence_set("C", 0.9)).ok();

        // C is NOT loaded. Drop parent confidence.
        let emitted = graph.apply_event(&confidence_set("P", 0.2)).expect("ok");
        let has_c_event = emitted.iter().any(|e| matches!(e,
            Event::NodeConfidenceSet { node_id, .. } if node_id == "C"
        ));
        assert!(!has_c_event, "C should not receive propagation when unloaded");

        // Load P's subgraph. C's effective confidence computed lazily.
        graph.set_confidence_threshold(0.0);
        graph.load_subgraph("P", true).ok();
        assert!(
            (graph.effective_confidence("C") - 0.2).abs() < f64::EPSILON,
            "expected 0.2, got {}",
            graph.effective_confidence("C")
        );
    }

    #[test]
    fn test_low_confidence_boundary() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("N", None)).ok();
        graph.apply_event(&confidence_set("N", 0.3)).ok();

        let result = graph.load_subgraph("N", false);
        assert!(matches!(
            result,
            Err(PropertyGraphError::LowConfidence {
                confidence,
                threshold,
                ..
            }) if (confidence - 0.3).abs() < f64::EPSILON
               && (threshold - 0.5).abs() < f64::EPSILON
        ));

        graph.load_subgraph("N", true).expect("override must succeed");
        assert!(graph.load_node("N").expect("N").loaded);
    }

    #[test]
    fn test_contains_acyclicity() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("P", None)).ok();
        graph.apply_event(&node_created("C", None)).ok();
        graph.apply_event(&contains_rel("P", "C")).ok();

        let result = graph.apply_event(&contains_rel("C", "P"));
        assert!(matches!(
            result,
            Err(PropertyGraphError::CyclicContainment { .. })
        ));
    }

    #[test]
    fn test_flow_cycles_allowed() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("A", None)).ok();
        graph.apply_event(&node_created("B", None)).ok();
        graph.apply_event(&edge_created("e1", "A", "B", "FLOW")).ok();
        graph.apply_event(&edge_created("e2", "B", "A", "FLOW")).ok();

        let a_adj = graph.get_adjacent("A", "FLOW");
        assert_eq!(a_adj.len(), 1);
        assert_eq!(a_adj[0].to_id, "B");

        let b_adj = graph.get_adjacent("B", "FLOW");
        assert_eq!(b_adj.len(), 1);
        assert_eq!(b_adj[0].to_id, "A");
    }

    #[test]
    fn test_cross_branch_dep_edges() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("X", None)).ok();
        graph.apply_event(&node_created("Y", None)).ok();
        graph
            .apply_event(&Event::EdgeCreated {
                id: "e1".to_string(),
                from_id: "X".to_string(),
                to_id: "Y".to_string(),
                edge_type: "CROSS_BRANCH_DEP".to_string(),
                action: None,
                concurrency: None,
                branch_id: Some("branch-1".to_string()),
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            })
            .ok();

        let adj = graph.get_adjacent("X", "CROSS_BRANCH_DEP");
        assert_eq!(adj.len(), 1);
        assert_eq!(adj[0].to_id, "Y");
    }

    #[test]
    fn test_probe_binding_state() {
        let mut graph = PropertyGraph::new();
        graph.apply_event(&node_created("N", None)).ok();
        graph
            .apply_event(&Event::NodeProbeBindingSet {
                node_id: "N".to_string(),
                probe_id: "p1".to_string(),
                assertion: serde_json::json!({"sum": "> 0"}),
                state: "pending".to_string(),
                reason: Some("failed schema".to_string()),
            })
            .ok();

        let node = graph.load_node("N").expect("N");
        assert_eq!(node.probe_bindings.len(), 1);
        assert_eq!(node.probe_bindings[0].state, "pending");
        assert_eq!(
            node.probe_bindings[0].reason.as_deref(),
            Some("failed schema")
        );
    }

    #[test]
    fn test_replay_determinism() {
        let events: Vec<Event> = vec![
            node_created("n1", None),
            node_created("n2", None),
            node_created("n3", None),
            node_created("n4", None),
            node_created("n5", None),
            edge_created("e1", "n1", "n2", "FLOW"),
            edge_created("e2", "n2", "n3", "FLOW"),
            edge_created("e3", "n3", "n4", "FLOW"),
            edge_created("e4", "n4", "n5", "CONTAINS"),
            confidence_set("n1", 0.9),
            confidence_set("n2", 0.8),
            confidence_set("n3", 0.7),
            confidence_set("n4", 0.6),
            confidence_set("n5", 0.5),
            contains_rel("n1", "n2"),
            contains_rel("n1", "n3"),
            contains_rel("n2", "n4"),
            contains_rel("n2", "n5"),
            Event::NodeDataShapeSet {
                node_id: "n1".to_string(),
                fields: vec![serde_json::json!({"name": "status", "type": "string"})],
            },
            Event::NodeDataShapeSet {
                node_id: "n2".to_string(),
                fields: vec![serde_json::json!({"name": "count", "type": "int"})],
            },
            Event::NodeDataShapeSet {
                node_id: "n3".to_string(),
                fields: vec![],
            },
            Event::NodeProbeBindingSet {
                node_id: "n1".to_string(),
                probe_id: "p1".to_string(),
                assertion: serde_json::json!({}),
                state: "active".to_string(),
                reason: None,
            },
            Event::NodeProbeBindingSet {
                node_id: "n2".to_string(),
                probe_id: "p2".to_string(),
                assertion: serde_json::json!({}),
                state: "pending".to_string(),
                reason: Some("test".to_string()),
            },
            Event::NodeProbeBindingSet {
                node_id: "n3".to_string(),
                probe_id: "p3".to_string(),
                assertion: serde_json::json!({}),
                state: "active".to_string(),
                reason: None,
            },
            Event::NodeLayerBound {
                node_id: "n1".to_string(),
                spec: "evolution.ioa.toml".to_string(),
                entity: "EvolutionRecord".to_string(),
                state_or_action: Some("Open".to_string()),
            },
            Event::NodeLayerBound {
                node_id: "n2".to_string(),
                spec: "evolution.ioa.toml".to_string(),
                entity: "EvolutionRecord".to_string(),
                state_or_action: Some("Resolved".to_string()),
            },
            Event::NodeLayerBound {
                node_id: "n3".to_string(),
                spec: "jit.ioa.toml".to_string(),
                entity: "TransitionTable".to_string(),
                state_or_action: None,
            },
            Event::NodeImplRefSet {
                node_id: "n1".to_string(),
                impl_refs: vec![serde_json::json!({"file": "records.rs", "line": 61, "function": "RecordStatus", "blob_hash": "abc123"})],
            },
            Event::NodeImplRefSet {
                node_id: "n2".to_string(),
                impl_refs: vec![serde_json::json!({"file": "records.rs", "line": 79, "function": "ObservationRecord", "blob_hash": "def456"})],
            },
            Event::NodeImplRefSet {
                node_id: "n3".to_string(),
                impl_refs: vec![],
            },
        ];
        assert_eq!(events.len(), 30);

        let mut graph1 = PropertyGraph::new();
        for e in &events {
            let _ = graph1.apply_event(e);
        }
        let json1 = serde_json::to_string(&graph1.to_deterministic_json())
            .expect("serialize");

        let mut graph2 = PropertyGraph::new();
        for e in &events {
            let _ = graph2.apply_event(e);
        }
        let json2 = serde_json::to_string(&graph2.to_deterministic_json())
            .expect("serialize");

        assert_eq!(json1, json2, "replay must produce identical JSON output");
    }
}
