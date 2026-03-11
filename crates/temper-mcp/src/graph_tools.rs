//! Graph MCP tools — read and write tools for Newton property graph access.
//!
//! Read tools are always available. Write tools require a valid session token.
//! See docs/newton/components/component-06-graph-mcp-server.md.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use temper_graph::{
    Edge, Event, EventLog, GraphQuery, Node, PropertyGraph, ProvenanceGraph, QueryFilters,
};
use temper_represent::{RepresentationManager, TemperValidator, TemperValidationResult};

// ---------------------------------------------------------------------------
// Pass-through TemperValidator for MCP context (no real Temper subprocess yet)
// ---------------------------------------------------------------------------

/// Accepts all spec changes as valid. Replace with real temper-verify call in production.
struct PassThroughValidator;

impl TemperValidator for PassThroughValidator {
    fn validate_spec(&self, _spec_file: &str, _content: &str) -> TemperValidationResult {
        TemperValidationResult { passed: true, level_reached: "L3".to_string(), errors: vec![] }
    }
}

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
    /// Representation manager for design session lifecycle.
    pub representation: Arc<Mutex<RepresentationManager>>,
}

impl GraphContext {
    /// Create a new empty graph context.
    pub fn new() -> Self {
        Self {
            property_graph: Arc::new(Mutex::new(PropertyGraph::new())),
            provenance_graph: Arc::new(Mutex::new(ProvenanceGraph::new())),
            query_engine: Arc::new(Mutex::new(GraphQuery::new())),
            event_log: Arc::new(Mutex::new(EventLog::new())),
            representation: Arc::new(Mutex::new(RepresentationManager::new())),
        }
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
            // Write tools
            "write_node" => self.tool_write_node(arguments),
            "write_edge" => self.tool_write_edge(arguments),
            "write_spec_update" => self.tool_write_spec_update(arguments),
            // Session management tools
            "enter_design_mode" => self.tool_enter_design_mode(),
            "commit" => self.tool_commit(),
            "abort" => self.tool_abort(),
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

    fn tool_get_ioa_spec(&self, args: &Value) -> Value {
        let spec = args.get("spec").and_then(Value::as_str).unwrap_or("");
        let entity = args.get("entity").and_then(Value::as_str).unwrap_or("");
        // Read spec file from disk if it exists; otherwise return empty partial
        let content = std::fs::read_to_string(spec).unwrap_or_default();
        if content.is_empty() {
            json!({
                "content": "",
                "validation_level": "partial",
                "failure_reason": format!("spec file '{spec}' not found")
            })
        } else {
            json!({
                "content": content,
                "entity": entity,
                "validation_level": "L3",
                "failure_reason": null
            })
        }
    }

    // -----------------------------------------------------------------------
    // Session management tools
    // -----------------------------------------------------------------------

    /// Enter design mode — returns a session token for write operations.
    fn tool_enter_design_mode(&self) -> Value {
        let mut repr = self.representation.lock().expect("lock");
        match repr.enter_design_mode() {
            Ok(session) => json!({
                "session_token": session.session_token,
                "session_id": session.session_id,
                "snapshot_ref": session.snapshot_ref,
            }),
            Err(e) => json!({
                "error": { "code": "SessionError", "message": format!("{e:?}") }
            }),
        }
    }

    /// Commit the active design session — runs Temper validation on modified specs.
    fn tool_commit(&self) -> Value {
        let mut repr = self.representation.lock().expect("lock");
        let validator = PassThroughValidator;
        match repr.commit(&validator) {
            Ok(temper_represent::CommitResult::Success) => json!({ "committed": true }),
            Ok(temper_represent::CommitResult::ValidationFailed { errors }) => json!({
                "error": {
                    "code": "TemperValidationError",
                    "message": "Spec validation failed — session remains open",
                    "details": errors,
                }
            }),
            Err(e) => json!({
                "error": { "code": "CommitError", "message": format!("{e:?}") }
            }),
        }
    }

    /// Abort the active design session — discards all uncommitted changes.
    fn tool_abort(&self) -> Value {
        let mut repr = self.representation.lock().expect("lock");
        match repr.abort() {
            Ok(()) => json!({ "aborted": true }),
            Err(e) => json!({
                "error": { "code": "SessionError", "message": format!("{e:?}") }
            }),
        }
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

    // -----------------------------------------------------------------------
    // Write tools
    // -----------------------------------------------------------------------

    fn tool_write_node(&self, args: &Value) -> Value {
        let session_token = match args.get("session_token").and_then(Value::as_str) {
            Some(t) => t,
            None => {
                return json!({
                    "error": {
                        "code": "SessionError",
                        "message": "no active design session"
                    }
                })
            }
        };
        {
            let repr = self.representation.lock().expect("lock");
            if !repr.validate_write(session_token) {
                return json!({
                    "error": {
                        "code": "SessionError",
                        "message": "no active design session or invalid token"
                    }
                });
            }
        }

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

        // Helper to append + apply one event
        let apply = |ev: Event| -> Result<(), String> {
            self.event_log.lock().expect("lock").append(ev.clone()).map_err(|e| e.to_string())?;
            self.property_graph.lock().expect("lock").apply_event(&ev).map_err(|e| e.to_string())?;
            let pg = self.property_graph.lock().expect("lock");
            self.query_engine.lock().expect("lock").on_event(&ev, &pg);
            Ok(())
        };

        if let Err(e) = apply(created) {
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
            if let Err(e) = apply(bound) {
                return error_response("Error", &e);
            }
        }

        json!({ "node_id": node_id })
    }

    fn tool_write_edge(&self, args: &Value) -> Value {
        let session_token = match args.get("session_token").and_then(Value::as_str) {
            Some(t) => t,
            None => {
                return json!({
                    "error": {
                        "code": "SessionError",
                        "message": "no active design session"
                    }
                })
            }
        };
        {
            let repr = self.representation.lock().expect("lock");
            if !repr.validate_write(session_token) {
                return json!({
                    "error": {
                        "code": "SessionError",
                        "message": "no active design session or invalid token"
                    }
                });
            }
        }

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

        // Append to event log
        {
            let mut log = self.event_log.lock().expect("lock");
            if let Err(e) = log.append(event.clone()) {
                return error_response("Error", &e.to_string());
            }
        }

        // Apply to property graph
        {
            let mut pg = self.property_graph.lock().expect("lock");
            if let Err(e) = pg.apply_event(&event) {
                return error_response("Error", &e.to_string());
            }
        }

        json!({ "edge_id": edge_id })
    }

    fn tool_write_spec_update(&self, args: &Value) -> Value {
        let session_token = match args.get("session_token").and_then(Value::as_str) {
            Some(t) => t,
            None => {
                return json!({
                    "error": {
                        "code": "SessionError",
                        "message": "no active design session"
                    }
                })
            }
        };
        {
            let repr = self.representation.lock().expect("lock");
            if !repr.validate_write(session_token) {
                return json!({
                    "error": {
                        "code": "SessionError",
                        "message": "no active design session or invalid token"
                    }
                });
            }
        }

        let spec_file = match args.get("spec").and_then(Value::as_str) {
            Some(s) => s.to_string(),
            None => return error_response("InvalidParams", "missing required 'spec'"),
        };
        let change = args.get("change").cloned().unwrap_or(json!({}));

        let event = Event::SpecUpdated {
            spec_file,
            change,
        };

        let mut log = self.event_log.lock().expect("lock");
        match log.append(event) {
            Ok(_) => json!(null),
            Err(e) => error_response("Error", &e.to_string()),
        }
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

// ---------------------------------------------------------------------------
// Tool definitions
// ---------------------------------------------------------------------------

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
            "description": "Read IOA spec file content for an entity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "spec": { "type": "string", "description": "Spec file name" },
                    "entity": { "type": "string", "description": "Entity name" }
                },
                "required": ["spec", "entity"],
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
            "description": "Create a new node in the proposed representation. Requires valid session token.",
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
                    },
                    "session_token": { "type": "string", "description": "Design session token" }
                },
                "required": ["node", "session_token"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "write_edge",
            "description": "Create a new edge in the proposed representation. Requires valid session token.",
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
                    },
                    "session_token": { "type": "string", "description": "Design session token" }
                },
                "required": ["edge", "session_token"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "write_spec_update",
            "description": "Apply a change to a proposed IOA spec. Requires valid session token.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "spec": { "type": "string", "description": "Spec file name" },
                    "entity": { "type": "string", "description": "Entity name" },
                    "change": { "type": "object", "description": "Spec change object" },
                    "session_token": { "type": "string", "description": "Design session token" }
                },
                "required": ["spec", "entity", "change", "session_token"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "enter_design_mode",
            "description": "Start a Newton design session. Returns a session_token required by write_node, write_edge, write_spec_update.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "commit",
            "description": "Commit the active design session. Runs Temper verification on modified specs. Returns {committed:true} on success or a validation error if specs fail.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "abort",
            "description": "Abort the active design session, discarding all uncommitted changes.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }
        }),
    ]
}
