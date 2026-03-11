//! Newton property graph — event log, graph stores, probe registry, provenance, query engine.
//!
//! See docs/newton/components/ for full specifications.
//! Fixture: `temper-evolution` (RecordStatus at records.rs:61)

pub mod event_log;
pub mod property_graph;
pub mod probe_registry;
pub mod provenance;
pub mod query;

pub use event_log::{Event, EventLog, EventLogError};
