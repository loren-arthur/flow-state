# Component 06: Graph MCP Server

## Component Overview

MCP server that exposes all graph read and write operations as tool calls. The only mechanism through which the walkthrough agent accesses graph content. Read tools are always available; write tools require a valid session token (design mode only).

## Dependencies

- **Internal**: Component 02 (Property Graph Store) — node/edge reads and writes
- **Internal**: Component 03 (Probe Registry) — probe detail access
- **Internal**: Component 04 (Provenance Graph) — `get_provenance` tool
- **Internal**: Component 05 (Graph Query Engine) — `graph_query` tool
- **Internal**: Component 19 (Temper Data Layer) — `get_ioa_spec` tool
- **Internal**: Component 16 (Representation Manager) — session token validation for writes

## Implementation Scope

### Read Tools (always available)

```
graph_query(query: string, filters?: QueryFilters, context_node_id?: string)
  → [{ node_id, layer, type, summary, confidence, score }]
  Full-text and structured search across the graph.

load_node(node_id: string)
  → { id, layer, type, confidence, data_shape, impl_refs,
      probe_bindings, layer_binding, subgraph_ref, loaded }
  Load a single node's full content. If stub (loaded=false), returns minimal content.

load_subgraph(node_id: string)
  → { nodes: Node[], edges: Edge[] }
  Load immediate children via CONTAINS edges. Marks node as loaded.
  Returns LowConfidenceError if effective_confidence < threshold (default 0.5).
  Accepts optional { override_confidence: true } to bypass.

get_adjacent(node_id: string, edge_type: "FLOW" | "CONTAINS" | "CROSS_BRANCH_DEP")
  → [{ edge_id, to_node_id, action, concurrency, branch_id }]
  All edges of given type from this node.

get_provenance(field_name: string, node_id?: string)
  → ProvenanceSubgraph
  Field ownership query — WRITES, READS, PERSISTS, DERIVES edges.

get_ioa_spec(spec: string, entity: string)
  → { content: string, validation_level: "L0"|"L1"|"L2"|"L3"|"partial", failure_reason?: string }
  Read IOA spec file content for an entity.

get_parent(node_id: string)
  → Node
  Load parent node via parent_id. O(1) — no graph query.

get_verification_flows(node_id: string)
  → [{ flow_id, steps: [{ node_id, action, expected_state, probes }] }]
  Verification flows passing through this node.
  Returns empty list if verification engine not yet run.
```

### Write Tools (require valid session token)

```
write_node(node: NodeSpec, session_token: string)
  → { node_id: string }
  Create a new node in the proposed representation.
  Emits: NodeCreated + any provided field events (NodeDataShapeSet, etc.)

write_edge(edge: EdgeSpec, session_token: string)
  → { edge_id: string }
  Create a new edge in the proposed representation.
  Emits: EdgeCreated

write_spec_update(spec: string, entity: string, change: SpecChange, session_token: string)
  → void
  Apply a change to a proposed IOA spec.
  Emits: SpecUpdated
  Note: Temper validation runs at commit time, not here.
```

### Session Token Enforcement

Write tools validate the session token against the Representation Manager before executing. An invalid or expired token → `SessionError: no active design session`. The error message instructs the agent to initiate design mode first.

### Error Responses

All tools return structured errors (not exceptions) that the walkthrough agent can present to the user:

```
LowConfidenceError { node_id, confidence, threshold, message }
SessionError       { message }
NotFoundError      { node_id, message }
```

### Transport

MCP over stdio (initial implementation). The server is a subprocess launched by the walkthrough agent's host process. One server instance per session.

## Validation Requirements

**MUST execute these exact validation steps:**

Steps 1–4 are self-contained unit tests that only require the graph stores to be seeded directly
(bypassing the MCP protocol where needed). Steps 5–6 require the Representation Manager but
use a test-mode mock token. Step 7 is an integration test listed in `test-fixtures/integration-test.md`.

1. **`load_node` on stub**: Seed graph store with a node `S` that has `subgraph_ref` set and `loaded=false`. Call `load_node("S")` via MCP. Response has `loaded: false`, `subgraph_ref` non-null. Does not error. Does not trigger a `load_subgraph`.

2. **`load_subgraph` loads immediate children only**: Seed graph: service node S → component C1 (C1 itself has children) + component C2. Call `load_subgraph("S")` via MCP. Response nodes array contains C1 and C2. C1's `loaded == false` in the response. S's `loaded == true` after the call. C1's children are NOT in the response.

3. **`get_adjacent` edge type filtering**: Seed graph: node A with FLOW edge to B, FLOW edge to C, CONTAINS edge to D. `get_adjacent("A", "FLOW")` returns exactly 2 results (B and C). `get_adjacent("A", "CONTAINS")` returns exactly 1 result (D). `get_adjacent("A", "CROSS_BRANCH_DEP")` returns `[]`.

4. **`get_parent` O(1) path**: Seed graph: node C with `parent_id = "P"`. Call `get_parent("C")` via MCP. Response has `id == "P"`. Verify via MCP server logs that NO graph_query or load_subgraph was called internally — parent_id lookup is direct.

5. **Write rejected without token (mock mode)**: Configure MCP server in test mode with mock token validation that rejects all tokens except `"test-token-valid"`. Call `write_node({layer: "COMPONENT", type: "STATE"}, session_token: "bad-token")` → response is `{error: {code: "SessionError"}}`. Call `load_node` on any ID — the failed write created no node.

6. **Write accepted with valid mock token**: Using `"test-token-valid"` from step 5. Call `write_node({layer: "COMPONENT", type: "STATE", ...}, session_token: "test-token-valid")` → response has `{node_id: "<uuid>"}`. Immediately call `load_node(node_id)` → returns the created node. Event log contains `NodeCreated` at a new position.

7. **`get_ioa_spec` partial spec**: Integration test — see `test-fixtures/integration-test.md` Stage 6 (Quarantined state, failed commit). After that stage, `get_ioa_spec("evolution_record.ioa.toml", "EvolutionRecord")` should reflect the committed (pre-Quarantined) spec.

## Integration Points

**Exposes (MCP tools):**
```
Read:  graph_query, load_node, load_subgraph, get_adjacent, get_provenance,
       get_ioa_spec, get_parent, get_verification_flows
Write: write_node, write_edge, write_spec_update
```

**Consumed by:**
- Component 18 (Walkthrough Agent) — all tool calls during traversal and design
