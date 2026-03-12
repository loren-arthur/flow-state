//! Append-only event log. See docs/newton/components/component-01-event-log.md

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

/// All events that can be appended to the log.
/// See component-01-event-log.md for the full catalog.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event_type")]
pub enum Event {
    // Property graph events
    NodeCreated { id: String, parent_id: Option<String>, layer: String, node_type: String, timestamp: String },
    NodeRemoved { node_id: String, timestamp: String },
    NodeDataShapeSet { node_id: String, fields: Vec<serde_json::Value> },
    NodeProbeBindingSet { node_id: String, probe_id: String, assertion: serde_json::Value, state: String, reason: Option<String> },
    NodeImplRefSet { node_id: String, impl_refs: Vec<serde_json::Value> },
    NodeConfidenceSet { node_id: String, score: f64, reason: Option<String> },
    EdgeCreated { id: String, from_id: String, to_id: String, edge_type: String, action: Option<String>, concurrency: Option<String>, branch_id: Option<String>, timestamp: String },
    EdgeRemoved { edge_id: String, timestamp: String },
    ContainsRelAdded { parent_id: String, child_id: String },
    NodeLayerBound { node_id: String, spec: String, entity: String, state_or_action: Option<String> },
    EdgeLayerBound { edge_id: String, spec: String, entity: String, transition: String },

    // Probe registry events
    ProbeRegistryUpdated { probe_id: String, kind: String, service: String, spec: serde_json::Value },
    ProbeRegistryRemoved { probe_id: String },

    // Provenance events
    ProvenanceEdgeAdded { edge_id: String, kind: String, from_node: String, to_node: String },
    ProvenanceEdgeRemoved { edge_id: String },

    // IOA spec events
    SpecUpdated { spec_file: String, change: serde_json::Value },

    // Session events
    DesignSessionStarted { session_id: String, snapshot_ref: u64, timestamp: String },
    DesignSessionCommitted { session_id: String, timestamp: String },
    DesignSessionAborted { session_id: String, timestamp: String },
}

impl Event {
    /// Primary node_id this event references, for secondary index.
    pub fn node_id(&self) -> Option<&str> {
        match self {
            Event::NodeCreated { id, .. } => Some(id),
            Event::NodeRemoved { node_id, .. } => Some(node_id),
            Event::NodeDataShapeSet { node_id, .. } => Some(node_id),
            Event::NodeProbeBindingSet { node_id, .. } => Some(node_id),
            Event::NodeImplRefSet { node_id, .. } => Some(node_id),
            Event::NodeConfidenceSet { node_id, .. } => Some(node_id),
            Event::ContainsRelAdded { child_id, .. } => Some(child_id),
            Event::NodeLayerBound { node_id, .. } => Some(node_id),
            _ => None,
        }
    }
}

/// Append-only event log with node-id secondary index.
/// See component-01-event-log.md for full spec.
#[derive(Debug)]
pub struct EventLog {
    events: Vec<(u64, Event)>,
    /// Secondary index: node_id → positions
    node_index: BTreeMap<String, Vec<u64>>,
}

#[derive(Debug, thiserror::Error)]
pub enum EventLogError {
    #[error("ordering violation: event references node_id '{node_id}' which has no prior NodeCreated")]
    OrderingViolation { node_id: String },
}

// Re-export for convenience
pub use Event as EventType;

impl EventLog {
    pub fn new() -> Self {
        Self {
            events: Vec::new(),
            node_index: BTreeMap::new(),
        }
    }

    /// Append an event, enforcing ordering constraints.
    /// Returns the position of the appended event.
    pub fn append(&mut self, event: Event) -> Result<u64, EventLogError> {
        // Ordering enforcement: events referencing a node_id must have a prior NodeCreated
        match &event {
            Event::NodeDataShapeSet { node_id, .. }
            | Event::NodeProbeBindingSet { node_id, .. }
            | Event::NodeImplRefSet { node_id, .. }
            | Event::NodeConfidenceSet { node_id, .. }
            | Event::NodeLayerBound { node_id, .. }
            | Event::NodeRemoved { node_id, .. } => {
                if !self.node_index.contains_key(node_id.as_str()) {
                    return Err(EventLogError::OrderingViolation { node_id: node_id.clone() });
                }
            }
            Event::ContainsRelAdded { parent_id, .. } => {
                if !self.node_index.contains_key(parent_id.as_str()) {
                    return Err(EventLogError::OrderingViolation { node_id: parent_id.clone() });
                }
            }
            _ => {}
        }

        let position = self.events.len() as u64;

        // Update secondary index
        if let Some(node_id) = event.node_id() {
            self.node_index
                .entry(node_id.to_string())
                .or_default()
                .push(position);
        }
        // Also index ContainsRelAdded by parent_id
        if let Event::ContainsRelAdded { parent_id, .. } = &event {
            self.node_index
                .entry(parent_id.clone())
                .or_default()
                .push(position);
        }

        self.events.push((position, event));
        Ok(position)
    }

    /// Current log head position (number of events appended).
    pub fn current_position(&self) -> u64 {
        self.events.len() as u64
    }

    /// Read all events from position onward.
    pub fn read_from(&self, position: u64) -> impl Iterator<Item = &(u64, Event)> {
        self.events[position as usize..].iter()
    }

    /// Read events in a half-open range [from, to).
    pub fn read_range(&self, from: u64, to: u64) -> &[(u64, Event)] {
        let from = from as usize;
        let to = (to as usize).min(self.events.len());
        &self.events[from..to]
    }

    /// All events referencing this node_id, in position order.
    pub fn read_by_node(&self, node_id: &str) -> Vec<&Event> {
        match self.node_index.get(node_id) {
            None => vec![],
            Some(positions) => positions
                .iter()
                .map(|&pos| &self.events[pos as usize].1)
                .collect(),
        }
    }
}

impl Default for EventLog {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_created(id: &str) -> Event {
        Event::NodeCreated {
            id: id.to_string(),
            parent_id: None,
            layer: "SERVICE".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn test_append_and_readback() {
        let mut log = EventLog::new();
        let pos = log.append(node_created("n1")).unwrap();
        let events: Vec<_> = log.read_from(pos).collect();
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0].1, Event::NodeCreated { id, .. } if id == "n1"));
    }

    #[test]
    fn test_ordering_enforcement() {
        let mut log = EventLog::new();
        let result = log.append(Event::NodeDataShapeSet {
            node_id: "nonexistent".to_string(),
            fields: vec![],
        });
        assert!(matches!(result, Err(EventLogError::OrderingViolation { node_id }) if node_id == "nonexistent"));
    }

    #[test]
    fn test_node_indexed_read() {
        let mut log = EventLog::new();
        // Create 10 nodes, 10 events each
        for i in 0..10 {
            log.append(node_created(&format!("n{i}"))).unwrap();
        }
        for i in 0..10 {
            for _ in 0..9 {
                let node_id = format!("n{i}");
                log.append(Event::NodeConfidenceSet {
                    node_id,
                    score: 0.9,
                    reason: None,
                }).unwrap();
            }
        }
        let n3_events = log.read_by_node("n3");
        assert_eq!(n3_events.len(), 10);
        for e in &n3_events {
            let nid = match e {
                Event::NodeCreated { id, .. } => id.as_str(),
                Event::NodeConfidenceSet { node_id, .. } => node_id.as_str(),
                _ => panic!("unexpected event type"),
            };
            assert_eq!(nid, "n3");
        }
        assert_eq!(log.read_by_node("n99").len(), 0);
    }

    #[test]
    fn test_immutability() {
        let mut log = EventLog::new();
        log.append(node_created("n1")).unwrap();
        assert_eq!(log.current_position(), 1);
        log.append(node_created("n2")).unwrap();
        assert_eq!(log.current_position(), 2);
        assert_eq!(log.read_from(0).count(), 2);
    }

    #[test]
    fn test_snapshot_ref_semantics() {
        let mut log = EventLog::new();
        assert_eq!(log.current_position(), 0);
        for i in 0..50 {
            log.append(node_created(&format!("n{i}"))).unwrap();
        }
        assert_eq!(log.current_position(), 50);
        let range = log.read_range(45, 50);
        assert_eq!(range.len(), 5);
        assert_eq!(range[0].0, 45);
    }
}
