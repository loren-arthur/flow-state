# Component 02: Property Graph Store

## Component Overview

The traversable in-memory model of the system. Stores nodes and edges, event-sourced from the event log. All components that read system structure use this store. Supports lazy subgraph loading and confidence-aware traversal.

## Dependencies

- **Internal**: Component 01 (Event Log) — subscribes to property graph events
- **Internal**: Component 03 (Probe Registry) — nodes reference probes by ID; registry validates probe_ids
- **Internal**: Component 04 (Provenance Graph) — nodes reference provenance edges by ID

## Implementation Scope

### Node Schema (in-memory representation)

```
Node {
  id:             uuid
  parent_id:      uuid | null        // null for root service nodes
  layer:          "UI_STATE" | "SERVICE" | "COMPONENT" | "ENTITY" | "FUNCTION"
  type:           "STATE" | "PROBE_POINT" | "INTEGRATION_POINT"
  confidence:     float [0,1]        // effective = min(own, parent_effective)
  subgraph_ref:   uuid | null        // root of interior subgraph; null for leaves
  loaded:         bool               // true when immediate children materialized

  impl_refs: [{
    file:      string
    line:      int
    function:  string
    blob_hash: string                // git blob hash at extraction time
  }]

  probe_bindings: [{
    probe_id:  string                // references probe_registry
    assertion: object
    state:     "active" | "pending"
    reason:    string                // populated when pending
  }]

  data_shape: {
    fields: [{
      name:           string
      type:           string
      values:         string[]       // for enum types
      provenance_ref: string         // references provenance graph node
      readable_by:    string[]
    }]
  }

  layer_binding: {
    spec:   string                   // e.g. "payment.ioa.toml"
    entity: string
    state:  string | null
    action: string | null
  } | null
}
```

### Edge Schema

```
Edge {
  id:          uuid
  type:        "FLOW" | "CONTAINS" | "CROSS_BRANCH_DEP"
  from_id:     uuid
  to_id:       uuid
  action:      string               // for FLOW edges
  concurrency: "SEQUENTIAL" | "PARALLEL_BRANCH"
  branch_id:   uuid | null          // groups co-firing parallel edges

  data_carried: [{                  // FLOW edges only
    field:     string
    transform: string
  }]

  layer_binding: {                  // FLOW edges only
    spec:       string
    entity:     string
    transition: string
  } | null
}
```

### INTEGRATION_POINT Node (extends Node, type="INTEGRATION_POINT")

```
IntegrationPointNode extends Node {
  kind:                "DB_WRITE" | "DB_READ" | "HTTP_SYNC" | "EVENT_PUBLISH" | "EVENT_CONSUME" | "EXTERNAL"
  protocol:            string           // "postgres" | "kafka" | "http" | "grpc" | ...
  destination_service: uuid             // top-level node of destination subgraph
  destination_node:    uuid | null      // specific entry point; null if unknown
  failure_modes: [{
    condition: string
    effect:    string
  }]
}
```

### Event Processing

The store processes these events from the event log:
- `NodeCreated` → create Node, set parent_id, add to parent's children list
- `NodeRemoved` → mark node as removed; edges referencing it become invalid
- `ContainsRelAdded` → set child.parent_id = parent; add child to parent.children
- `EdgeCreated` → create Edge record
- `EdgeRemoved` → remove edge
- `NodeDataShapeSet` → update node.data_shape
- `NodeProbeBindingSet` → upsert probe binding on node
- `NodeImplRefSet` → replace node.impl_refs
- `NodeConfidenceSet` → update node.confidence; propagate to all loaded children (effective = min(own, parent_effective))
- `NodeLayerBound` → set node.layer_binding
- `EdgeLayerBound` → set edge.layer_binding

### Lazy Loading

- Nodes with `subgraph_ref != null` start as stubs (`loaded: false`).
- `load_subgraph(node_id)` replays all events from `EventLog.read_by_node()` for all nodes in the CONTAINS closure of `node_id`. Sets `loaded: true` on the node. Immediate children loaded as stubs (their own interiors not loaded).
- `loaded: true` means immediate children are materialized, not all descendants.

### Confidence Propagation

- `effective_confidence(node)` = `min(node.confidence, parent.effective_confidence)`
- When `NodeConfidenceSet` fires on a parent: update all **loaded** children with new effective minimum via new `NodeConfidenceSet` events. Unloaded children compute effective confidence lazily when loaded.
- Default traversal threshold: **0.5**. `load_subgraph` returns `LowConfidenceError` for nodes below threshold. Configurable per session.

### CONTAINS Acyclicity

`CONTAINS` edges are acyclic by construction. Reject `ContainsRelAdded` if the child is an ancestor of the parent (walk parent_id chain to detect cycle).

### FLOW Cycle Handling

`FLOW` edges can form cycles. The store imposes no constraint — cycle detection is the consumer's responsibility.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Node creation and parent_id**: Create parent node P, then child node C with `ContainsRelAdded{parent_id=P, child_id=C}`. `load_node(C).parent_id == P`. Emit a second `ContainsRelAdded` attempting to re-parent C to a different node — assert it is rejected (`parent_id` is immutable once set).

2. **Lazy loading**: Create node S with `subgraph_ref` set and two children C1, C2 (C1 itself has a `subgraph_ref`). Before `load_subgraph`: `load_node(S).loaded == false`. After `load_subgraph(S)`: `load_node(S).loaded == true`, C1 and C2 are accessible, `load_node(C1).loaded == false` (C1's interior is NOT loaded). Call `load_subgraph(C1)`: now `load_node(C1).loaded == true`.

3. **Confidence propagation — loaded children**: Create parent P (confidence=0.9), child C loaded (confidence=0.8). `effective_confidence(C) == 0.8`. Emit `NodeConfidenceSet{node_id=P, score=0.3}`. `effective_confidence(C) == 0.3`. Verify the event log contains a new `NodeConfidenceSet` event for C with score=0.3.

4. **Confidence propagation — unloaded children (lazy)**: Create parent P (confidence=0.5), child C (NOT loaded, own_confidence=0.9). Emit `NodeConfidenceSet{P, score=0.2}`. C receives NO `NodeConfidenceSet` event (it is unloaded). Now call `load_subgraph(P)` to load C. Assert `effective_confidence(C) == min(0.9, 0.2) == 0.2` computed at load time without a prior event on C.

5. **Low confidence boundary**: Create node N with effective_confidence=0.3 (below 0.5 threshold). `load_subgraph(N)` → returns `LowConfidenceError{node_id, confidence: 0.3, threshold: 0.5}`. Call `load_subgraph(N, override_confidence: true)` → succeeds.

6. **CONTAINS acyclicity**: Attempt `ContainsRelAdded{parent_id=C, child_id=P}` where C is a descendant of P → raises `CyclicContainmentError`. The error identifies the cycle path.

7. **FLOW cycles allowed**: Create nodes A, B. `EdgeCreated{type: FLOW, from: A, to: B}` then `EdgeCreated{type: FLOW, from: B, to: A}`. Both edges accepted without error. `get_adjacent(A, FLOW)` returns B; `get_adjacent(B, FLOW)` returns A.

8. **CROSS_BRANCH_DEP edges**: Create parallel branch nodes X and Y with the same `branch_id`. `EdgeCreated{type: CROSS_BRANCH_DEP, from: X, to: Y}`. `get_adjacent(X, CROSS_BRANCH_DEP)` returns Y. This edge type does not affect confidence propagation.

9. **Probe binding state**: Create node, emit `NodeProbeBindingSet{state="pending", reason="failed schema"}`. `load_node().probe_bindings[0].state == "pending"` and `reason == "failed schema"`.

10. **Replay**: Append a known sequence of 30 events (NodeCreated × 5, EdgeCreated × 4, NodeConfidenceSet × 5, ContainsRelAdded × 4, NodeDataShapeSet × 3, NodeProbeBindingSet × 3, NodeLayerBound × 3, NodeImplRefSet × 3). Serialize the live store as a deterministic JSON structure (nodes sorted by id, edges sorted by id, fields sorted alphabetically). Replay all events from position 0 into a fresh store. Serialize the replayed store identically. Assert byte-identical JSON output.

## Integration Points

**Exposes:**
```
PropertyGraph.load_node(node_id: string) → Node
PropertyGraph.load_subgraph(node_id: string, session?: SessionContext) → { nodes: Node[], edges: Edge[] }
PropertyGraph.get_adjacent(node_id: string, edge_type: "FLOW"|"CONTAINS"|"CROSS_BRANCH_DEP") → Edge[]
PropertyGraph.get_parent(node_id: string) → Node | null
PropertyGraph.search(query: SearchQuery) → Node[]    // used by graph query engine
PropertyGraph.apply_event(event: Event) → void
```

**Consumed by:**
- Component 05 (Graph Query Engine)
- Component 06 (Graph MCP Server)
- Component 11 (Grounding Engine)
- Component 16 (Representation Manager)
- Component 20 (Datadog Trace Enrichment)
