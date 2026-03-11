# Component 04: Provenance Graph Store

## Component Overview

Lightweight directed graph of field-level ownership, event-sourced from the event log. Answers who writes, reads, persists, and derives each field. Separate from the property graph — the property graph references provenance nodes by ID; ownership queries are directed here.

## Dependencies

- **Internal**: Component 01 (Event Log) — subscribes to `ProvenanceEdgeAdded` and `ProvenanceEdgeRemoved` events

## Implementation Scope

### Node Schema

Provenance nodes represent `(service, field_name, state_or_transition)` tuples — "who acts on what and when":

```
ProvenanceNode {
  id:                string
  service:           string
  field_name:        string
  state_or_transition: string
}
```

### Edge Schema

```
ProvenanceEdge {
  id:        string
  kind:      "WRITES" | "READS" | "PERSISTS" | "DERIVES"
  from_node: string    // provenance node id
  to_node:   string    // provenance node id
}
```

### Semantic Meaning

```
WRITES    (service, transition) → (field, state)     "this service writes this field at this transition"
READS     (service, state)      → (field, state)      "this service reads this field in this state"
PERSISTS  (field, state)        → store               "this field is persisted here in this state"
DERIVES   field_a               → field_b             "field_b is derived from field_a"
```

### Cross-Service Dependency Detection

A `READS` edge where `reading_service != writing_service` on the same `(field, state)` = cross-service data dependency. This is the mechanism for integration surface derivation (no separate pass needed).

Implemented as a query: `find_cross_service_deps(field_name, state)` → pairs of `(writer_service, reader_service)`.

### Ambiguous Write Detection

Multiple `WRITES` edges targeting the same `(field, state)` from different transitions = ambiguous write ownership. This is a finding (potential concurrency risk), not an error.

`find_ambiguous_writes(field_name, state)` → `[{ transition, service }]` where count > 1.

### Event Processing

- `ProvenanceEdgeAdded { edge_id, kind, from_node, to_node }` → create edge; create nodes if they don't exist
- `ProvenanceEdgeRemoved { edge_id }` → mark edge as removed

### Required Queries

```
get_provenance(field_name: string, node_id?: string) → ProvenanceSubgraph
  // All WRITES/READS/PERSISTS/DERIVES edges involving this field.
  // If node_id provided, scoped to edges involving that property graph node's context.

find_writes(field_name: string, state: string) → [{ service, transition, prov_node_id }]

find_reads(field_name: string, state: string) → [{ service, state, prov_node_id }]

find_cross_service_deps(field_name: string, state: string) → [{ writer: string, reader: string }]

find_ambiguous_writes(field_name: string, state: string) → [{ transition: string, service: string }]

get_lineage(field_name: string) → DERIVES chain (transitive)
```

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Basic edge creation**: Emit `ProvenanceEdgeAdded{id="e1", kind="WRITES", from_node="payment-svc:authorize:payment_status", to_node="payment_status:AUTHORIZED"}`. `find_writes("payment_status", "AUTHORIZED")` returns the edge with `kind="WRITES"`.

2. **Cross-service detection**: Add WRITES edge from `temper-evolution:create_record:status`. Add READS edge from `temper-jit:build_table:status` for same `(status, Open)`. `find_cross_service_deps("status", "Open")` returns `{writer: "temper-evolution", reader: "temper-jit"}`.

3. **Ambiguous write detection**: Add two WRITES edges for `(derived_from, Open)` from transitions `create_observation` and `create_problem`. `find_ambiguous_writes("derived_from", "Open")` returns both. `len == 2`.

4. **PERSISTS edge**: Emit `ProvenanceEdgeAdded{kind="PERSISTS", from_node="status:Open", to_node="postgres:evolution_records"}`. `get_provenance("status").edges` contains an edge with `kind="PERSISTS"` pointing to `postgres:evolution_records`.

5. **DERIVES chain**: Add `DERIVES` edge from `source → evidence_query` and `classification → evidence_query`. `get_lineage("evidence_query")` returns both source fields. Assert the chain is transitive: if A→B and B→C, `get_lineage("C")` returns `[A, B]`.

6. **`get_provenance` with node_id scope**: Create two property graph nodes N1 (in temper-evolution) and N2 (in temper-jit) both reading field `status`. Call `get_provenance("status", node_id=N1)`. Assert result contains only edges relevant to N1's context, not N2's.

7. **Edge removal**: `ProvenanceEdgeRemoved{edge_id="e1"}`. `find_writes("payment_status", "AUTHORIZED")` returns empty list. The removed edge does not appear in any query.

## Integration Points

**Exposes:**
```
ProvenanceGraph.get_provenance(field_name: string, node_id?: string) → ProvenanceSubgraph
ProvenanceGraph.find_writes(field_name: string, state: string) → WriteRecord[]
ProvenanceGraph.find_reads(field_name: string, state: string) → ReadRecord[]
ProvenanceGraph.find_cross_service_deps(field_name: string, state: string) → CrossServiceDep[]
ProvenanceGraph.find_ambiguous_writes(field_name: string, state: string) → AmbiguousWrite[]
ProvenanceGraph.get_lineage(field_name: string) → DerivesChain
ProvenanceGraph.apply_event(event: Event) → void
```

**Consumed by:**
- Component 06 (Graph MCP Server) — `get_provenance` tool
- Component 11 (Grounding Engine) — grounds CROSS_BRANCH_DEP edges
- Component 15 (Extraction Pipeline Orchestrator) — creates edges during binding phase
