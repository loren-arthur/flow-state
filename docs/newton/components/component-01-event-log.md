# Component 01: Event Log

## Component Overview

The event log is the append-only, immutable write-ahead record for all three graph stores (property graph, probe registry, provenance graph). Every mutation to any store is recorded as an event here first. All stores can be fully reconstructed by replaying from position 0.

## Dependencies

- None. This is the foundational layer with no internal dependencies.
- **External**: A persistent storage backend (SQLite for initial implementation; key requirement is append-only with position-indexed reads and node-ID-indexed reads).

## Implementation Scope

### Data Model

Each event record:
```
{
  position: u64,              // monotonically increasing; sequence number
  timestamp: ISO8601,
  event_type: string,         // e.g. "NodeCreated", "ProbeRegistryUpdated"
  node_id: string | null,     // the primary node this event references (for indexing)
  payload: object             // event-type-specific fields (see full event catalog below)
}
```

### Complete Event Catalog

**Property Graph:**
```
NodeCreated          { id, parent_id, layer, type, timestamp }
NodeRemoved          { node_id, timestamp }
NodeDataShapeSet     { node_id, fields: [{ name, type, values?, provenance_ref, readable_by }] }
NodeProbeBindingSet  { node_id, probe_id, assertion, state: "active|pending", reason? }
NodeImplRefSet       { node_id, impl_refs: [{ file, line, function, blob_hash }] }
NodeConfidenceSet    { node_id, score, reason }
EdgeCreated          { id, from_id, to_id, type, action, concurrency, branch_id, timestamp }
EdgeRemoved          { edge_id, timestamp }
ContainsRelAdded     { parent_id, child_id }
```

**Probe Registry:**
```
ProbeRegistryUpdated { probe_id, kind, service, spec }
ProbeRegistryRemoved { probe_id }
```

**Provenance Graph:**
```
ProvenanceEdgeAdded   { edge_id, kind: "WRITES|READS|PERSISTS|DERIVES", from_node, to_node }
ProvenanceEdgeRemoved { edge_id }
```

**Binding:**
```
NodeLayerBound       { node_id, spec, entity, state_or_action }
EdgeLayerBound       { edge_id, spec, entity, transition }
```

**IOA Spec:**
```
SpecUpdated          { spec_file, change: { type, entity, ... } }
```

**Session:**
```
DesignSessionStarted    { session_id, snapshot_ref, timestamp }
DesignSessionCommitted  { session_id, timestamp }
DesignSessionAborted    { session_id, timestamp }
```

### Ordering Constraints (enforced at write time)

1. `NodeCreated` before any event referencing that `node_id`
2. `ContainsRelAdded` — parent must already have a `NodeCreated` event
3. `ProbeRegistryUpdated` before `NodeProbeBindingSet` referencing that `probe_id`
4. `ProvenanceEdgeAdded` before `NodeDataShapeSet` referencing that `provenance_ref`

### Required Operations

- `append(event)` — write event, assign position, return position
- `read_from(position)` → iterator of events
- `read_by_node(node_id)` → all events where `node_id` matches (for subgraph replay)
- `current_position()` → u64 (used by Representation Manager for `snapshot_ref`)
- `read_range(from_position, to_position)` → slice of events (for delta projection)

### Behavior

- Append-only: no updates or deletes. Compensating events use the same event types as forward events.
- The log is never truncated. Historical events are permanent.
- `read_by_node` must be efficient — this is called on every subgraph load. Maintain a secondary index: `node_id → [positions]`.
- Position integers are the cheapest possible reference — a `snapshot_ref` is a single integer; zero cost to record.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Append and read-back**: `append(NodeCreated{id="n1",...})` → returns position P. `read_from(P)` → first event has `event_type="NodeCreated"` and `id="n1"`.

2. **Ordering enforcement**: Attempt `append(NodeDataShapeSet{node_id="n_nonexistent",...})` without a prior `NodeCreated` → raises `OrderingViolation` error. The error message identifies which `node_id` was missing.

3. **Node-indexed read**: Append 100 events spread across 10 node IDs (10 events per node). `read_by_node("n3")` → returns exactly 10 events, all with `node_id="n3"`, in position order. `read_by_node("n99")` (never written) → returns `[]`.

4. **Immutability**: After appending N events, `read_from(0)` returns exactly N events. Calling `append` again returns N+1. No `delete` or `update` method exists on the EventLog type.

5. **Replay consistency**: Append 50 specific events (mix of NodeCreated, EdgeCreated, NodeConfidenceSet). Serialize the event sequence as a sorted JSON array keyed by position. Replay from `read_from(0)` into a fresh in-memory store; serialize that store's event sequence the same way. Assert the two JSON strings are byte-identical.

6. **snapshot_ref semantics**: `current_position()` before any appends returns 0. After 50 appends, returns 50. Appending `DesignSessionStarted{snapshot_ref=50,...}` then 5 more events → `read_range(50, 55)` returns exactly those 5 events.

7. **Persistence across restart**: Append 50 events. Drop the in-memory connection and reconnect to the same SQLite/Postgres database. `read_from(0)` returns all 50 events in original order. `current_position()` returns 50. This test MUST be run against a real DB backend, not an in-memory mock.

## Integration Points

**Exposes:**
```
EventLog.append(event: Event) → position: u64
EventLog.read_from(position: u64) → Iterator<Event>
EventLog.read_by_node(node_id: string) → List<Event>
EventLog.read_range(from: u64, to: u64) → List<Event>
EventLog.current_position() → u64
```

**Consumed by:**
- Property Graph Store — subscribes to all property graph events
- Probe Registry Store — subscribes to probe registry events
- Provenance Graph Store — subscribes to provenance events
- Representation Manager — reads `current_position()` for `snapshot_ref`; reads `read_range` for delta projection
