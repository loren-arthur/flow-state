//! Newton property graph — event log, graph stores, probe registry, provenance, query engine.
//!
//! See docs/newton/components/ for full specifications.
//! Fixture: `temper-evolution` (RecordStatus at records.rs:61)

pub mod event_log;
pub mod probe_registry;
pub mod property_graph;
pub mod provenance;
pub mod query;
pub mod store;

// Re-export primary public types at crate root.
pub use event_log::{Event, EventLog, EventLogError};
pub use probe_registry::{ProbeRecord, ProbeRegistry, ProbeRegistryError, ValidationResult};
pub use property_graph::{
    Edge, EdgeLayerBinding, EdgeType, ImplRef, LayerBinding, Node, NodeLayer, NodeType,
    ProbeBinding, PropertyGraph, PropertyGraphError,
};
pub use provenance::{
    AmbiguousWrite, CrossServiceDep, ProvenanceEdge, ProvenanceEdgeKind, ProvenanceError,
    ProvenanceGraph, ProvenanceNode, ProvenanceSubgraph, ReadRecord, WriteRecord,
};
pub use query::{GraphQuery, QueryFilters, QueryResult};
pub use store::{ProposalMeta, ProposalStatus, ProposalStore, StoreError, TemperStore};
