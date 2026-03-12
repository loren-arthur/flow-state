//! Representation Manager — session lifecycle, mode management, Temper validation gate.
//!
//! Enforces the boundary between exploration and design. Owns the design session
//! lifecycle, issues session tokens for write authorization, and runs the Temper
//! validation gate on commit.
//!
//! See docs/newton/components/component-16-representation-manager.md

use std::collections::BTreeMap;
use std::path::PathBuf;

use temper_graph::{Event, EventLog, ProposalMeta, ProposalStore, PropertyGraph, StoreError};

// ---------------------------------------------------------------------------
// Temper validator trait (real impl will call temper-verify)
// ---------------------------------------------------------------------------

/// Result of validating an IOA spec through the Temper verification cascade.
#[derive(Debug, Clone)]
pub struct TemperValidationResult {
    /// Whether all verification levels passed.
    pub passed: bool,
    /// Highest verification level reached (e.g., "L3").
    pub level_reached: String,
    /// Error messages from failed verification levels.
    pub errors: Vec<String>,
}

/// Trait abstracting the Temper verification cascade (L0-L3).
///
/// The real implementation calls `temper-verify`; tests use a mock.
pub trait TemperValidator: Send + Sync {
    /// Validate a spec file through the Temper verification cascade.
    fn validate_spec(&self, spec_file: &str, content: &str) -> TemperValidationResult;
}

// ---------------------------------------------------------------------------
// Session types
// ---------------------------------------------------------------------------

/// Error type for representation manager operations.
#[derive(Debug, thiserror::Error)]
pub enum RepresentError {
    /// A design session is already active.
    #[error("session already active: {active_session_id}")]
    SessionAlreadyActive {
        /// ID of the currently active session.
        active_session_id: String,
    },

    /// No design session is currently active.
    #[error("no active design session")]
    NoActiveSession,

    /// The provided session token is invalid.
    #[error("invalid session token")]
    InvalidSessionToken,

    /// Temper verification cascade failed.
    #[error("temper validation failed: {errors:?}")]
    TemperValidationFailed {
        /// Errors from the verification cascade.
        errors: Vec<String>,
    },

    /// A re-extraction was attempted while a design session is active.
    #[error("design session active: {session_id}")]
    DesignSessionActive {
        /// The active session ID.
        session_id: String,
    },

    /// Event log error.
    #[error("event log error: {0}")]
    EventLogError(#[from] temper_graph::EventLogError),

    /// Property graph error.
    #[error("graph error: {0}")]
    GraphError(#[from] temper_graph::PropertyGraphError),

    /// Store error (proposal persistence).
    #[error("store error: {0}")]
    StoreError(#[from] StoreError),

    /// A proposal is already active.
    #[error("proposal already active: {0}")]
    ProposalAlreadyActive(String),

    /// No proposal is currently active.
    #[error("no active proposal")]
    NoActiveProposal,

    /// No proposal store configured (--data dir not set).
    #[error("proposal store not configured (no data directory)")]
    NoProposalStore,
}

/// Information returned when a design session is started.
#[derive(Debug, Clone)]
pub struct DesignSession {
    /// Unique session identifier.
    pub session_id: String,
    /// Opaque token used to authorize writes.
    pub session_token: String,
    /// Event log position at session start.
    pub snapshot_ref: u64,
}

/// Result of committing a design session.
#[derive(Debug)]
pub enum CommitResult {
    /// All specs passed Temper verification.
    Success,
    /// One or more specs failed verification; session remains open.
    ValidationFailed {
        /// Per-file errors.
        errors: Vec<String>,
    },
}

// ---------------------------------------------------------------------------
// RepresentationManager
// ---------------------------------------------------------------------------

/// Manages design session lifecycle and enforces the exploration/design boundary.
///
/// There is one working graph state: "actual" is the graph at the last checkpoint;
/// "proposed" is the live graph during an active session.
pub struct RepresentationManager {
    /// The event log (append-only).
    event_log: EventLog,
    /// The property graph (event-sourced).
    graph: PropertyGraph,
    /// Currently active design session, if any.
    active_session: Option<DesignSession>,
    /// Spec file contents (current state of each spec).
    spec_store: BTreeMap<String, String>,
    /// Spec file contents at `snapshot_ref` (for before/after in delta).
    spec_snapshots: BTreeMap<String, String>,
    /// Counter for generating session IDs.
    session_counter: u64,
    /// Active proposal id, if any.
    active_proposal: Option<String>,
    /// Proposal store (present when a data directory is configured).
    proposal_store: Option<ProposalStore>,
}

impl RepresentationManager {
    /// Create a new representation manager with empty state.
    pub fn new() -> Self {
        Self {
            event_log: EventLog::new(),
            graph: PropertyGraph::new(),
            active_session: None,
            spec_store: BTreeMap::new(),
            spec_snapshots: BTreeMap::new(),
            session_counter: 0,
            active_proposal: None,
            proposal_store: None,
        }
    }

    /// Create a new representation manager wrapping existing log and graph.
    pub fn with_state(event_log: EventLog, graph: PropertyGraph) -> Self {
        Self {
            event_log,
            graph,
            active_session: None,
            spec_store: BTreeMap::new(),
            spec_snapshots: BTreeMap::new(),
            session_counter: 0,
            active_proposal: None,
            proposal_store: None,
        }
    }

    /// Configure a proposal store backed by the given data directory.
    ///
    /// The proposals directory will be `{data_dir}/proposals/`.
    pub fn with_proposals_dir(mut self, data_dir: &PathBuf) -> Self {
        let proposals_dir = data_dir.join("proposals");
        self.proposal_store = Some(ProposalStore::new(proposals_dir));
        self
    }

    /// Borrow the event log.
    pub fn event_log(&self) -> &EventLog {
        &self.event_log
    }

    /// Mutably borrow the event log.
    pub fn event_log_mut(&mut self) -> &mut EventLog {
        &mut self.event_log
    }

    /// Borrow the property graph.
    pub fn graph(&self) -> &PropertyGraph {
        &self.graph
    }

    /// Mutably borrow the property graph.
    pub fn graph_mut(&mut self) -> &mut PropertyGraph {
        &mut self.graph
    }

    /// Get the current spec content for a given spec file.
    pub fn get_spec(&self, spec_file: &str) -> Option<&str> {
        self.spec_store.get(spec_file).map(|s| s.as_str())
    }

    /// Get the snapshot-time spec content for a given spec file.
    pub fn get_spec_snapshot(&self, spec_file: &str) -> Option<&str> {
        self.spec_snapshots.get(spec_file).map(|s| s.as_str())
    }

    /// Set spec content (used by tests and the data layer).
    pub fn set_spec(&mut self, spec_file: &str, content: &str) {
        self.spec_store
            .insert(spec_file.to_string(), content.to_string());
    }

    /// Whether a design session is currently active.
    pub fn is_session_active(&self) -> bool {
        self.active_session.is_some()
    }

    /// Get the active session info, if any.
    pub fn active_session(&self) -> Option<&DesignSession> {
        self.active_session.as_ref()
    }

    // -----------------------------------------------------------------------
    // Session lifecycle
    // -----------------------------------------------------------------------

    /// Enter design mode, starting a new design session.
    ///
    /// # Errors
    ///
    /// Returns `SessionAlreadyActive` if a session is already open.
    pub fn enter_design_mode(&mut self) -> Result<DesignSession, RepresentError> {
        if let Some(ref session) = self.active_session {
            return Err(RepresentError::SessionAlreadyActive {
                active_session_id: session.session_id.clone(),
            });
        }

        self.session_counter += 1;
        let session_id = format!("session-{}", self.session_counter);
        let session_token = format!("token-{}", self.session_counter);
        let snapshot_ref = self.event_log.current_position();

        // Snapshot spec state at session start
        self.spec_snapshots = self.spec_store.clone();

        let session = DesignSession {
            session_id: session_id.clone(),
            session_token: session_token.clone(),
            snapshot_ref,
        };

        // Emit DesignSessionStarted
        let event = Event::DesignSessionStarted {
            session_id: session_id.clone(),
            snapshot_ref,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        };
        self.event_log.append(event)?;

        self.active_session = Some(session.clone());
        Ok(session)
    }

    /// Validate a write request against the active session token.
    pub fn validate_write(&self, session_token: &str) -> bool {
        match &self.active_session {
            Some(session) => session.session_token == session_token,
            None => false,
        }
    }

    /// Attempt to check re-extraction eligibility.
    ///
    /// # Errors
    ///
    /// Returns `DesignSessionActive` if a session is open.
    pub fn check_reextraction(&self) -> Result<(), RepresentError> {
        if let Some(ref session) = self.active_session {
            return Err(RepresentError::DesignSessionActive {
                session_id: session.session_id.clone(),
            });
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Proposal lifecycle
    // -----------------------------------------------------------------------

    /// Whether a proposal is currently active.
    pub fn is_proposal_active(&self) -> bool {
        self.active_proposal.is_some()
    }

    /// Get the active proposal id, if any.
    pub fn active_proposal_id(&self) -> Option<&str> {
        self.active_proposal.as_deref()
    }

    /// Borrow the proposal store, if configured.
    pub fn proposal_store(&self) -> Option<&ProposalStore> {
        self.proposal_store.as_ref()
    }

    /// Create a new proposal and set it as the active proposal.
    ///
    /// # Errors
    ///
    /// Returns `ProposalAlreadyActive` if a proposal is already open.
    /// Returns `NoProposalStore` if no data directory was configured.
    pub fn create_proposal(
        &mut self,
        name: &str,
        rationale: Option<&str>,
    ) -> Result<String, RepresentError> {
        if let Some(ref id) = self.active_proposal {
            return Err(RepresentError::ProposalAlreadyActive(id.clone()));
        }
        let store = self
            .proposal_store
            .as_ref()
            .ok_or(RepresentError::NoProposalStore)?;

        let base_ref = self.event_log.current_position();
        let meta = store.create(name, rationale, base_ref)?;
        let id = meta.id.clone();
        self.active_proposal = Some(id.clone());
        Ok(id)
    }

    /// End the active proposal (close it) and return its id.
    ///
    /// # Errors
    ///
    /// Returns `NoActiveProposal` if no proposal is active.
    pub fn end_proposal(&mut self) -> Result<String, RepresentError> {
        let id = self
            .active_proposal
            .take()
            .ok_or(RepresentError::NoActiveProposal)?;
        let store = self
            .proposal_store
            .as_ref()
            .ok_or(RepresentError::NoProposalStore)?;
        store.close(&id)?;
        Ok(id)
    }

    /// Discard a proposal by id, deleting its directory.
    ///
    /// If the discarded proposal is the currently active one, the active
    /// context is cleared first.
    pub fn discard_proposal(&mut self, id: &str) -> Result<(), RepresentError> {
        let store = self
            .proposal_store
            .as_ref()
            .ok_or(RepresentError::NoProposalStore)?;
        // Clear active context before deleting so we don't route to a dead proposal
        if self.active_proposal.as_deref() == Some(id) {
            self.active_proposal = None;
        }
        store.discard(id)?;
        Ok(())
    }

    /// List all proposals (open and closed).
    ///
    /// # Errors
    ///
    /// Returns `NoProposalStore` if no data directory was configured.
    pub fn list_proposals(&self) -> Result<Vec<ProposalMeta>, RepresentError> {
        let store = self
            .proposal_store
            .as_ref()
            .ok_or(RepresentError::NoProposalStore)?;
        Ok(store.list()?)
    }

    // -----------------------------------------------------------------------
    // Event append (with proposal routing)
    // -----------------------------------------------------------------------

    /// Append an event to the log and apply it to the graph.
    ///
    /// If a proposal is active, the event is routed to the proposal's event log
    /// instead of the base log. The event is still applied to the in-memory graph
    /// so the combined view is up-to-date.
    ///
    /// If the event is a `SpecUpdated`, also update the spec store.
    ///
    /// # Errors
    ///
    /// Returns errors from the event log or graph.
    pub fn append_event(&mut self, event: Event) -> Result<u64, RepresentError> {
        // If SpecUpdated, track spec content
        if let Event::SpecUpdated { ref spec_file, ref change } = event {
            if let Some(content) = change.get("content").and_then(|v| v.as_str()) {
                self.spec_store
                    .insert(spec_file.clone(), content.to_string());
            }
        }

        // Route to proposal log if active, otherwise to base log
        let pos = if let Some(ref proposal_id) = self.active_proposal {
            let store = self
                .proposal_store
                .as_ref()
                .ok_or(RepresentError::NoProposalStore)?;
            store.append(proposal_id, &event)?
        } else {
            self.event_log.append(event.clone())?
        };

        // Apply to property graph and handle any emitted side-effect events
        let emitted = self.graph.apply_event(&event)?;
        for e in emitted {
            if self.active_proposal.is_none() {
                self.event_log.append(e.clone())?;
            }
            let _ = self.graph.apply_event(&e);
        }

        Ok(pos)
    }

    /// Commit the active design session.
    ///
    /// Collects all `SpecUpdated` events from the uncommitted buffer, runs the
    /// Temper validation cascade on each modified spec, and either commits or
    /// returns errors (leaving the session open for further edits).
    ///
    /// # Errors
    ///
    /// Returns `NoActiveSession` if no session is active.
    pub fn commit(
        &mut self,
        validator: &dyn TemperValidator,
    ) -> Result<CommitResult, RepresentError> {
        let session = match &self.active_session {
            Some(s) => s.clone(),
            None => return Err(RepresentError::NoActiveSession),
        };

        // Collect modified spec files from uncommitted buffer
        let buffer = self.get_uncommitted_buffer();
        let mut modified_specs: BTreeMap<String, bool> = BTreeMap::new();
        for (_, event) in &buffer {
            if let Event::SpecUpdated { spec_file, .. } = event {
                modified_specs.insert(spec_file.clone(), true);
            }
        }

        // Run Temper validation on each modified spec
        let mut all_errors = Vec::new();
        for spec_file in modified_specs.keys() {
            let content = self
                .spec_store
                .get(spec_file)
                .cloned()
                .unwrap_or_default();
            let result = validator.validate_spec(spec_file, &content);
            if !result.passed {
                for err in &result.errors {
                    all_errors.push(format!("{spec_file}: {err}"));
                }
            }
        }

        if !all_errors.is_empty() {
            // Validation failed — session remains open
            return Ok(CommitResult::ValidationFailed {
                errors: all_errors,
            });
        }

        // All passed — emit committed event and invalidate session
        let event = Event::DesignSessionCommitted {
            session_id: session.session_id.clone(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        };
        self.event_log.append(event)?;
        self.active_session = None;

        Ok(CommitResult::Success)
    }

    /// Abort the active design session, restoring the graph to the committed state.
    ///
    /// Emits compensating events for nodes created during the session, then emits
    /// `DesignSessionAborted`.
    ///
    /// # Errors
    ///
    /// Returns `NoActiveSession` if no session is active.
    pub fn abort(&mut self) -> Result<(), RepresentError> {
        let session = match &self.active_session {
            Some(s) => s.clone(),
            None => return Err(RepresentError::NoActiveSession),
        };

        // Collect nodes created during session that need compensating removal
        let buffer = self.get_uncommitted_buffer();
        let mut created_nodes: Vec<String> = Vec::new();
        let mut removed_nodes: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

        for (_, event) in &buffer {
            match event {
                Event::NodeCreated { id, .. } => {
                    created_nodes.push(id.clone());
                }
                Event::NodeRemoved { node_id, .. } => {
                    removed_nodes.insert(node_id.clone());
                }
                _ => {}
            }
        }

        // Emit compensating NodeRemoved for nodes created during session
        // that haven't already been removed
        for node_id in &created_nodes {
            if !removed_nodes.contains(node_id) {
                let compensating = Event::NodeRemoved {
                    node_id: node_id.clone(),
                    timestamp: "2026-01-01T00:00:00Z".to_string(),
                };
                self.event_log.append(compensating.clone())?;
                let _ = self.graph.apply_event(&compensating);
            }
        }

        // Restore spec state to snapshot
        self.spec_store = self.spec_snapshots.clone();

        // Emit DesignSessionAborted
        let event = Event::DesignSessionAborted {
            session_id: session.session_id.clone(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        };
        self.event_log.append(event)?;
        self.active_session = None;

        Ok(())
    }

    /// Get the uncommitted buffer — events from `snapshot_ref` to current position.
    ///
    /// Returns an empty vec if no session is active.
    pub fn get_uncommitted_buffer(&self) -> Vec<(u64, Event)> {
        match &self.active_session {
            Some(session) => self
                .event_log
                .read_from(session.snapshot_ref)
                .map(|(pos, e)| (*pos, e.clone()))
                .collect(),
            None => Vec::new(),
        }
    }
}

impl Default for RepresentationManager {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Mock validator that always passes.
    struct PassValidator;
    impl TemperValidator for PassValidator {
        fn validate_spec(&self, _spec_file: &str, _content: &str) -> TemperValidationResult {
            TemperValidationResult {
                passed: true,
                level_reached: "L3".to_string(),
                errors: vec![],
            }
        }
    }

    /// Mock validator that always fails.
    struct FailValidator {
        error_msg: String,
    }
    impl TemperValidator for FailValidator {
        fn validate_spec(&self, _spec_file: &str, _content: &str) -> TemperValidationResult {
            TemperValidationResult {
                passed: false,
                level_reached: "L2".to_string(),
                errors: vec![self.error_msg.clone()],
            }
        }
    }

    fn node_created(id: &str) -> Event {
        Event::NodeCreated {
            id: id.to_string(),
            parent_id: None,
            layer: "SERVICE".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn spec_updated(spec_file: &str, content: &str) -> Event {
        Event::SpecUpdated {
            spec_file: spec_file.to_string(),
            change: serde_json::json!({ "content": content }),
        }
    }

    #[test]
    fn test_enter_design_mode() {
        let mut mgr = RepresentationManager::new();
        let session = mgr.enter_design_mode().expect("should succeed");
        assert!(!session.session_id.is_empty());
        assert!(!session.session_token.is_empty());
        assert!(mgr.is_session_active());
    }

    #[test]
    fn test_concurrent_session_prevention() {
        let mut mgr = RepresentationManager::new();
        let s1 = mgr.enter_design_mode().expect("first session");
        let result = mgr.enter_design_mode();
        match result {
            Err(RepresentError::SessionAlreadyActive { active_session_id }) => {
                assert_eq!(active_session_id, s1.session_id);
            }
            _ => panic!("expected SessionAlreadyActive error"),
        }
    }

    #[test]
    fn test_validate_write() {
        let mut mgr = RepresentationManager::new();
        // No session — reject
        assert!(!mgr.validate_write("any-token"));

        let session = mgr.enter_design_mode().expect("session");
        assert!(mgr.validate_write(&session.session_token));
        assert!(!mgr.validate_write("wrong-token"));
    }

    #[test]
    fn test_snapshot_ref_accuracy() {
        let mut mgr = RepresentationManager::new();
        // Append some pre-session events
        mgr.append_event(node_created("pre1")).expect("ok");
        mgr.append_event(node_created("pre2")).expect("ok");
        let pos_before = mgr.event_log().current_position();

        let session = mgr.enter_design_mode().expect("session");
        // snapshot_ref should equal the position before the session start event
        // (the DesignSessionStarted event is at pos_before)
        assert_eq!(session.snapshot_ref, pos_before);

        // Append 5 events during session
        for i in 0..5 {
            mgr.append_event(node_created(&format!("n{i}")))
                .expect("ok");
        }

        // The session started event + 5 = 6 events after snapshot_ref
        let buffer = mgr.get_uncommitted_buffer();
        assert_eq!(buffer.len(), 6); // DesignSessionStarted + 5 NodeCreated
    }

    #[test]
    fn test_commit_with_temper_pass() {
        let mut mgr = RepresentationManager::new();
        mgr.enter_design_mode().expect("session");

        // Write a spec update
        mgr.append_event(spec_updated("evolution_record.ioa.toml", "[entity]\nstate = \"Archived\""))
            .expect("ok");

        let result = mgr.commit(&PassValidator).expect("ok");
        assert!(matches!(result, CommitResult::Success));
        assert!(!mgr.is_session_active());

        // Token must be invalidated
        assert!(!mgr.validate_write("token-1"));

        // Check DesignSessionCommitted in log
        let events: Vec<_> = mgr.event_log().read_from(0).collect();
        let committed = events.iter().any(|(_, e)| {
            matches!(e, Event::DesignSessionCommitted { .. })
        });
        assert!(committed, "DesignSessionCommitted must be in log");
    }

    #[test]
    fn test_commit_with_temper_fail() {
        let mut mgr = RepresentationManager::new();
        let session = mgr.enter_design_mode().expect("session");
        let token = session.session_token.clone();

        mgr.append_event(spec_updated("bad_spec.ioa.toml", "invalid"))
            .expect("ok");

        let fail_validator = FailValidator {
            error_msg: "unreachable state: Quarantined".to_string(),
        };
        let result = mgr.commit(&fail_validator).expect("ok");

        match result {
            CommitResult::ValidationFailed { errors } => {
                assert!(!errors.is_empty());
                assert!(errors[0].contains("unreachable state"));
            }
            _ => panic!("expected ValidationFailed"),
        }

        // Session must still be active
        assert!(mgr.is_session_active());
        // Token must still be valid
        assert!(mgr.validate_write(&token));

        // No DesignSessionCommitted in log
        let events: Vec<_> = mgr.event_log().read_from(0).collect();
        let committed = events.iter().any(|(_, e)| {
            matches!(e, Event::DesignSessionCommitted { .. })
        });
        assert!(!committed, "DesignSessionCommitted must NOT be in log");
    }

    #[test]
    fn test_abort_restores_state() {
        let mut mgr = RepresentationManager::new();
        mgr.enter_design_mode().expect("session");

        // Create a node during session
        mgr.append_event(node_created("temp-node")).expect("ok");
        assert!(mgr.graph().load_node("temp-node").is_some());

        mgr.abort().expect("ok");

        // Node should be removed (compensating event)
        assert!(mgr.graph().load_node("temp-node").is_none());
        assert!(!mgr.is_session_active());

        // DesignSessionAborted must be the last event
        let events: Vec<_> = mgr.event_log().read_from(0).collect();
        let last = &events.last().expect("should have events").1;
        assert!(matches!(last, Event::DesignSessionAborted { .. }));
    }

    #[test]
    fn test_abort_compensating_events_in_log() {
        let mut mgr = RepresentationManager::new();
        mgr.enter_design_mode().expect("session");
        mgr.append_event(node_created("N")).expect("ok");
        mgr.abort().expect("ok");

        // Event log should contain [NodeCreated, NodeRemoved] for N
        let n_events = mgr.event_log().read_by_node("N");
        assert_eq!(n_events.len(), 2, "expected 2 events for node N");
        assert!(matches!(&n_events[0], Event::NodeCreated { id, .. } if id == "N"));
        assert!(matches!(&n_events[1], Event::NodeRemoved { node_id, .. } if node_id == "N"));
    }

    #[test]
    fn test_reextraction_blocked_during_session() {
        let mut mgr = RepresentationManager::new();
        mgr.check_reextraction().expect("should succeed with no session");

        let session = mgr.enter_design_mode().expect("session");
        match mgr.check_reextraction() {
            Err(RepresentError::DesignSessionActive { session_id }) => {
                assert_eq!(session_id, session.session_id);
            }
            _ => panic!("expected DesignSessionActive error"),
        }
    }

    #[test]
    fn test_confidence_propagation_during_session() {
        let mut mgr = RepresentationManager::new();

        // Create parent and child with containment, both loaded
        mgr.append_event(node_created("P")).expect("ok");
        mgr.append_event(Event::NodeConfidenceSet {
            node_id: "P".to_string(),
            score: 0.8,
            reason: None,
        }).expect("ok");
        mgr.append_event(node_created("C")).expect("ok");
        mgr.append_event(Event::ContainsRelAdded {
            parent_id: "P".to_string(),
            child_id: "C".to_string(),
        }).expect("ok");
        mgr.append_event(Event::NodeConfidenceSet {
            node_id: "C".to_string(),
            score: 0.9,
            reason: None,
        }).expect("ok");
        mgr.graph_mut().load_subgraph("P", true).expect("ok");
        mgr.graph_mut().load_subgraph("C", true).expect("ok");

        assert!((mgr.graph().effective_confidence("C") - 0.8).abs() < f64::EPSILON);

        // Drop parent confidence — should propagate to C
        mgr.append_event(Event::NodeConfidenceSet {
            node_id: "P".to_string(),
            score: 0.3,
            reason: None,
        }).expect("ok");

        assert!(
            (mgr.graph().effective_confidence("C") - 0.3).abs() < f64::EPSILON,
            "expected C effective = 0.3, got {}",
            mgr.graph().effective_confidence("C")
        );
    }

    #[test]
    fn test_abort_at_scale() {
        let mut mgr = RepresentationManager::new();
        mgr.enter_design_mode().expect("session");

        // Create 100 nodes + 100 confidence events
        for i in 0..100 {
            mgr.append_event(node_created(&format!("n{i}")))
                .expect("ok");
        }
        for i in 0..100 {
            mgr.append_event(Event::NodeConfidenceSet {
                node_id: format!("n{i}"),
                score: 0.5,
                reason: None,
            })
            .expect("ok");
        }

        let start = std::time::Instant::now();
        mgr.abort().expect("ok");
        let elapsed = start.elapsed();

        assert!(
            elapsed.as_secs() < 2,
            "abort took too long: {:?}",
            elapsed
        );
        assert!(!mgr.is_session_active());
    }

    // -----------------------------------------------------------------------
    // Proposal routing tests
    // -----------------------------------------------------------------------

    fn mgr_with_proposals() -> (RepresentationManager, tempfile::TempDir) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join(".temper");
        std::fs::create_dir_all(&data_dir).expect("mkdir");
        let mgr = RepresentationManager::new().with_proposals_dir(&data_dir);
        (mgr, tmp)
    }

    #[test]
    fn test_proposal_create_and_end() {
        let (mut mgr, _tmp) = mgr_with_proposals();
        mgr.append_event(node_created("base1")).expect("ok");

        let id = mgr.create_proposal("My proposal", Some("testing")).expect("create");
        assert!(mgr.is_proposal_active());
        assert_eq!(mgr.active_proposal_id(), Some(id.as_str()));

        let ended = mgr.end_proposal().expect("end");
        assert_eq!(ended, id);
        assert!(!mgr.is_proposal_active());
    }

    #[test]
    fn test_proposal_routing_isolates_events() {
        let (mut mgr, _tmp) = mgr_with_proposals();
        mgr.append_event(node_created("base1")).expect("ok");
        let base_pos = mgr.event_log().current_position();

        let id = mgr.create_proposal("Route test", None).expect("create");
        mgr.append_event(node_created("proposed1")).expect("ok");
        mgr.append_event(node_created("proposed2")).expect("ok");

        // Base log should NOT have grown
        assert_eq!(mgr.event_log().current_position(), base_pos);

        // Proposal log should have the events
        let store = mgr.proposal_store().expect("store");
        let log = store.open_log(&id).expect("open_log");
        assert_eq!(log.current_position(), 2);

        // Graph should still reflect the proposed nodes (combined view)
        assert!(mgr.graph().load_node("proposed1").is_some());
        assert!(mgr.graph().load_node("proposed2").is_some());
    }

    #[test]
    fn test_proposal_discard_clears_active() {
        let (mut mgr, _tmp) = mgr_with_proposals();
        let id = mgr.create_proposal("To discard", None).expect("create");
        assert!(mgr.is_proposal_active());
        mgr.discard_proposal(&id).expect("discard");
        assert!(!mgr.is_proposal_active());
    }

    #[test]
    fn test_no_proposal_store_errors() {
        let mut mgr = RepresentationManager::new();
        assert!(matches!(
            mgr.create_proposal("x", None),
            Err(RepresentError::NoProposalStore)
        ));
    }

    #[test]
    fn test_concurrent_proposal_prevention() {
        let (mut mgr, _tmp) = mgr_with_proposals();
        let id = mgr.create_proposal("first", None).expect("create");
        let result = mgr.create_proposal("second", None);
        assert!(matches!(result, Err(RepresentError::ProposalAlreadyActive(ref active)) if active == &id));
    }
}
