use std::sync::Arc;

use serde_json::{Value, json};

use crate::graph_tools::GraphContext;
use crate::protocol::dispatch_json_value;
use crate::runtime::RuntimeContext;
use crate::McpConfig;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn make_ctx_with_graph(graph_ctx: Arc<GraphContext>) -> RuntimeContext {
    let mut ctx = RuntimeContext::from_config(&McpConfig { enable_graph: false,
        temper_port: 3001,
        apps: vec![],
        data_dir: None,
    })
    .expect("ctx");
    ctx.graph_context = Some(graph_ctx);
    ctx
}

fn call_graph_tool(id: i64, tool: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": arguments
        }
    })
}

async fn rpc(ctx: &RuntimeContext, request: Value) -> Value {
    dispatch_json_value(ctx, request)
        .await
        .expect("response expected")
}

fn tool_result(response: &Value) -> (Value, bool) {
    let is_error = response
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = response
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("null");
    let parsed: Value = serde_json::from_str(text).unwrap_or(Value::String(text.to_string()));
    (parsed, is_error)
}

/// Seed a graph with test data via direct API calls.
fn seed_graph(graph_ctx: &GraphContext) {
    use temper_graph::Event;

    let events = vec![
        // Service S with subgraph_ref
        Event::NodeCreated {
            id: "S".to_string(),
            parent_id: None,
            layer: "SERVICE".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        // Component C1 child of S
        Event::NodeCreated {
            id: "C1".to_string(),
            parent_id: None,
            layer: "COMPONENT".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::ContainsRelAdded {
            parent_id: "S".to_string(),
            child_id: "C1".to_string(),
        },
        // C1 has a child C1a
        Event::NodeCreated {
            id: "C1a".to_string(),
            parent_id: None,
            layer: "FUNCTION".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::ContainsRelAdded {
            parent_id: "C1".to_string(),
            child_id: "C1a".to_string(),
        },
        // Component C2 child of S
        Event::NodeCreated {
            id: "C2".to_string(),
            parent_id: None,
            layer: "COMPONENT".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::ContainsRelAdded {
            parent_id: "S".to_string(),
            child_id: "C2".to_string(),
        },
        // Node A with FLOW edges to B and C, CONTAINS edge to D
        Event::NodeCreated {
            id: "A".to_string(),
            parent_id: None,
            layer: "COMPONENT".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::NodeCreated {
            id: "B".to_string(),
            parent_id: None,
            layer: "COMPONENT".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::NodeCreated {
            id: "C".to_string(),
            parent_id: None,
            layer: "COMPONENT".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::NodeCreated {
            id: "D".to_string(),
            parent_id: None,
            layer: "FUNCTION".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::EdgeCreated {
            id: "e-flow-ab".to_string(),
            from_id: "A".to_string(),
            to_id: "B".to_string(),
            edge_type: "FLOW".to_string(),
            action: Some("transition_ab".to_string()),
            concurrency: None,
            branch_id: None,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::EdgeCreated {
            id: "e-flow-ac".to_string(),
            from_id: "A".to_string(),
            to_id: "C".to_string(),
            edge_type: "FLOW".to_string(),
            action: Some("transition_ac".to_string()),
            concurrency: None,
            branch_id: None,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::EdgeCreated {
            id: "e-contains-ad".to_string(),
            from_id: "A".to_string(),
            to_id: "D".to_string(),
            edge_type: "CONTAINS".to_string(),
            action: None,
            concurrency: None,
            branch_id: None,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::ContainsRelAdded {
            parent_id: "A".to_string(),
            child_id: "D".to_string(),
        },
        // Node P (parent of Cp)
        Event::NodeCreated {
            id: "P".to_string(),
            parent_id: None,
            layer: "SERVICE".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        // Node Cp with parent_id = "P"
        Event::NodeCreated {
            id: "Cp".to_string(),
            parent_id: None,
            layer: "COMPONENT".to_string(),
            node_type: "STATE".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        },
        Event::ContainsRelAdded {
            parent_id: "P".to_string(),
            child_id: "Cp".to_string(),
        },
    ];

    let mut pg = graph_ctx.property_graph.lock().expect("lock");
    let mut el = graph_ctx.event_log.lock().expect("lock");
    let mut qe = graph_ctx.query_engine.lock().expect("lock");

    for event in &events {
        let _ = el.append(event.clone());
        let _ = pg.apply_event(event);
        qe.on_event(event, &pg);
    }
}

// ---------------------------------------------------------------------------
// Validation 1: load_node on stub
// ---------------------------------------------------------------------------

#[tokio::test]
async fn load_node_on_stub_returns_unloaded() {
    let graph_ctx = Arc::new(GraphContext::new());
    seed_graph(&graph_ctx);
    let ctx = make_ctx_with_graph(graph_ctx);

    let response = rpc(&ctx, call_graph_tool(1, "load_node", json!({"node_id": "S"}))).await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "load_node should succeed: {result:#}");
    assert_eq!(result["id"], "S");
    assert_eq!(result["loaded"], false);
}

// ---------------------------------------------------------------------------
// Validation 2: load_subgraph loads immediate children only
// ---------------------------------------------------------------------------

#[tokio::test]
async fn load_subgraph_loads_immediate_children_only() {
    let graph_ctx = Arc::new(GraphContext::new());
    seed_graph(&graph_ctx);
    let ctx = make_ctx_with_graph(graph_ctx.clone());

    let response = rpc(
        &ctx,
        call_graph_tool(2, "load_subgraph", json!({"node_id": "S"})),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "load_subgraph should succeed: {result:#}");

    // nodes array contains C1 and C2
    let nodes = result["nodes"].as_array().expect("nodes array");
    let node_ids: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n["id"].as_str())
        .collect();
    assert!(node_ids.contains(&"C1"), "should contain C1");
    assert!(node_ids.contains(&"C2"), "should contain C2");

    // C1's children (C1a) are NOT in the response
    assert!(
        !node_ids.contains(&"C1a"),
        "C1a should NOT be in response (only immediate children)"
    );

    // C1 is NOT loaded
    let c1 = nodes.iter().find(|n| n["id"] == "C1").expect("C1");
    assert_eq!(c1["loaded"], false, "C1 should remain unloaded");

    // S is now loaded
    let pg = graph_ctx.property_graph.lock().expect("lock");
    let s = pg.load_node("S").expect("S");
    assert!(s.loaded, "S should be marked as loaded after load_subgraph");
}

// ---------------------------------------------------------------------------
// Validation 3: get_adjacent edge type filtering
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_adjacent_filters_by_edge_type() {
    let graph_ctx = Arc::new(GraphContext::new());
    seed_graph(&graph_ctx);
    let ctx = make_ctx_with_graph(graph_ctx);

    // FLOW edges from A → should return 2 (B, C)
    let response = rpc(
        &ctx,
        call_graph_tool(3, "get_adjacent", json!({"node_id": "A", "edge_type": "FLOW"})),
    )
    .await;
    let (result, _) = tool_result(&response);
    let flow_edges = result.as_array().expect("array");
    assert_eq!(flow_edges.len(), 2, "A should have 2 FLOW edges");

    // CONTAINS edges from A → should return 1 (D)
    let response = rpc(
        &ctx,
        call_graph_tool(4, "get_adjacent", json!({"node_id": "A", "edge_type": "CONTAINS"})),
    )
    .await;
    let (result, _) = tool_result(&response);
    let contains_edges = result.as_array().expect("array");
    assert_eq!(contains_edges.len(), 1, "A should have 1 CONTAINS edge");
    assert_eq!(contains_edges[0]["to_node_id"], "D");

    // CROSS_BRANCH_DEP from A → should return empty
    let response = rpc(
        &ctx,
        call_graph_tool(
            5,
            "get_adjacent",
            json!({"node_id": "A", "edge_type": "CROSS_BRANCH_DEP"}),
        ),
    )
    .await;
    let (result, _) = tool_result(&response);
    let cbd_edges = result.as_array().expect("array");
    assert!(cbd_edges.is_empty(), "A should have 0 CROSS_BRANCH_DEP edges");
}

// ---------------------------------------------------------------------------
// Validation 4: get_parent O(1) path
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_parent_returns_parent_directly() {
    let graph_ctx = Arc::new(GraphContext::new());
    seed_graph(&graph_ctx);
    let ctx = make_ctx_with_graph(graph_ctx);

    let response = rpc(
        &ctx,
        call_graph_tool(6, "get_parent", json!({"node_id": "Cp"})),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "get_parent should succeed: {result:#}");
    assert_eq!(result["id"], "P", "parent of Cp should be P");
}

// ---------------------------------------------------------------------------
// Validation 5: Write succeeds without session token (no gating)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn write_node_succeeds_without_session_token() {
    let graph_ctx = Arc::new(GraphContext::new());
    let ctx = make_ctx_with_graph(graph_ctx.clone());

    let response = rpc(
        &ctx,
        call_graph_tool(
            7,
            "write_node",
            json!({
                "node": {"layer": "COMPONENT", "type": "STATE"}
            }),
        ),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "write_node should succeed without token: {result:#}");
    let node_id = result["node_id"].as_str().expect("node_id string");
    assert!(!node_id.is_empty(), "node_id should be non-empty");

    // Verify node was created
    let pg = graph_ctx.property_graph.lock().expect("lock");
    assert!(pg.load_node(node_id).is_some(), "node should exist");
}

// ---------------------------------------------------------------------------
// Validation 6: Write node creates and is loadable
// ---------------------------------------------------------------------------

#[tokio::test]
async fn write_node_creates_and_is_loadable() {
    let graph_ctx = Arc::new(GraphContext::new());
    let ctx = make_ctx_with_graph(graph_ctx.clone());

    let response = rpc(
        &ctx,
        call_graph_tool(
            8,
            "write_node",
            json!({
                "node": {"layer": "COMPONENT", "type": "STATE"}
            }),
        ),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "write_node should succeed: {result:#}");
    let node_id = result["node_id"].as_str().expect("node_id string");
    assert!(!node_id.is_empty(), "node_id should be non-empty");

    // Immediately load_node to verify it exists
    let response = rpc(
        &ctx,
        call_graph_tool(9, "load_node", json!({"node_id": node_id})),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "load_node should find the created node");
    assert_eq!(result["id"], node_id);
    assert_eq!(result["layer"], "COMPONENT");

    // Verify event log contains NodeCreated
    let el = graph_ctx.event_log.lock().expect("lock");
    assert!(el.current_position() > 0, "event log should have events");
}

// ---------------------------------------------------------------------------
// Write edge integration
// ---------------------------------------------------------------------------

#[tokio::test]
async fn write_edge_creates_and_is_queryable() {
    let graph_ctx = Arc::new(GraphContext::new());
    seed_graph(&graph_ctx);
    let ctx = make_ctx_with_graph(graph_ctx);

    let response = rpc(
        &ctx,
        call_graph_tool(
            10,
            "write_edge",
            json!({
                "edge": {
                    "from_id": "A",
                    "to_id": "B",
                    "edge_type": "CROSS_BRANCH_DEP",
                    "branch_id": "br-1"
                }
            }),
        ),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "write_edge should succeed: {result:#}");
    let edge_id = result["edge_id"].as_str().expect("edge_id string");
    assert!(!edge_id.is_empty());

    // Now get_adjacent should find the new edge
    let response = rpc(
        &ctx,
        call_graph_tool(
            11,
            "get_adjacent",
            json!({"node_id": "A", "edge_type": "CROSS_BRANCH_DEP"}),
        ),
    )
    .await;
    let (result, _) = tool_result(&response);
    let edges = result.as_array().expect("array");
    assert_eq!(edges.len(), 1, "A should now have 1 CROSS_BRANCH_DEP edge");
    assert_eq!(edges[0]["to_node_id"], "B");
}

// ---------------------------------------------------------------------------
// Graph tools listed in tools/list
// ---------------------------------------------------------------------------

#[tokio::test]
async fn graph_tools_appear_in_tools_list() {
    let graph_ctx = Arc::new(GraphContext::new());
    let ctx = make_ctx_with_graph(graph_ctx);

    let response = rpc(
        &ctx,
        json!({"jsonrpc": "2.0", "id": 20, "method": "tools/list", "params": {}}),
    )
    .await;

    let tools = response["result"]["tools"].as_array().expect("tools array");
    let tool_names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();

    for expected in &[
        "graph_query",
        "load_node",
        "load_subgraph",
        "get_adjacent",
        "get_provenance",
        "get_ioa_spec",
        "get_parent",
        "get_verification_flows",
        "write_node",
        "write_edge",
        "write_spec_update",
        "create_proposal",
        "end_proposal",
        "discard_proposal",
        "list_proposals",
        "get_proposal",
    ] {
        assert!(
            tool_names.contains(expected),
            "tools/list should contain '{expected}', got: {tool_names:?}"
        );
    }

    // Old session tools should NOT be present
    for removed in &["enter_design_mode", "commit", "abort"] {
        assert!(
            !tool_names.contains(removed),
            "tools/list should NOT contain '{removed}'"
        );
    }
}

// ---------------------------------------------------------------------------
// get_verification_flows returns empty vec (stub)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_verification_flows_returns_empty() {
    let graph_ctx = Arc::new(GraphContext::new());
    let ctx = make_ctx_with_graph(graph_ctx);

    let response = rpc(
        &ctx,
        call_graph_tool(30, "get_verification_flows", json!({"node_id": "any"})),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error);
    assert_eq!(result, json!([]));
}

// ---------------------------------------------------------------------------
// graph_query integration
// ---------------------------------------------------------------------------

#[tokio::test]
async fn graph_query_searches_seeded_graph() {
    let graph_ctx = Arc::new(GraphContext::new());
    seed_graph(&graph_ctx);
    let ctx = make_ctx_with_graph(graph_ctx);

    let response = rpc(
        &ctx,
        call_graph_tool(
            40,
            "graph_query",
            json!({"query": "COMPONENT", "filters": {"layer": "COMPONENT"}}),
        ),
    )
    .await;
    let (result, is_error) = tool_result(&response);

    assert!(!is_error, "graph_query should succeed: {result:#}");
    let results = result.as_array().expect("array");
    assert!(!results.is_empty(), "should find COMPONENT nodes");
    for r in results {
        assert_eq!(r["layer"], "COMPONENT");
    }
}

// ---------------------------------------------------------------------------
// get_ioa_spec returns error when no server/file available
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_ioa_spec_returns_error_when_not_found() {
    let graph_ctx = Arc::new(GraphContext::new());
    let ctx = make_ctx_with_graph(graph_ctx);

    let response = rpc(
        &ctx,
        call_graph_tool(50, "get_ioa_spec", json!({"entity": "NonExistent"})),
    )
    .await;
    let (result, _is_error) = tool_result(&response);

    assert_eq!(result["spec_file"], "NonExistent.ioa.toml");
    assert!(result["content"].is_null());
    assert_eq!(result["error"], "Spec not found");
}
