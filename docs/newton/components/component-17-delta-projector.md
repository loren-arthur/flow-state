# Component 17: Delta Projector

## Component Overview

Projects the uncommitted event buffer into a structured TOML artifact delivered to coding agents. The delta is not a graph diff — it's a structured view of the mutation record between `snapshot_ref` and the current log head, with full before/after content for changed elements.

## Dependencies

- **Internal**: Component 01 (Event Log) — reads event range from `snapshot_ref` to current position
- **Internal**: Component 16 (Representation Manager) — provides the uncommitted buffer (event range)
- **Internal**: Component 02 (Property Graph Store) — reads current and prior node/edge state for before/after content
- **Internal**: Component 19 (Temper Data Layer) — reads IOA spec file before/after content

## Implementation Scope

### Delta Structure

Three sections, ordered by dependency (spec changes first — data layer must be set up before system layer nodes bind to it):

```toml
[delta]
session_id     = "<uuid>"
snapshot_ref   = 42
current_ref    = 67
generated_at   = "2025-01-15T10:30:00Z"

# Section 1: IOA spec changes
# The formal ground truth for what needs to be implemented.
[[delta.spec_changes]]
spec_file  = "payment.ioa.toml"
entity     = "Payment"
before     = """
[entity.Payment]
... (full spec content before the session)
"""
after      = """
[entity.Payment]
state_vars.payment_status = ["PENDING", "AUTHORIZED", "CAPTURED", "FAILED"]
... (full spec content after)
"""

# Section 2: Graph structural changes
[[delta.node_changes]]
change_type  = "created" | "modified" | "removed"
node_id      = "<uuid>"
layer        = "COMPONENT"
type         = "STATE"
before       = null    # null for created nodes
after        = { ... } # full node content; null for removed nodes

[[delta.edge_changes]]
change_type = "created" | "removed"
edge_id     = "<uuid>"
from_id     = "<uuid>"
to_id       = "<uuid>"
edge_type   = "FLOW"
before      = null
after       = { ... }

# Section 3: New bindings
# What the verification engine needs to run flows against the implemented system.
[[delta.binding_changes]]
change_type  = "node_bound" | "edge_bound"
id           = "<uuid>"
spec         = "payment.ioa.toml"
entity       = "Payment"
state_or_action = "Suspended"
```

### Event Filtering

Before projection, filter the raw uncommitted buffer:

1. **Remove compensating event pairs**: A `NodeCreated` followed by `NodeRemoved` for the same node_id within the buffer cancel each other out — the user added then removed the node, net effect is zero. Remove both.

2. **Collapse field updates**: Multiple `NodeDataShapeSet` events for the same node → retain only the final one. The before-state is the state at `snapshot_ref`; the after-state is the final event.

3. **Empty sessions**: If after filtering the buffer is empty, return `{ delta: null }`.

### Before/After Content

For each changed element, include full content (not patches). Rationale: coding agents need complete context to implement without additional lookups.

- **Node before**: current state of the node at `snapshot_ref` (reconstruct by replaying events up to `snapshot_ref` for that node_id)
- **Node after**: current state in the live graph
- **Spec before/after**: full TOML content of the spec file before and after

### Dependency Ordering

Within section 2 (graph changes): nodes ordered before their edges (EdgeCreated events reference node IDs). New parent nodes ordered before their children (ContainsRelAdded sequence).

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Basic delta structure — typed parse**: Start session, add node N with `layer_binding{spec: "evolution_record.ioa.toml", entity: "EvolutionRecord", state: "Archived"}`. Project delta. Assert: `toml::de::from_str::<DeltaDocument>(output)` succeeds without error (typed Rust parse, not just "valid TOML"). Assert `delta.session_id == active_session_id`. Assert `delta.snapshot_ref == P` (the position at session start). All three sections present (even if empty arrays).

2. **Compensating event filtering**: Add node N (`NodeCreated`). Immediately remove it (`NodeRemoved`). Project delta. Assert: `delta.node_changes` does not contain any entry with `node_id == N`. Assert: `delta.node_changes.length == 0` (net effect is zero). The log still contains both events — only the delta projection removes them.

3. **Field update collapse — before/after are correct states**: Set up node N with existing `data_shape` at position P (before snapshot). Start session. Emit `NodeDataShapeSet{N, fields: [A]}`. Emit `NodeDataShapeSet{N, fields: [A, B]}`. Project delta. Assert: exactly one entry for N in `node_changes`. `before.data_shape.fields` matches the state at position P (before the session). `after.data_shape.fields == [A, B]` (the final state, not the intermediate).

4. **Dependency ordering — parent before child, nodes before edges**: Session adds parent P, then child C (`ContainsRelAdded`), then FLOW edge P→C. Project delta. Assert `delta.node_changes` index of P < index of C. Assert `delta.edge_changes` appear AFTER all `node_changes` in the document.

5. **Spec change includes full content — both sides**: `delta.spec_changes[0].before` is a non-empty string parseable as TOML containing the pre-session spec content. `delta.spec_changes[0].after` is a non-empty string containing the post-session spec content. Assert `before != after`. Assert `after` contains a string that was added during the session (e.g., "Archived").

6. **Empty session returns null**: `enter_design_mode()`, immediately call `project_delta()` without any writes → returns `{delta: null}`. (No spec changes, no node changes, no binding changes.)

7. **Mixed session — only modified specs appear**: Session modifies `evolution_record.ioa.toml` but not `transition_table.ioa.toml`. Project delta. Assert `delta.spec_changes.length == 1`. Assert `delta.spec_changes[0].spec_file == "evolution_record.ioa.toml"`. `transition_table.ioa.toml` does not appear in spec_changes.

## Integration Points

**Exposes:**
```
DeltaProjector.project(session_id: string) → DeltaDocument | null
```

**Consumed by:**
- The walkthrough agent / host process — delivers delta to coding agent
- Component 16 (Representation Manager) — called before commit to generate the deliverable artifact
