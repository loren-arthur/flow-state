# Component 05: Graph Query Engine

## Component Overview

Full-text and structured search across the property graph. The walkthrough agent's primary entry point for finding nodes when it doesn't know exactly where to look. Returns ranked results by relevance.

## Dependencies

- **Internal**: Component 02 (Property Graph Store) — reads node content for indexing and query

## Implementation Scope

### Query Types

Two query modes, accepted as a single query string or structured query object:

**Full-text search**: matches against node name, layer, type, data shape field names, impl_ref function names, and layer_binding entity/state names. Returns nodes with a relevance score.

**Structured filters** (can combine with full-text):
- `layer: "SERVICE" | "COMPONENT" | "ENTITY" | "FUNCTION" | "UI_STATE"`
- `type: "STATE" | "PROBE_POINT" | "INTEGRATION_POINT"`
- `confidence_min: float` — exclude nodes below threshold
- `service: string` — scope to nodes within a named service's subgraph
- `has_probe: bool` — nodes with at least one active probe binding
- `has_gap: bool` — nodes with confidence < 0.3 (gap nodes)

### Result Schema

```
QueryResult {
  node_id:    string
  layer:      string
  type:       string
  name:       string           // derived from layer_binding entity+state or impl_ref function
  summary:    string           // one-sentence human-readable description
  confidence: float
  score:      float            // relevance score [0,1]
}
```

### Ranking Signal

Initial ranking: weighted combination of:
1. Text match quality (BM25 or similar) — primary signal
2. Confidence score — higher confidence nodes ranked higher for same text match
3. Proximity to current traversal position (if provided as context) — nodes closer in the CONTAINS hierarchy to the current node ranked higher

The `graph_query` tool accepts an optional `context_node_id` to enable proximity ranking.

### Index Maintenance

The index is maintained incrementally as events are processed by the property graph store. On `NodeCreated`, `NodeDataShapeSet`, `NodeLayerBound`, `NodeImplRefSet` events, the affected node's index entry is updated. On `NodeRemoved`, the index entry is removed.

For initial extraction, a bulk index build is triggered after the extraction pipeline completes rather than per-event to avoid redundant re-indexing.

### Result Limits

Default: return top 10 results. Configurable up to 50. The walkthrough agent is expected to use follow-up queries with additional filters if initial results are too broad.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Basic text search with decoys**: Seed the graph with 25 nodes — one with `layer_binding entity="EvolutionRecord" state="Open"`, 24 others with unrelated names. `graph_query("evolution record open")` → the target node appears at position 0 or 1. Its `score > 0.5`. The 24 decoy nodes are not in position 0.

2. **Layer filter**: Seed graph with 3 SERVICE, 3 COMPONENT, and 3 ENTITY nodes, all named "alpha". `graph_query("alpha", layer="COMPONENT")` → returns exactly 3 results, all with `layer="COMPONENT"`. SERVICE and ENTITY nodes absent.

3. **Confidence filter**: Create nodes with confidence 0.9, 0.5, and 0.2, all named "beta". `graph_query("beta", confidence_min=0.6)` → returns exactly 1 result with confidence=0.9. The 0.5 and 0.2 nodes absent.

4. **Proximity ranking**: Create two nodes both named "authorize" — node A in `svc-evolution`, node B in `svc-jit`. Call `graph_query("authorize", context_node_id=<node inside svc-evolution>)`. Assert A.score > B.score (proximity to context breaks the text-match tie). Swap `context_node_id` to inside svc-jit. Assert B.score > A.score.

5. **Empty results**: `graph_query("xyzzy_nonexistent_8472")` → returns `[]`, not an error.

6. **`has_gap` filter**: Create 3 nodes with confidence 0.9, 0.5, 0.2. `graph_query("", has_gap=true)` → returns only the 0.2 node (confidence < 0.3 threshold for gap).

7. **Index update on event**: Emit `NodeLayerBound{entity="RecordChain"}` for a previously-unbound node. Without calling `rebuild_index()`, `graph_query("record chain")` returns that node. The incremental update worked.

8. **Result schema completeness**: Every result in every query has all six fields non-null: `node_id` (non-empty string), `layer` (valid enum value), `type` (valid enum value), `summary` (non-empty string), `confidence` (float in [0,1]), `score` (float in (0,1]).

## Integration Points

**Exposes:**
```
GraphQuery.search(query: string, filters?: QueryFilters, context_node_id?: string) → QueryResult[]
GraphQuery.rebuild_index() → void     // called after bulk extraction
GraphQuery.on_event(event: Event) → void   // incremental index updates
```

**Consumed by:**
- Component 06 (Graph MCP Server) — `graph_query` MCP tool
