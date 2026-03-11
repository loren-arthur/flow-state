# Component 16: Representation Manager

## Component Overview

Enforces the boundary between exploration and design. Owns the design session lifecycle, issues session tokens for write authorization, propagates confidence on parent changes, and runs the Temper validation gate on commit. There is one working graph state — "actual" is the graph at the last checkpoint; "proposed" is the live graph during an active session.

## Dependencies

- **Internal**: Component 01 (Event Log) — reads snapshot_ref position; reads uncommitted buffer for Temper gate
- **Internal**: Component 02 (Property Graph Store) — applies compensating events on abort; validates session token on writes
- **Internal**: Component 19 (Temper Data Layer) — L0–L3 cascade on commit

## Implementation Scope

### Mode Management

**Exploration mode** (default):
- Graph reflects last committed state
- All components have read access
- Write operations from walkthrough agent are rejected (no valid session token)

**Design mode** (active session):
- Walkthrough agent can write proposed updates to the live graph (with session token)
- All writes recorded in uncommitted buffer
- Actual representation = graph at `snapshot_ref`; recoverable at any time

**Mode transition**: user-initiated and explicit. No component can enter design mode programmatically. The representation manager listens for an external `enter_design_mode()` call (from the user/host process).

### Session Lifecycle

```
enter_design_mode() → { session_token: string, session_id: string }
  Emits: DesignSessionStarted { session_id, snapshot_ref=current_position(), timestamp }
  Issues session token (opaque string, invalidated on commit/abort)
  Starts uncommitted buffer accumulation

validate_write(session_token: string) → bool
  Called by Property Graph Store before accepting writes
  Returns true only for the active session's token

commit() → CommitResult
  Pre-condition: active design session
  1. Collect all SpecUpdated events from uncommitted buffer
  2. Run Temper L0–L3 on each modified spec file (current proposed state)
  3a. All pass: emit DesignSessionCommitted; token invalidated; buffer becomes committed history
  3b. Any fail: return TemperValidationError(errors); session remains open

abort() → void
  Replay event log from snapshot_ref to re-materialize committed graph state
  Discard uncommitted buffer
  Emit DesignSessionAborted
  Token invalidated
```

### Uncommitted Buffer

The uncommitted buffer is a view of the event log from `snapshot_ref` to `current_position()`. It is not a separate data structure — it's a range read from the event log. Events are filtered to exclude compensating events that cancel each other out before delta projection.

### Confidence Propagation

When `NodeConfidenceSet` fires for a parent node:
1. Walk all **loaded** children of that parent
2. Compute `new_effective = min(child.own_confidence, new_parent_effective)`
3. If `new_effective != child.effective_confidence` → emit `NodeConfidenceSet` for the child
4. Recurse for the child's loaded children

Unloaded children are not updated immediately. Their effective confidence is computed at load time: `min(own, parent.effective)`.

**Newly created nodes in design mode**: default confidence = 1.0. If the node's parent has low effective confidence, propagate immediately on `ContainsRelAdded`.

### Concurrent Session Prevention

Only one design session at a time. `enter_design_mode()` while a session is active → returns `{ error: "session_already_active", active_session_id: string }`.

### Re-extraction During Active Session

If a re-extraction is triggered while a design session is active:
- Re-extraction is rejected with `{ error: "design_session_active", session_id: string }`
- User must commit or abort the active session before re-extraction proceeds

### Abort Cost

Abort replays events from `snapshot_ref` using `EventLog.read_from(snapshot_ref)`. Only events touching nodes modified during the session need re-application. For typical design sessions (small subgraph changes), this is fast.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Mode gate — via MCP server**: Without active session, call the MCP server `write_node` tool with `session_token=""`. Assert response: `{error: {code: "SessionError"}}`. No `NodeCreated` event in event log. Call `enter_design_mode()`, use the returned token in `write_node`. Assert success. Event log contains `NodeCreated`.

2. **snapshot_ref accuracy**: `enter_design_mode()` → records `snapshot_ref = P`. Call `EventLog.current_position()` → returns P. Emit 5 events via MCP write tools. Assert `EventLog.current_position() == P + 5`. Assert `EventLog.read_range(P, P+5)` returns exactly 5 events. Assert `EventLog.read_range(0, P)` returns exactly P events (the pre-session state is untouched).

3. **Commit with Temper pass**: In design session, call `write_spec_update` adding the "Archived" state to `evolution_record.ioa.toml` (per the fixture — Archived is reachable from Resolved, invariants hold). Commit. Assert: Temper returns `all_passed: true`. `DesignSessionCommitted` event in log. Token invalidated — subsequent `write_node` call returns `SessionError`.

4. **Commit with Temper fail**: In design session, call `write_spec_update` adding an isolated "Quarantined" state with no incoming transitions. Commit. Assert: Temper returns L2 failure (unreachable state). `DesignSessionCommitted` NOT in event log. `DesignSessionAborted` NOT in event log. Session token STILL VALID — call `write_node` succeeds. User can continue editing.

5. **Abort restores state — event ordering**: Create node N in design session. Assert `load_node(N)` via MCP returns the node. Call `abort()`. Assert event log contains `DesignSessionAborted` as the last event. Assert `load_node(N)` via MCP returns `NotFoundError`. Assert `EventLog.read_by_node(N)` returns `[NodeCreated, NodeRemoved]` — the compensating event is in the log (log is never truncated).

6. **Abort at scale — bounded cost**: Start design session. Emit 200 events via write tools (100 NodeCreated, 100 NodeConfidenceSet). Measure time: `abort()` completes in < 2 seconds. After abort, replay `EventLog.read_from(snapshot_ref)` produces exactly the committed state (use the deterministic serialization from component-02 test 10).

7. **Concurrent session prevention**: Call `enter_design_mode()` → succeeds. Call `enter_design_mode()` again → returns `{error: {code: "session_already_active", active_session_id: "<id>"}}`. The `active_session_id` matches the first session.

8. **Confidence propagation on parent update**: Create parent P (confidence=0.8) and loaded child C (own_confidence=0.9). Assert `effective_confidence(C) == 0.8`. Emit `NodeConfidenceSet{P, score=0.3}`. Assert: event log contains a new `NodeConfidenceSet{C, score=0.3}` event emitted automatically. Assert `effective_confidence(C) == 0.3`. (Unloaded children do NOT receive this event — see component-02 test 4.)

## Integration Points

**Exposes:**
```
RepresentationManager.enter_design_mode() → { session_token: string, session_id: string } | SessionError
RepresentationManager.validate_write(session_token: string) → bool
RepresentationManager.commit() → CommitResult
RepresentationManager.abort() → void
RepresentationManager.get_uncommitted_buffer() → Event[]    // for delta projection
```

**Consumed by:**
- Component 06 (Graph MCP Server) — write tool token validation
- Component 17 (Delta Projector) — uncommitted buffer access
- Component 18 (Walkthrough Agent) — mode management calls
