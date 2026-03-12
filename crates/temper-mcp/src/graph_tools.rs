//! Graph MCP tools — read and write tools for Newton property graph access.
//!
//! Read tools are always available. Write tools route through the
//! RepresentationManager, which handles base vs proposal log routing.
//! See docs/newton/components/component-06-graph-mcp-server.md.

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use temper_graph::{
    Edge, Event, EventLog, GraphQuery, Node, PropertyGraph, ProvenanceGraph, QueryFilters,
    TemperStore,
};
use temper_represent::RepresentationManager;

// ---------------------------------------------------------------------------
// GraphContext
// ---------------------------------------------------------------------------

/// Shared graph state for MCP tool dispatch.
///
/// Wraps all graph stores and the representation manager behind `Arc<Mutex<_>>`.
pub struct GraphContext {
    /// Property graph store.
    pub property_graph: Arc<Mutex<PropertyGraph>>,
    /// Provenance graph store.
    pub provenance_graph: Arc<Mutex<ProvenanceGraph>>,
    /// Graph query engine.
    pub query_engine: Arc<Mutex<GraphQuery>>,
    /// Event log.
    pub event_log: Arc<Mutex<EventLog>>,
    /// Representation manager for proposal lifecycle and write routing.
    pub representation: Arc<Mutex<RepresentationManager>>,
    /// Optional persistent store (present when `--data` is given).
    pub store: Option<Arc<Mutex<TemperStore>>>,
}

impl GraphContext {
    /// Create a new empty graph context (no persistence).
    pub fn new() -> Self {
        Self {
            property_graph: Arc::new(Mutex::new(PropertyGraph::new())),
            provenance_graph: Arc::new(Mutex::new(ProvenanceGraph::new())),
            query_engine: Arc::new(Mutex::new(GraphQuery::new())),
            event_log: Arc::new(Mutex::new(EventLog::new())),
            representation: Arc::new(Mutex::new(RepresentationManager::new())),
            store: None,
        }
    }

    /// Create a graph context backed by a persistent `TemperStore`.
    ///
    /// Opens (or creates) the store at `data_dir`, replays persisted events
    /// into the property graph and query engine, then returns the context.
    /// Also configures the proposal store for `.flow/proposals/`.
    pub fn from_store(data_dir: &Path) -> Result<Self, temper_graph::StoreError> {
        let temper_store = TemperStore::open(data_dir)?;

        let mut property_graph = PropertyGraph::new();
        let mut query_engine = GraphQuery::new();

        // Replay persisted events into the property graph and query engine.
        for (_pos, event) in temper_store.event_log().read_from(0) {
            // Best-effort apply — skip events that don't affect the property graph
            // (e.g. SpecUpdated, ProbeRegistryUpdated, etc.).
            if let Err(_e) = property_graph.apply_event(event) {
                // Non-fatal: some event types are not handled by PropertyGraph.
            }
            query_engine.on_event(event, &property_graph);
        }

        // Writes go through store; reads use store's log.
        let event_log = EventLog::new();

        // Configure RepresentationManager with proposals directory.
        let repr = RepresentationManager::new()
            .with_proposals_dir(&data_dir.to_path_buf());

        Ok(Self {
            property_graph: Arc::new(Mutex::new(property_graph)),
            provenance_graph: Arc::new(Mutex::new(ProvenanceGraph::new())),
            query_engine: Arc::new(Mutex::new(query_engine)),
            event_log: Arc::new(Mutex::new(event_log)),
            representation: Arc::new(Mutex::new(repr)),
            store: Some(Arc::new(Mutex::new(temper_store))),
        })
    }

    /// Dispatch a graph tool call by name.
    pub fn dispatch(&self, name: &str, arguments: &Value) -> Value {
        match name {
            // Read tools
            "graph_query" => self.tool_graph_query(arguments),
            "load_node" => self.tool_load_node(arguments),
            "load_subgraph" => self.tool_load_subgraph(arguments),
            "get_adjacent" => self.tool_get_adjacent(arguments),
            "get_provenance" => self.tool_get_provenance(arguments),
            "get_ioa_spec" => self.tool_get_ioa_spec(arguments),
            "get_parent" => self.tool_get_parent(arguments),
            "get_verification_flows" => self.tool_get_verification_flows(arguments),
            "graph_status" => self.tool_graph_status(),
            // Write tools
            "write_node" => self.tool_write_node(arguments),
            "write_edge" => self.tool_write_edge(arguments),
            "write_spec_update" => self.tool_write_spec_update(arguments),
            // Proposal tools
            "create_proposal" => self.tool_create_proposal(arguments),
            "end_proposal" => self.tool_end_proposal(arguments),
            "discard_proposal" => self.tool_discard_proposal(arguments),
            "list_proposals" => self.tool_list_proposals(arguments),
            "get_proposal" => self.tool_get_proposal(arguments),
            _ => error_response("NotFound", &format!("unknown graph tool '{name}'")),
        }
    }

    // -----------------------------------------------------------------------
    // Read tools
    // -----------------------------------------------------------------------

    fn tool_graph_query(&self, args: &Value) -> Value {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("");
        let context_node_id = args
            .get("context_node_id")
            .and_then(Value::as_str);

        let filters = if let Some(f) = args.get("filters") {
            serde_json::from_value::<QueryFilters>(f.clone()).unwrap_or_default()
        } else {
            QueryFilters::default()
        };

        let pg = self.property_graph.lock().expect("lock");
        let qe = self.query_engine.lock().expect("lock");
        let results = qe.search(query, &filters, context_node_id, &pg);
        json!(results)
    }

    fn tool_load_node(&self, args: &Value) -> Value {
        let node_id = match args.get("node_id").and_then(Value::as_str) {
            Some(id) => id,
            None => return error_response("InvalidParams", "missing required 'node_id'"),
        };

        let pg = self.property_graph.lock().expect("lock");
        match pg.load_node(node_id) {
            Some(node) => node_to_json(node),
            None => error_response("NotFoundError", &format!("node not found: {node_id}")),
        }
    }

    fn tool_load_subgraph(&self, args: &Value) -> Value {
        let node_id = match args.get("node_id").and_then(Value::as_str) {
            Some(id) => id,
            None => return error_response("InvalidParams", "missing required 'node_id'"),
        };
        let override_confidence = args
            .get("override_confidence")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut pg = self.property_graph.lock().expect("lock");

        // Load subgraph (marks node as loaded)
        if let Err(e) = pg.load_subgraph(node_id, override_confidence) {
            return match e {
                temper_graph::PropertyGraphError::LowConfidence {
                    node_id,
                    confidence,
                    threshold,
                } => json!({
                    "error": {
                        "code": "LowConfidenceError",
                        "node_id": node_id,
                        "confidence": confidence,
                        "threshold": threshold,
                        "message": format!("low confidence on node '{node_id}': {confidence} < threshold {threshold}")
                    }
                }),
                temper_graph::PropertyGraphError::NodeNotFound(id) => {
                    error_response("NotFoundError", &format!("node not found: {id}"))
                }
                other => error_response("Error", &other.to_string()),
            };
        }

        // Return immediate children
        let children = pg.get_children(node_id);
        let nodes: Vec<Value> = children.iter().map(|n| node_to_json(n)).collect();
        let edges: Vec<Value> = pg
            .get_adjacent(node_id, "CONTAINS")
            .iter()
            .map(|e| edge_to_json(e))
            .collect();

        json!({ "nodes": nodes, "edges": edges })
    }

    fn tool_get_adjacent(&self, args: &Value) -> Value {
        let node_id = match args.get("node_id").and_then(Value::as_str) {
            Some(id) => id,
            None => return error_response("InvalidParams", "missing required 'node_id'"),
        };
        let edge_type = match args.get("edge_type").and_then(Value::as_str) {
            Some(et) => et,
            None => return error_response("InvalidParams", "missing required 'edge_type'"),
        };

        let pg = self.property_graph.lock().expect("lock");
        let edges = pg.get_adjacent(node_id, edge_type);
        let results: Vec<Value> = edges
            .iter()
            .map(|e| {
                json!({
                    "edge_id": e.id,
                    "to_node_id": e.to_id,
                    "action": e.action,
                    "concurrency": e.concurrency,
                    "branch_id": e.branch_id,
                })
            })
            .collect();
        json!(results)
    }

    fn tool_get_provenance(&self, args: &Value) -> Value {
        let field_name = match args.get("field_name").and_then(Value::as_str) {
            Some(f) => f,
            None => return error_response("InvalidParams", "missing required 'field_name'"),
        };
        let node_id = args.get("node_id").and_then(Value::as_str);

        let prov = self.provenance_graph.lock().expect("lock");
        let subgraph = prov.get_provenance(field_name, node_id);

        let edges: Vec<Value> = subgraph
            .edges
            .iter()
            .map(|e| {
                json!({
                    "id": e.id,
                    "kind": e.kind,
                    "from_node": e.from_node,
                    "to_node": e.to_node,
                })
            })
            .collect();
        let nodes: Vec<Value> = subgraph
            .nodes
            .iter()
            .map(|n| {
                json!({
                    "id": n.id,
                    "service": n.service,
                    "field_name": n.field_name,
                    "state_or_transition": n.state_or_transition,
                })
            })
            .collect();

        json!({ "edges": edges, "nodes": nodes })
    }

    /// Get IOA spec content for an entity.
    ///
    /// Tries HTTP GET to the Temper server first, falls back to reading from
    /// `.flow/specs/{entity}.ioa.toml` on disk.
    fn tool_get_ioa_spec(&self, args: &Value) -> Value {
        let entity = match args.get("entity").and_then(Value::as_str) {
            Some(e) => e,
            None => return error_response("InvalidParams", "missing required 'entity'"),
        };
        let tenant = args.get("tenant").and_then(Value::as_str).unwrap_or("default");
        let spec_file = format!("{entity}.ioa.toml");

        // Try HTTP GET to Temper server
        if let Some(content) = fetch_spec_from_server(tenant, entity) {
            return json!({
                "spec_file": spec_file,
                "content": content,
            });
        }

        // Fallback: read from .flow/specs/ directory
        if let Some(ref store) = self.store {
            let s = store.lock().expect("lock");
            let spec_path = s.data_dir().join("specs").join(&spec_file);
            if let Ok(content) = std::fs::read_to_string(&spec_path) {
                return json!({
                    "spec_file": spec_file,
                    "content": content,
                });
            }
        }

        // Also try CWD-relative .flow/specs/
        let local_path = format!(".flow/specs/{spec_file}");
        if let Ok(content) = std::fs::read_to_string(&local_path) {
            return json!({
                "spec_file": spec_file,
                "content": content,
            });
        }

        json!({
            "spec_file": spec_file,
            "content": null,
            "error": "Spec not found",
        })
    }

    fn tool_get_parent(&self, args: &Value) -> Value {
        let node_id = match args.get("node_id").and_then(Value::as_str) {
            Some(id) => id,
            None => return error_response("InvalidParams", "missing required 'node_id'"),
        };

        let pg = self.property_graph.lock().expect("lock");
        match pg.get_parent(node_id) {
            Some(parent) => node_to_json(parent),
            None => error_response(
                "NotFoundError",
                &format!("no parent found for node '{node_id}'"),
            ),
        }
    }

    fn tool_get_verification_flows(&self, _args: &Value) -> Value {
        // Stub: returns empty vec until verification engine integration
        json!([])
    }

    /// Return persistence and graph status information.
    fn tool_graph_status(&self) -> Value {
        let pg = self.property_graph.lock().expect("lock");
        let node_count = pg.all_nodes().count();
        let edge_count = pg.all_edges().count();
        drop(pg);

        let persistence = if let Some(ref store) = self.store {
            let s = store.lock().expect("lock");
            let status = s.status();
            json!({
                "persistent": true,
                "data_dir": status["data_dir"],
                "events_path": status["events_path"],
                "replay_count": status["replay_count"],
                "total_events": status["total_events"],
                "session_events": status["session_events"],
            })
        } else {
            json!({
                "persistent": false,
                "message": "no --data directory configured; graph is in-memory only"
            })
        };

        json!({
            "node_count": node_count,
            "edge_count": edge_count,
            "persistence": persistence,
        })
    }

    // -----------------------------------------------------------------------
    // Persistence-aware append (with proposal routing)
    // -----------------------------------------------------------------------

    /// Append an event, routing through the `RepresentationManager`.
    ///
    /// If a proposal is active, the event goes to the proposal log.
    /// Otherwise it goes to the persistent store (if configured) or the
    /// in-memory event log.
    ///
    /// In all cases, the event is applied to the shared property graph and
    /// query engine so the combined read view stays current.
    fn append_event(&self, event: Event) -> Result<(), String> {
        let is_proposal_active = {
            let repr = self.representation.lock().expect("lock");
            repr.is_proposal_active()
        };

        if is_proposal_active {
            // Route to proposal log via RepresentationManager
            let mut repr = self.representation.lock().expect("lock");
            repr.append_event(event.clone()).map_err(|e| e.to_string())?;
        } else if let Some(ref store) = self.store {
            // Base path: persist to store
            store
                .lock()
                .expect("lock")
                .append(event.clone())
                .map_err(|e| e.to_string())?;
        } else {
            // In-memory fallback
            self.event_log
                .lock()
                .expect("lock")
                .append(event.clone())
                .map_err(|e| e.to_string())?;
        }

        // Always apply to shared property graph + query engine
        self.property_graph
            .lock()
            .expect("lock")
            .apply_event(&event)
            .map_err(|e| e.to_string())?;
        let pg = self.property_graph.lock().expect("lock");
        self.query_engine.lock().expect("lock").on_event(&event, &pg);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Write tools
    // -----------------------------------------------------------------------

    fn tool_write_node(&self, args: &Value) -> Value {
        let node = match args.get("node") {
            Some(n) => n,
            None => return error_response("InvalidParams", "missing required 'node'"),
        };

        let layer = node
            .get("layer")
            .and_then(Value::as_str)
            .unwrap_or("COMPONENT")
            .to_string();
        let node_type = node
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("STATE")
            .to_string();
        let parent_id = node
            .get("parent_id")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        let name = node.get("name").and_then(Value::as_str).map(|s| s.to_string());
        let layer_binding = node.get("layer_binding");

        let node_id = format!("n-{}", new_uuid());
        let now = "2026-01-01T00:00:00Z".to_string();

        let created = Event::NodeCreated {
            id: node_id.clone(),
            parent_id: parent_id.clone(),
            layer: layer.clone(),
            node_type: node_type.clone(),
            timestamp: now.clone(),
        };

        if let Err(e) = self.append_event(created) {
            return error_response("Error", &e);
        }

        // Emit NodeLayerBound if layer_binding or name provided
        let binding_spec = layer_binding.and_then(|b| b.get("spec")).and_then(Value::as_str).unwrap_or("").to_string();
        let binding_entity = layer_binding.and_then(|b| b.get("entity")).and_then(Value::as_str)
            .or(name.as_deref()).unwrap_or("").to_string();
        let binding_state = layer_binding.and_then(|b| b.get("state")).and_then(Value::as_str)
            .map(|s| s.to_string());

        if !binding_entity.is_empty() {
            let bound = Event::NodeLayerBound {
                node_id: node_id.clone(),
                spec: binding_spec,
                entity: binding_entity,
                state_or_action: binding_state,
            };
            if let Err(e) = self.append_event(bound) {
                return error_response("Error", &e);
            }
        }

        json!({ "node_id": node_id })
    }

    fn tool_write_edge(&self, args: &Value) -> Value {
        let edge = match args.get("edge") {
            Some(e) => e,
            None => return error_response("InvalidParams", "missing required 'edge'"),
        };

        let from_id = match edge.get("from_id").and_then(Value::as_str) {
            Some(id) => id.to_string(),
            None => return error_response("InvalidParams", "missing required 'edge.from_id'"),
        };
        let to_id = match edge.get("to_id").and_then(Value::as_str) {
            Some(id) => id.to_string(),
            None => return error_response("InvalidParams", "missing required 'edge.to_id'"),
        };
        let edge_type = edge
            .get("edge_type")
            .and_then(Value::as_str)
            .unwrap_or("FLOW")
            .to_string();
        let action = edge.get("action").and_then(Value::as_str).map(String::from);
        let concurrency = edge
            .get("concurrency")
            .and_then(Value::as_str)
            .map(String::from);
        let branch_id = edge
            .get("branch_id")
            .and_then(Value::as_str)
            .map(String::from);

        let edge_id = format!("e-{}", new_uuid());

        let event = Event::EdgeCreated {
            id: edge_id.clone(),
            from_id,
            to_id,
            edge_type,
            action,
            concurrency,
            branch_id,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        };

        if let Err(e) = self.append_event(event) {
            return error_response("Error", &e);
        }

        json!({ "edge_id": edge_id })
    }

    fn tool_write_spec_update(&self, args: &Value) -> Value {
        let spec_file = match args.get("spec").and_then(Value::as_str) {
            Some(s) => s.to_string(),
            None => return error_response("InvalidParams", "missing required 'spec'"),
        };
        let entity = args.get("entity").and_then(Value::as_str).unwrap_or("");
        let change = args.get("change").cloned().unwrap_or(json!({}));

        // If proposal is active and spec content is present, try validate-inline
        let is_proposal_active = {
            let repr = self.representation.lock().expect("lock");
            repr.is_proposal_active()
        };

        if is_proposal_active {
            if let Some(content) = change.get("content").and_then(Value::as_str) {
                if let Some(errors) = validate_spec_inline(entity, content) {
                    if !errors.is_empty() {
                        return json!({
                            "error": {
                                "code": "SpecValidationError",
                                "message": "Spec validation failed — change not logged",
                                "details": errors,
                            }
                        });
                    }
                }
                // If validate_spec_inline returns None, server not reachable — log anyway
            }
        }

        let event = Event::SpecUpdated {
            spec_file,
            change,
        };

        match self.append_event(event) {
            Ok(()) => json!(null),
            Err(e) => error_response("Error", &e),
        }
    }

    // -----------------------------------------------------------------------
    // Proposal tools
    // -----------------------------------------------------------------------

    /// Create a new proposal and set it as the active write target.
    fn tool_create_proposal(&self, args: &Value) -> Value {
        let name = match args.get("name").and_then(Value::as_str) {
            Some(n) => n,
            None => return error_response("InvalidParams", "missing required 'name'"),
        };
        let rationale = args.get("rationale").and_then(Value::as_str);

        let mut repr = self.representation.lock().expect("lock");
        match repr.create_proposal(name, rationale) {
            Ok(id) => json!({ "proposal_id": id }),
            Err(e) => error_response("ProposalError", &e.to_string()),
        }
    }

    /// Finalize the active proposal and generate a handoff document.
    fn tool_end_proposal(&self, _args: &Value) -> Value {
        let mut repr = self.representation.lock().expect("lock");
        let proposal_id = match repr.end_proposal() {
            Ok(id) => id,
            Err(e) => return error_response("ProposalError", &e.to_string()),
        };

        // Generate handoff.md from proposal event log
        let handoff_path = match self.generate_handoff(&repr, &proposal_id) {
            Ok(path) => path,
            Err(e) => {
                return json!({
                    "proposal_id": proposal_id,
                    "handoff_path": null,
                    "handoff_error": e,
                });
            }
        };

        json!({
            "proposal_id": proposal_id,
            "handoff_path": handoff_path,
        })
    }

    /// Discard a proposal by ID.
    fn tool_discard_proposal(&self, args: &Value) -> Value {
        let id = match args.get("id").and_then(Value::as_str) {
            Some(id) => id,
            None => return error_response("InvalidParams", "missing required 'id'"),
        };

        let mut repr = self.representation.lock().expect("lock");
        match repr.discard_proposal(id) {
            Ok(()) => json!({ "discarded": true }),
            Err(e) => error_response("ProposalError", &e.to_string()),
        }
    }

    /// List all proposals, optionally filtered by status.
    fn tool_list_proposals(&self, args: &Value) -> Value {
        let status_filter = args.get("status").and_then(Value::as_str);

        let repr = self.representation.lock().expect("lock");
        match repr.list_proposals() {
            Ok(proposals) => {
                let filtered: Vec<Value> = proposals
                    .into_iter()
                    .filter(|p| {
                        match status_filter {
                            Some("open") => p.status == temper_graph::ProposalStatus::Open,
                            Some("closed") => p.status == temper_graph::ProposalStatus::Closed,
                            _ => true,
                        }
                    })
                    .map(|p| {
                        json!({
                            "id": p.id,
                            "name": p.name,
                            "status": format!("{:?}", p.status),
                            "based_on_ref": p.based_on_ref,
                            "created_at": p.created_at,
                            "rationale": p.rationale,
                        })
                    })
                    .collect();
                json!(filtered)
            }
            Err(e) => error_response("ProposalError", &e.to_string()),
        }
    }

    /// Get full details of a proposal including its event log summary.
    fn tool_get_proposal(&self, args: &Value) -> Value {
        let id = match args.get("id").and_then(Value::as_str) {
            Some(id) => id,
            None => return error_response("InvalidParams", "missing required 'id'"),
        };

        let repr = self.representation.lock().expect("lock");
        let store = match repr.proposal_store() {
            Some(s) => s,
            None => return error_response("ProposalError", "proposal store not configured"),
        };

        let meta = match store.load_meta(id) {
            Ok(m) => m,
            Err(e) => return error_response("ProposalError", &e.to_string()),
        };

        let log = match store.open_log(id) {
            Ok(l) => l,
            Err(e) => return error_response("ProposalError", &e.to_string()),
        };

        let changes = summarize_event_log(&log);

        json!({
            "id": meta.id,
            "name": meta.name,
            "status": format!("{:?}", meta.status),
            "based_on_ref": meta.based_on_ref,
            "created_at": meta.created_at,
            "rationale": meta.rationale,
            "event_count": log.current_position(),
            "changes": changes,
        })
    }

    // -----------------------------------------------------------------------
    // Handoff generation
    // -----------------------------------------------------------------------

    /// Generate a handoff.md document for a closed proposal.
    fn generate_handoff(
        &self,
        repr: &RepresentationManager,
        proposal_id: &str,
    ) -> Result<String, String> {
        let store = repr.proposal_store().ok_or("proposal store not configured")?;
        let meta = store.load_meta(proposal_id).map_err(|e| e.to_string())?;
        let log = store.open_log(proposal_id).map_err(|e| e.to_string())?;

        let mut md = String::new();
        md.push_str(&format!("# Proposal: {}\n\n", meta.name));
        if let Some(ref rationale) = meta.rationale {
            md.push_str(&format!("**Rationale:** {rationale}\n\n"));
        }
        md.push_str(&format!("**Status:** {:?}\n", meta.status));
        md.push_str(&format!("**Based on ref:** {}\n", meta.based_on_ref));
        md.push_str(&format!("**Created:** {}\n\n", meta.created_at));
        md.push_str("## Changes\n\n");

        // First pass: build node_id → human name map from NodeLayerBound events
        use std::collections::HashMap;
        let mut node_names: HashMap<String, String> = HashMap::new();
        for (_pos, event) in log.read_from(0) {
            if let Event::NodeLayerBound { node_id, entity, state_or_action, .. } = event {
                let name = if let Some(s) = state_or_action {
                    format!("{entity}.{s}")
                } else {
                    entity.clone()
                };
                node_names.insert(node_id.clone(), name);
            }
        }
        let node_name = |id: &str| node_names.get(id).cloned().unwrap_or_else(|| id.to_string());

        // Second pass: render changes using names where available
        let mut skip_next_binding = std::collections::HashSet::new();
        for (_pos, event) in log.read_from(0) {
            match event {
                Event::NodeCreated { id, layer, node_type, .. } => {
                    let name = node_name(id);
                    md.push_str(&format!("- **Added {layer}:** `{name}` ({node_type})\n"));
                    if node_names.contains_key(id.as_str()) {
                        skip_next_binding.insert(id.clone());
                    }
                }
                Event::NodeLayerBound { node_id, .. } if skip_next_binding.contains(node_id) => {
                    // already merged into the NodeCreated line above
                }
                Event::NodeLayerBound { node_id, entity, state_or_action, .. } => {
                    let state_str = state_or_action.as_ref().map_or(String::new(), |s| format!(" state `{s}`"));
                    md.push_str(&format!("  - `{node_id}` → {entity}{state_str}\n"));
                }
                Event::EdgeCreated { from_id, to_id, action, .. } => {
                    let from = node_name(from_id);
                    let to = node_name(to_id);
                    let action_str = action.as_ref().map_or(String::new(), |a| format!(": {a}"));
                    md.push_str(&format!("- **Added transition{action_str}** — `{from}` → `{to}`\n"));
                }
                Event::SpecUpdated { spec_file, change } => {
                    md.push_str(&format!("\n### IOA Spec change: `{spec_file}`\n\n"));
                    if let Some(before) = change.get("before").and_then(Value::as_str) {
                        md.push_str("**Before:**\n```toml\n");
                        md.push_str(before);
                        md.push_str("\n```\n\n");
                    }
                    if let Some(after) = change.get("after").and_then(Value::as_str) {
                        md.push_str("**After:**\n```toml\n");
                        md.push_str(after);
                        md.push_str("\n```\n");
                    }
                }
                _ => {}
            }
        }

        // Affected source files (from impl_refs on touched base nodes)
        let affected_files: Vec<String> = {
            let graph = self.property_graph.lock().unwrap();
            let mut files = std::collections::BTreeSet::new();
            for node_id in node_names.keys() {
                if let Some(node) = graph.load_node(node_id) {
                    for r in &node.impl_refs {
                        files.insert(r.file.clone());
                    }
                }
            }
            files.into_iter().collect()
        };
        if !affected_files.is_empty() {
            md.push_str("\n## Affected Source Files\n\n");
            for f in &affected_files {
                md.push_str(&format!("- `{f}`\n"));
            }
        }

        // Write handoff to proposal directory
        let proposal_dir = store.proposals_dir().join(proposal_id);
        let handoff_path = proposal_dir.join("handoff.md");
        std::fs::write(&handoff_path, &md).map_err(|e| e.to_string())?;

        Ok(handoff_path.display().to_string())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Serialize a Node to JSON.
fn node_to_json(node: &Node) -> Value {
    serde_json::to_value(node).unwrap_or(json!(null))
}

/// Serialize an Edge to JSON.
fn edge_to_json(edge: &Edge) -> Value {
    serde_json::to_value(edge).unwrap_or(json!(null))
}

/// Build a structured error response.
fn error_response(code: &str, message: &str) -> Value {
    json!({
        "error": {
            "code": code,
            "message": message,
        }
    })
}

/// Generate a new UUID v4.
fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Summarize events from a proposal log into a JSON array of change descriptions.
fn summarize_event_log(log: &EventLog) -> Vec<Value> {
    let mut changes = Vec::new();
    for (_pos, event) in log.read_from(0) {
        let summary = match event {
            Event::NodeCreated { id, layer, node_type, .. } => {
                json!({ "type": "node_created", "id": id, "layer": layer, "node_type": node_type })
            }
            Event::NodeLayerBound { node_id, entity, .. } => {
                json!({ "type": "node_bound", "node_id": node_id, "entity": entity })
            }
            Event::EdgeCreated { id, from_id, to_id, edge_type, action, .. } => {
                json!({ "type": "edge_created", "id": id, "from_id": from_id, "to_id": to_id, "edge_type": edge_type, "action": action })
            }
            Event::SpecUpdated { spec_file, .. } => {
                json!({ "type": "spec_updated", "spec_file": spec_file })
            }
            other => {
                json!({ "type": format!("{:?}", std::mem::discriminant(other)) })
            }
        };
        changes.push(summary);
    }
    changes
}

/// Try to fetch a spec from the Temper server via a blocking HTTP GET.
///
/// Returns `None` if the server is not reachable or returns a non-200 status.
fn fetch_spec_from_server(tenant: &str, entity: &str) -> Option<String> {
    use std::net::TcpStream;
    use std::time::Duration;

    let addr = "127.0.0.1:3333";
    let path = format!("/api/specs/{tenant}/{entity}.ioa.toml");

    let mut stream = TcpStream::connect_timeout(
        &addr.parse().ok()?,
        Duration::from_millis(500),
    ).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;

    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost:3333\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;

    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;

    // Check for 200 OK
    if response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200") {
        let body_start = response.find("\r\n\r\n")? + 4;
        Some(response[body_start..].to_string())
    } else {
        None
    }
}

/// Try to validate a spec via the Temper server's validate-inline endpoint.
///
/// Fetches the current CSDL from the server, then POSTs `{ tenant, specs: { model.csdl.xml,
/// <entity>.ioa.toml } }` to `/api/specs/validate-inline`.  Reads the streaming NDJSON response
/// and returns the summary from the last `"type":"summary"` line.
///
/// Returns `Some(errors)` if the server responded (empty vec = valid).
/// Returns `None` if the server is not reachable or CSDL can't be fetched (best-effort).
fn validate_spec_inline(entity: &str, content: &str) -> Option<Vec<String>> {
    use std::net::TcpStream;
    use std::time::Duration;

    // Fetch current CSDL from disk — required by validate-inline.
    // The Temper server has no GET endpoint for CSDL, so we read from .flow/specs/.
    let csdl = std::fs::read_to_string(".flow/specs/model.csdl.xml").ok()?;

    let spec_file = format!("{entity}.ioa.toml");
    let body = serde_json::json!({
        "tenant": "_validate",
        "specs": {
            "model.csdl.xml": csdl,
            spec_file: content,
        }
    });
    let body_str = body.to_string();

    let addr = "127.0.0.1:3333";
    let mut stream = TcpStream::connect_timeout(
        &addr.parse().ok()?,
        Duration::from_millis(500),
    ).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok()?;

    let request = format!(
        "POST /api/specs/validate-inline HTTP/1.1\r\nHost: localhost:3333\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_str.len(),
        body_str,
    );
    stream.write_all(request.as_bytes()).ok()?;

    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;

    // Response is streaming NDJSON after the HTTP headers.
    if !response.starts_with("HTTP/1.1 200") && !response.starts_with("HTTP/1.0 200") {
        // Non-200 means lint/parse error — extract body as error message.
        if let Some(body_start) = response.find("\r\n\r\n") {
            let body = response[body_start + 4..].trim();
            return Some(vec![format!("Spec rejected: {body}")]);
        }
        return Some(vec!["Spec validation failed (server error)".to_string()]);
    }

    let body_start = response.find("\r\n\r\n")? + 4;
    let ndjson_body = &response[body_start..];

    // Find the last "summary" line in the NDJSON stream.
    for line in ndjson_body.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            if parsed.get("type").and_then(Value::as_str) == Some("summary") {
                let all_passed = parsed.get("all_passed").and_then(Value::as_bool).unwrap_or(true);
                if all_passed {
                    return Some(Vec::new());
                }
                // Collect per-entity failure summaries from the entities map.
                let mut errors = Vec::new();
                if let Some(entities) = parsed.get("entities").and_then(Value::as_object) {
                    for (ent, passed) in entities {
                        if passed.as_bool() == Some(false) {
                            errors.push(format!("{ent}: verification failed"));
                        }
                    }
                }
                if errors.is_empty() {
                    errors.push("Spec validation failed".to_string());
                }
                return Some(errors);
            }
        }
    }

    // No summary line found — best-effort, allow write.
    None
}

// ---------------------------------------------------------------------------
// Tool definitions
// ---------------------------------------------------------------------------

/// Return the names of all graph tools for dispatch routing.
pub fn graph_tool_names() -> &'static [&'static str] {
    &[
        "graph_query", "load_node", "load_subgraph", "get_adjacent",
        "get_provenance", "get_ioa_spec", "get_parent", "get_verification_flows",
        "graph_status", "write_node", "write_edge", "write_spec_update",
        "create_proposal", "end_proposal", "discard_proposal",
        "list_proposals", "get_proposal",
    ]
}

/// Return the JSON schema definitions for all graph tools.
pub fn graph_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "graph_query",
            "description": "Full-text and structured search across the Newton property graph.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query string" },
                    "filters": {
                        "type": "object",
                        "description": "Optional structured filters (layer, node_type, confidence_min, etc.)",
                        "properties": {
                            "layer": { "type": "string" },
                            "node_type": { "type": "string" },
                            "confidence_min": { "type": "number" },
                            "service": { "type": "string" },
                            "has_probe": { "type": "boolean" },
                            "has_gap": { "type": "boolean" },
                            "limit": { "type": "integer" }
                        }
                    },
                    "context_node_id": { "type": "string", "description": "Optional node ID for proximity boosting" }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "load_node",
            "description": "Load a single node's full content from the property graph.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Node ID to load" }
                },
                "required": ["node_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "load_subgraph",
            "description": "Load immediate children of a node via CONTAINS edges. Marks node as loaded.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Node ID whose children to load" },
                    "override_confidence": { "type": "boolean", "description": "Bypass low-confidence check" }
                },
                "required": ["node_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_adjacent",
            "description": "Get all edges of a given type from a node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Source node ID" },
                    "edge_type": { "type": "string", "enum": ["FLOW", "CONTAINS", "CROSS_BRANCH_DEP"], "description": "Edge type to filter" }
                },
                "required": ["node_id", "edge_type"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_provenance",
            "description": "Field ownership query — WRITES, READS, PERSISTS, DERIVES edges.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "field_name": { "type": "string", "description": "Field name to query provenance for" },
                    "node_id": { "type": "string", "description": "Optional node ID to scope by service" }
                },
                "required": ["field_name"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_ioa_spec",
            "description": "Get the current IOA TOML spec for an entity from the Temper server.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entity": { "type": "string", "description": "Entity name, e.g. 'VCluster'" },
                    "tenant": { "type": "string", "description": "Tenant name (defaults to 'default')" }
                },
                "required": ["entity"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_parent",
            "description": "Load parent node via parent_id. O(1) — no graph query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Child node ID" }
                },
                "required": ["node_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_verification_flows",
            "description": "Verification flows passing through a node. Returns empty list if verification engine not yet run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Node ID" }
                },
                "required": ["node_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "write_node",
            "description": "Create a new node in the property graph. Routes to the active proposal if one is open, otherwise writes to the base graph.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node": {
                        "type": "object",
                        "description": "Node specification",
                        "properties": {
                            "layer": { "type": "string", "description": "SERVICE, COMPONENT, ENTITY, FUNCTION, UI_STATE" },
                            "type": { "type": "string", "description": "STATE, PROBE_POINT, INTEGRATION_POINT" },
                            "parent_id": { "type": "string" },
                            "name": { "type": "string", "description": "Human-readable name (used in graph_query)" },
                            "layer_binding": {
                                "type": "object",
                                "description": "Link to IOA spec entity/state — makes node searchable",
                                "properties": {
                                    "spec": { "type": "string" },
                                    "entity": { "type": "string" },
                                    "state": { "type": "string" }
                                }
                            }
                        }
                    }
                },
                "required": ["node"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "write_edge",
            "description": "Create a new edge in the property graph. Routes to the active proposal if one is open, otherwise writes to the base graph.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "edge": {
                        "type": "object",
                        "description": "Edge specification",
                        "properties": {
                            "from_id": { "type": "string" },
                            "to_id": { "type": "string" },
                            "edge_type": { "type": "string" },
                            "action": { "type": "string" },
                            "concurrency": { "type": "string" },
                            "branch_id": { "type": "string" }
                        },
                        "required": ["from_id", "to_id"]
                    }
                },
                "required": ["edge"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "write_spec_update",
            "description": "Apply a change to an IOA spec. Routes to the active proposal if one is open. Validates against the Temper server when a proposal is active.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "spec": { "type": "string", "description": "Spec file name" },
                    "entity": { "type": "string", "description": "Entity name" },
                    "change": { "type": "object", "description": "Spec change object" }
                },
                "required": ["spec", "entity", "change"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "create_proposal",
            "description": "Start a new proposal. Subsequent write_node/write_edge calls route to the proposal log instead of the base graph.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Short descriptive name for the proposal" },
                    "rationale": { "type": "string", "description": "Why this change is being proposed" }
                },
                "required": ["name"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "end_proposal",
            "description": "Finalize the active proposal and generate a coding agent handoff document.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discard_proposal",
            "description": "Discard a proposal (deletes it permanently).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Proposal ID to discard" }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "list_proposals",
            "description": "List all proposals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["open", "closed"], "description": "Filter by status" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_proposal",
            "description": "Get full details of a proposal including its changes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "graph_status",
            "description": "Return graph status: node/edge counts, persistence info (data_dir, replay count, session events).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }
        }),
    ]
}
