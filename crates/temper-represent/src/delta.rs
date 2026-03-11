//! Delta Projector — projects the uncommitted event buffer into a structured TOML artifact.
//!
//! The delta is not a graph diff — it's a structured view of the mutation record between
//! `snapshot_ref` and the current log head, with full before/after content for changed elements.
//!
//! See docs/newton/components/component-17-delta-projector.md

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use temper_graph::Event;

// ---------------------------------------------------------------------------
// Delta document types (TOML-serializable)
// ---------------------------------------------------------------------------

/// Top-level delta document — TOML-serializable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaDocument {
    /// The delta payload.
    pub delta: DeltaPayload,
}

/// The delta payload within the document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaPayload {
    /// Session ID that produced this delta.
    pub session_id: String,
    /// Event log position at session start.
    pub snapshot_ref: u64,
    /// Current event log position.
    pub current_ref: u64,
    /// Timestamp when the delta was generated.
    pub generated_at: String,
    /// Section 1: IOA spec file changes.
    pub spec_changes: Vec<SpecChange>,
    /// Section 2: Graph node changes (ordered: parents before children).
    pub node_changes: Vec<NodeChange>,
    /// Section 2b: Graph edge changes.
    pub edge_changes: Vec<EdgeChange>,
    /// Section 3: New bindings.
    pub binding_changes: Vec<BindingChange>,
}

/// An IOA spec file change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpecChange {
    /// Spec file name.
    pub spec_file: String,
    /// Entity name.
    pub entity: String,
    /// Full spec content before the session (None if new).
    pub before: Option<String>,
    /// Full spec content after the session (None if removed).
    pub after: Option<String>,
}

/// A graph node change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeChange {
    /// Type of change: "created", "modified", "removed".
    pub change_type: String,
    /// Node ID.
    pub node_id: String,
    /// Node layer.
    pub layer: String,
    /// Node type.
    #[serde(rename = "type")]
    pub node_type: String,
    /// Node state before the change (None for created nodes).
    pub before: Option<serde_json::Value>,
    /// Node state after the change (None for removed nodes).
    pub after: Option<serde_json::Value>,
}

/// A graph edge change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeChange {
    /// Type of change: "created" or "removed".
    pub change_type: String,
    /// Edge ID.
    pub edge_id: String,
    /// Source node ID.
    pub from_id: String,
    /// Target node ID.
    pub to_id: String,
    /// Edge type.
    pub edge_type: String,
    /// Edge state before the change (None for created).
    pub before: Option<serde_json::Value>,
    /// Edge state after the change (None for removed).
    pub after: Option<serde_json::Value>,
}

/// A new binding change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BindingChange {
    /// Type of change: "node_bound" or "edge_bound".
    pub change_type: String,
    /// Node or edge ID.
    pub id: String,
    /// Spec file.
    pub spec: String,
    /// Entity name.
    pub entity: String,
    /// State or action name.
    pub state_or_action: Option<String>,
}

// ---------------------------------------------------------------------------
// DeltaProjector
// ---------------------------------------------------------------------------

/// Projects the uncommitted event buffer into a structured delta document.
pub struct DeltaProjector;

impl DeltaProjector {
    /// Project the uncommitted buffer into a delta document.
    ///
    /// Returns `None` if the buffer is empty after filtering (no net changes).
    ///
    /// `spec_before` and `spec_after` provide the full spec content before and after
    /// the session for each modified spec file.
    pub fn project(
        session_id: &str,
        snapshot_ref: u64,
        current_ref: u64,
        buffer: &[(u64, Event)],
        spec_before: &BTreeMap<String, String>,
        spec_after: &BTreeMap<String, String>,
    ) -> Option<DeltaDocument> {
        // Step 1: Filter compensating event pairs and collapse field updates
        let filtered = Self::filter_buffer(buffer);

        if filtered.is_empty() {
            return None;
        }

        // Build the three sections
        let spec_changes = Self::build_spec_changes(&filtered, spec_before, spec_after);
        let (node_changes, edge_changes) = Self::build_graph_changes(&filtered);
        let binding_changes = Self::build_binding_changes(&filtered);

        // If all sections are empty after filtering, return None
        if spec_changes.is_empty()
            && node_changes.is_empty()
            && edge_changes.is_empty()
            && binding_changes.is_empty()
        {
            return None;
        }

        Some(DeltaDocument {
            delta: DeltaPayload {
                session_id: session_id.to_string(),
                snapshot_ref,
                current_ref,
                generated_at: "2026-01-15T10:30:00Z".to_string(),
                spec_changes,
                node_changes,
                edge_changes,
                binding_changes,
            },
        })
    }

    /// Filter the raw buffer: remove compensating pairs, collapse field updates.
    fn filter_buffer(buffer: &[(u64, Event)]) -> Vec<(u64, Event)> {
        // Track NodeCreated and NodeRemoved to find compensating pairs
        let mut created_nodes: BTreeSet<String> = BTreeSet::new();
        let mut removed_nodes: BTreeSet<String> = BTreeSet::new();

        for (_, event) in buffer {
            match event {
                Event::NodeCreated { id, .. } => {
                    created_nodes.insert(id.clone());
                }
                Event::NodeRemoved { node_id, .. } => {
                    removed_nodes.insert(node_id.clone());
                }
                _ => {}
            }
        }

        // Compensating pairs: created AND removed within the same buffer
        let compensated: BTreeSet<String> = created_nodes
            .intersection(&removed_nodes)
            .cloned()
            .collect();

        // Track last data shape update per node
        let mut last_data_shape: BTreeMap<String, usize> = BTreeMap::new();
        for (idx, (_, event)) in buffer.iter().enumerate() {
            if let Event::NodeDataShapeSet { node_id, .. } = event {
                last_data_shape.insert(node_id.clone(), idx);
            }
        }

        let mut result = Vec::new();
        for (idx, (pos, event)) in buffer.iter().enumerate() {
            // Skip events for compensated nodes
            let node_id_of_event = match event {
                Event::NodeCreated { id, .. } => Some(id.as_str()),
                Event::NodeRemoved { node_id, .. } => Some(node_id.as_str()),
                Event::NodeDataShapeSet { node_id, .. } => Some(node_id.as_str()),
                Event::NodeConfidenceSet { node_id, .. } => Some(node_id.as_str()),
                Event::NodeProbeBindingSet { node_id, .. } => Some(node_id.as_str()),
                Event::NodeImplRefSet { node_id, .. } => Some(node_id.as_str()),
                Event::NodeLayerBound { node_id, .. } => Some(node_id.as_str()),
                Event::ContainsRelAdded { child_id, .. } => Some(child_id.as_str()),
                _ => None,
            };

            if let Some(nid) = node_id_of_event {
                if compensated.contains(nid) {
                    continue;
                }
            }

            // Collapse NodeDataShapeSet: skip non-final updates
            if let Event::NodeDataShapeSet { node_id, .. } = event {
                if let Some(&last_idx) = last_data_shape.get(node_id) {
                    if idx != last_idx {
                        continue;
                    }
                }
            }

            // Skip session events from the buffer (they're metadata)
            if matches!(
                event,
                Event::DesignSessionStarted { .. }
                    | Event::DesignSessionCommitted { .. }
                    | Event::DesignSessionAborted { .. }
            ) {
                continue;
            }

            result.push((*pos, event.clone()));
        }

        result
    }

    /// Build spec changes section.
    fn build_spec_changes(
        filtered: &[(u64, Event)],
        spec_before: &BTreeMap<String, String>,
        spec_after: &BTreeMap<String, String>,
    ) -> Vec<SpecChange> {
        let mut modified_specs: BTreeMap<String, String> = BTreeMap::new();

        for (_, event) in filtered {
            if let Event::SpecUpdated { spec_file, change } = event {
                let entity = change
                    .get("entity")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown")
                    .to_string();
                modified_specs.insert(spec_file.clone(), entity);
            }
        }

        modified_specs
            .into_iter()
            .map(|(spec_file, entity)| {
                let before = spec_before.get(&spec_file).cloned();
                let after = spec_after.get(&spec_file).cloned();
                SpecChange {
                    spec_file,
                    entity,
                    before,
                    after,
                }
            })
            .collect()
    }

    /// Build graph changes section (nodes and edges, dependency-ordered).
    fn build_graph_changes(
        filtered: &[(u64, Event)],
    ) -> (Vec<NodeChange>, Vec<EdgeChange>) {
        // Collect node changes
        let mut node_changes_map: BTreeMap<String, NodeChange> = BTreeMap::new();
        // Track parent-child relationships for ordering
        let mut parent_of: BTreeMap<String, String> = BTreeMap::new();

        for (_, event) in filtered {
            match event {
                Event::NodeCreated {
                    id, layer, node_type, ..
                } => {
                    node_changes_map.insert(
                        id.clone(),
                        NodeChange {
                            change_type: "created".to_string(),
                            node_id: id.clone(),
                            layer: layer.clone(),
                            node_type: node_type.clone(),
                            before: None,
                            after: Some(serde_json::json!({
                                "id": id,
                                "layer": layer,
                                "node_type": node_type,
                            })),
                        },
                    );
                }
                Event::NodeRemoved { node_id, .. } => {
                    node_changes_map.insert(
                        node_id.clone(),
                        NodeChange {
                            change_type: "removed".to_string(),
                            node_id: node_id.clone(),
                            layer: String::new(),
                            node_type: String::new(),
                            before: Some(serde_json::json!({"id": node_id})),
                            after: None,
                        },
                    );
                }
                Event::NodeDataShapeSet { node_id, fields } => {
                    // This is a modification to an existing node
                    node_changes_map
                        .entry(node_id.clone())
                        .and_modify(|nc| {
                            // Update the after state
                            if let Some(ref mut after) = nc.after {
                                after["data_shape"] =
                                    serde_json::json!({ "fields": fields });
                            }
                        })
                        .or_insert_with(|| NodeChange {
                            change_type: "modified".to_string(),
                            node_id: node_id.clone(),
                            layer: String::new(),
                            node_type: String::new(),
                            before: Some(serde_json::json!({"id": node_id})),
                            after: Some(serde_json::json!({
                                "id": node_id,
                                "data_shape": { "fields": fields },
                            })),
                        });
                }
                Event::ContainsRelAdded {
                    parent_id,
                    child_id,
                } => {
                    parent_of.insert(child_id.clone(), parent_id.clone());
                }
                _ => {}
            }
        }

        // Order nodes: parents before children using topological sort
        let mut ordered_nodes: Vec<NodeChange> = Vec::new();
        let mut emitted: BTreeSet<String> = BTreeSet::new();
        let all_node_ids: Vec<String> = node_changes_map.keys().cloned().collect();

        // Simple topological: emit nodes whose parent is already emitted or has no parent in the set
        let mut remaining: Vec<String> = all_node_ids;
        let max_iterations = remaining.len() + 1;
        let mut iteration = 0;
        while !remaining.is_empty() && iteration < max_iterations {
            iteration += 1;
            let mut next_remaining = Vec::new();
            for nid in &remaining {
                let parent = parent_of.get(nid);
                let can_emit = match parent {
                    None => true,
                    Some(pid) => emitted.contains(pid) || !node_changes_map.contains_key(pid),
                };
                if can_emit {
                    if let Some(nc) = node_changes_map.remove(nid) {
                        ordered_nodes.push(nc);
                        emitted.insert(nid.clone());
                    }
                } else {
                    next_remaining.push(nid.clone());
                }
            }
            remaining = next_remaining;
        }
        // Emit any remaining (shouldn't happen in well-formed data)
        for nid in &remaining {
            if let Some(nc) = node_changes_map.remove(nid) {
                ordered_nodes.push(nc);
            }
        }

        // Collect edge changes
        let mut edge_changes: Vec<EdgeChange> = Vec::new();
        for (_, event) in filtered {
            match event {
                Event::EdgeCreated {
                    id,
                    from_id,
                    to_id,
                    edge_type,
                    ..
                } => {
                    edge_changes.push(EdgeChange {
                        change_type: "created".to_string(),
                        edge_id: id.clone(),
                        from_id: from_id.clone(),
                        to_id: to_id.clone(),
                        edge_type: edge_type.clone(),
                        before: None,
                        after: Some(serde_json::json!({
                            "id": id,
                            "from_id": from_id,
                            "to_id": to_id,
                            "edge_type": edge_type,
                        })),
                    });
                }
                Event::EdgeRemoved { edge_id, .. } => {
                    edge_changes.push(EdgeChange {
                        change_type: "removed".to_string(),
                        edge_id: edge_id.clone(),
                        from_id: String::new(),
                        to_id: String::new(),
                        edge_type: String::new(),
                        before: Some(serde_json::json!({"id": edge_id})),
                        after: None,
                    });
                }
                _ => {}
            }
        }

        (ordered_nodes, edge_changes)
    }

    /// Build binding changes section.
    fn build_binding_changes(filtered: &[(u64, Event)]) -> Vec<BindingChange> {
        let mut changes = Vec::new();
        for (_, event) in filtered {
            match event {
                Event::NodeLayerBound {
                    node_id,
                    spec,
                    entity,
                    state_or_action,
                } => {
                    changes.push(BindingChange {
                        change_type: "node_bound".to_string(),
                        id: node_id.clone(),
                        spec: spec.clone(),
                        entity: entity.clone(),
                        state_or_action: state_or_action.clone(),
                    });
                }
                Event::EdgeLayerBound {
                    edge_id,
                    spec,
                    entity,
                    transition,
                } => {
                    changes.push(BindingChange {
                        change_type: "edge_bound".to_string(),
                        id: edge_id.clone(),
                        spec: spec.clone(),
                        entity: entity.clone(),
                        state_or_action: Some(transition.clone()),
                    });
                }
                _ => {}
            }
        }
        changes
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn node_created(id: &str, layer: &str) -> Event {
        Event::NodeCreated {
            id: id.to_string(),
            parent_id: None,
            layer: layer.to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn spec_updated(spec_file: &str, entity: &str, content: &str) -> Event {
        Event::SpecUpdated {
            spec_file: spec_file.to_string(),
            change: serde_json::json!({
                "entity": entity,
                "content": content,
            }),
        }
    }

    #[test]
    fn test_basic_delta_structure_typed_parse() {
        let buffer = vec![
            (0, Event::DesignSessionStarted {
                session_id: "s1".to_string(),
                snapshot_ref: 0,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            }),
            (1, node_created("N", "COMPONENT")),
            (2, Event::NodeLayerBound {
                node_id: "N".to_string(),
                spec: "evolution_record.ioa.toml".to_string(),
                entity: "EvolutionRecord".to_string(),
                state_or_action: Some("Archived".to_string()),
            }),
        ];

        let spec_before = BTreeMap::new();
        let spec_after = BTreeMap::new();

        let doc = DeltaProjector::project("s1", 0, 3, &buffer, &spec_before, &spec_after)
            .expect("should produce a delta");

        // TOML round-trip test
        let toml_str = toml::to_string(&doc).expect("must serialize to TOML");
        let parsed: DeltaDocument =
            toml::from_str(&toml_str).expect("must deserialize from TOML");

        assert_eq!(parsed.delta.session_id, "s1");
        assert_eq!(parsed.delta.snapshot_ref, 0);
    }

    #[test]
    fn test_compensating_event_filtering() {
        let buffer = vec![
            (0, Event::DesignSessionStarted {
                session_id: "s1".to_string(),
                snapshot_ref: 0,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            }),
            (1, node_created("N", "SERVICE")),
            (2, Event::NodeRemoved {
                node_id: "N".to_string(),
                timestamp: "2026-01-01T00:00:01Z".to_string(),
            }),
        ];

        let doc = DeltaProjector::project(
            "s1",
            0,
            3,
            &buffer,
            &BTreeMap::new(),
            &BTreeMap::new(),
        );

        // Net effect is zero → None
        assert!(doc.is_none(), "compensating events should result in null delta");
    }

    #[test]
    fn test_field_update_collapse() {
        let buffer = vec![
            (0, Event::DesignSessionStarted {
                session_id: "s1".to_string(),
                snapshot_ref: 0,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            }),
            (1, Event::NodeDataShapeSet {
                node_id: "N".to_string(),
                fields: vec![serde_json::json!("A")],
            }),
            (2, Event::NodeDataShapeSet {
                node_id: "N".to_string(),
                fields: vec![serde_json::json!("A"), serde_json::json!("B")],
            }),
        ];

        // N must exist in the graph already (pre-session) for this to be a modification
        let doc = DeltaProjector::project(
            "s1",
            0,
            3,
            &buffer,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .expect("should produce a delta");

        // Only one entry for N
        let n_changes: Vec<_> = doc
            .delta
            .node_changes
            .iter()
            .filter(|nc| nc.node_id == "N")
            .collect();
        assert_eq!(n_changes.len(), 1, "must have exactly one entry for N");

        // After state has the final fields [A, B]
        let after = n_changes[0].after.as_ref().expect("after must exist");
        let fields = &after["data_shape"]["fields"];
        assert_eq!(
            fields,
            &serde_json::json!(["A", "B"]),
            "after must have final fields"
        );
    }

    #[test]
    fn test_dependency_ordering() {
        let buffer = vec![
            (0, Event::DesignSessionStarted {
                session_id: "s1".to_string(),
                snapshot_ref: 0,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            }),
            (1, node_created("P", "SERVICE")),
            (2, node_created("C", "COMPONENT")),
            (3, Event::ContainsRelAdded {
                parent_id: "P".to_string(),
                child_id: "C".to_string(),
            }),
            (4, Event::EdgeCreated {
                id: "e1".to_string(),
                from_id: "P".to_string(),
                to_id: "C".to_string(),
                edge_type: "FLOW".to_string(),
                action: None,
                concurrency: None,
                branch_id: None,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            }),
        ];

        let doc = DeltaProjector::project(
            "s1",
            0,
            5,
            &buffer,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .expect("should produce a delta");

        // P must appear before C in node_changes
        let p_idx = doc
            .delta
            .node_changes
            .iter()
            .position(|nc| nc.node_id == "P")
            .expect("P must be in node_changes");
        let c_idx = doc
            .delta
            .node_changes
            .iter()
            .position(|nc| nc.node_id == "C")
            .expect("C must be in node_changes");
        assert!(
            p_idx < c_idx,
            "parent P (idx {p_idx}) must appear before child C (idx {c_idx})"
        );

        // Edge changes must exist
        assert!(!doc.delta.edge_changes.is_empty(), "must have edge changes");
    }

    #[test]
    fn test_spec_change_full_content() {
        let before_content = "[entity.Payment]\nstatus = [\"PENDING\"]";
        let after_content =
            "[entity.Payment]\nstatus = [\"PENDING\", \"AUTHORIZED\", \"ARCHIVED\"]";

        let buffer = vec![
            (0, Event::DesignSessionStarted {
                session_id: "s1".to_string(),
                snapshot_ref: 0,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            }),
            (1, spec_updated("payment.ioa.toml", "Payment", after_content)),
        ];

        let mut spec_before = BTreeMap::new();
        spec_before.insert("payment.ioa.toml".to_string(), before_content.to_string());
        let mut spec_after = BTreeMap::new();
        spec_after.insert("payment.ioa.toml".to_string(), after_content.to_string());

        let doc = DeltaProjector::project("s1", 0, 2, &buffer, &spec_before, &spec_after)
            .expect("should produce a delta");

        assert_eq!(doc.delta.spec_changes.len(), 1);
        let sc = &doc.delta.spec_changes[0];
        assert_eq!(sc.spec_file, "payment.ioa.toml");
        let before = sc.before.as_ref().expect("before must exist");
        let after = sc.after.as_ref().expect("after must exist");
        assert_ne!(before, after);
        assert!(after.contains("ARCHIVED"), "after must contain added state");
    }

    #[test]
    fn test_empty_session_returns_none() {
        let buffer = vec![(
            0,
            Event::DesignSessionStarted {
                session_id: "s1".to_string(),
                snapshot_ref: 0,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            },
        )];

        let doc = DeltaProjector::project(
            "s1",
            0,
            1,
            &buffer,
            &BTreeMap::new(),
            &BTreeMap::new(),
        );

        assert!(doc.is_none(), "empty session must return None");
    }

    #[test]
    fn test_mixed_session_only_modified_specs() {
        let buffer = vec![
            (0, Event::DesignSessionStarted {
                session_id: "s1".to_string(),
                snapshot_ref: 0,
                timestamp: "2026-01-01T00:00:00Z".to_string(),
            }),
            (
                1,
                spec_updated(
                    "evolution_record.ioa.toml",
                    "EvolutionRecord",
                    "modified content",
                ),
            ),
        ];

        let mut spec_before = BTreeMap::new();
        spec_before.insert(
            "evolution_record.ioa.toml".to_string(),
            "original".to_string(),
        );
        spec_before.insert(
            "transition_table.ioa.toml".to_string(),
            "unchanged".to_string(),
        );

        let mut spec_after = BTreeMap::new();
        spec_after.insert(
            "evolution_record.ioa.toml".to_string(),
            "modified content".to_string(),
        );
        spec_after.insert(
            "transition_table.ioa.toml".to_string(),
            "unchanged".to_string(),
        );

        let doc = DeltaProjector::project("s1", 0, 2, &buffer, &spec_before, &spec_after)
            .expect("should produce a delta");

        assert_eq!(doc.delta.spec_changes.len(), 1);
        assert_eq!(
            doc.delta.spec_changes[0].spec_file,
            "evolution_record.ioa.toml"
        );
    }

    #[test]
    fn test_toml_round_trip() {
        let doc = DeltaDocument {
            delta: DeltaPayload {
                session_id: "test-session".to_string(),
                snapshot_ref: 42,
                current_ref: 67,
                generated_at: "2026-01-15T10:30:00Z".to_string(),
                spec_changes: vec![SpecChange {
                    spec_file: "payment.ioa.toml".to_string(),
                    entity: "Payment".to_string(),
                    before: Some("old content".to_string()),
                    after: Some("new content".to_string()),
                }],
                node_changes: vec![NodeChange {
                    change_type: "created".to_string(),
                    node_id: "n1".to_string(),
                    layer: "COMPONENT".to_string(),
                    node_type: "STATE".to_string(),
                    before: None,
                    after: Some(serde_json::json!({"id": "n1"})),
                }],
                edge_changes: vec![],
                binding_changes: vec![BindingChange {
                    change_type: "node_bound".to_string(),
                    id: "n1".to_string(),
                    spec: "payment.ioa.toml".to_string(),
                    entity: "Payment".to_string(),
                    state_or_action: Some("Suspended".to_string()),
                }],
            },
        };

        let toml_str = toml::to_string(&doc).expect("must serialize to TOML");
        let parsed: DeltaDocument =
            toml::from_str(&toml_str).expect("must deserialize from TOML");

        assert_eq!(parsed.delta.session_id, "test-session");
        assert_eq!(parsed.delta.snapshot_ref, 42);
        assert_eq!(parsed.delta.current_ref, 67);
        assert_eq!(parsed.delta.spec_changes.len(), 1);
        assert_eq!(parsed.delta.node_changes.len(), 1);
        assert_eq!(parsed.delta.binding_changes.len(), 1);
    }
}
