# End-to-End Integration Test: Temper Extracts Itself

This is the acceptance test for the complete system. Every component's individual
tests build toward this. If this passes, the system works.

## Setup

```bash
# 1. Start the Temper server (from the temper branch)
temper serve --port 3333 &

# 2. Start the graph MCP server
temper mcp --port 3334 &

# 3. Open Claude Code in the temper branch root
cd /path/to/temper
```

---

## Stage 1: Extraction

**Action:** Run `/extract` on the temper-evolution and temper-jit crates.

```
/extract ../../temper/crates/temper-evolution ../../temper/crates/temper-jit
```

**Expected event log contents (in order):**

```
NodeCreated { id: "svc-evolution", layer: SERVICE, type: STATE }
NodeCreated { id: "svc-jit",       layer: SERVICE, type: STATE }
NodeCreated { id: "comp-record-handler", layer: COMPONENT, parent_id: "svc-evolution" }
NodeCreated { id: "state-open",        layer: ENTITY,    parent_id: "comp-record-handler" }
NodeCreated { id: "state-resolved",    layer: ENTITY,    parent_id: "comp-record-handler" }
NodeCreated { id: "state-superseded",  layer: ENTITY,    parent_id: "comp-record-handler" }
NodeCreated { id: "state-rejected",    layer: ENTITY,    parent_id: "comp-record-handler" }
EdgeCreated { type: FLOW, from: state-open, to: state-resolved,   action: "resolve"   }
EdgeCreated { type: FLOW, from: state-open, to: state-superseded, action: "supersede" }
EdgeCreated { type: FLOW, from: state-open, to: state-rejected,   action: "reject"    }
NodeImplRefSet { node_id: "state-open",
  impl_refs: [{ file: "crates/temper-evolution/src/records.rs", line: 61,
                function: "RecordStatus", blob_hash: "<any non-empty>" }] }
NodeLayerBound { node_id: "state-open",
  spec: "evolution_record.ioa.toml", entity: "EvolutionRecord", state: "Open" }
SpecUpdated { spec_file: "evolution_record.ioa.toml" }
NodeConfidenceSet { node_id: "state-open", score: >= 0.70 }
NodeConfidenceSet { node_id: "state-resolved", score: >= 0.70 }
```

**Checkpoint assertions (verify ALL of these):**

- [ ] `evolution_record.ioa.toml` loaded in Temper server passes `temper verify` with `all_passed: true`
- [ ] Streaming NDJSON from `/api/specs/load-inline` ends with `{"type":"summary","all_passed":true}`
- [ ] `EventLog.current_position()` > 0
- [ ] `ConfidenceReport.gap_nodes` is empty (no contradictions on this clean Rust code)
- [ ] `ConfidenceReport.partial_specs` is empty
- [ ] All `RecordStatus` impl_refs resolve to `records.rs` with non-null line numbers

---

## Stage 2: Walkthrough — Basic Traversal

**Action:** Invoke the `/walkthrough` skill. The graph MCP server is running.

**Conversation sequence:**

```
User: /walkthrough

Expected: Skill silently calls graph_query(""), discovers svc-evolution and svc-jit.
          Greets with plain-language summary mentioning "EvolutionRecord" and its states.
          Does NOT show raw node IDs or event names.
```

```
User: "show me the EvolutionRecord lifecycle"

Expected: skill calls graph_query("EvolutionRecord"), loads state-open,
          calls get_adjacent(state-open, FLOW),
          renders a Mermaid stateDiagram-v2 showing Open → Resolved, Superseded, Rejected.
          Traversal stack = [svc-evolution, comp-record-handler, state-open]
```

```
User: "what code implements the Open state?"

Expected: skill calls load_node(state-open),
          renders impl_ref as code snippet:
          "crates/temper-evolution/src/records.rs line 61 — RecordStatus"
          Does NOT call graph_query again (already on the right node).
```

```
User: "follow the resolve transition"

Expected: skill calls get_adjacent(state-open, FLOW), finds resolve edge,
          loads state-resolved via load_node,
          traversal stack = [..., state-resolved]
          Describes state-resolved in plain language.
```

```
User: "zoom out"

Expected: skill pops stack.
          Current node = comp-record-handler.
          Describes what else is in this component.
          Traversal stack = [svc-evolution, comp-record-handler]
```

**Checkpoint assertions:**
- [ ] Mermaid diagram produced for lifecycle question (contains `stateDiagram-v2`)
- [ ] Code snippet shows `records.rs` line 61
- [ ] Stack correctly grows and shrinks across the conversation
- [ ] No raw JSON or node IDs shown to user at any point

---

## Stage 3: Walkthrough — Cross-Subgraph Traversal

**Action:** Continue walkthrough conversation.

```
User: "how does this connect to temper-jit?"

Expected: skill calls graph_query("temper-jit transition"),
          finds the INTEGRATION_POINT between svc-evolution and svc-jit,
          outputs something like: "The evolution record chain triggers TransitionTable
          rebuilds in temper-jit. Want me to follow that flow into temper-jit?"
          Does NOT auto-proceed.
```

```
User: "yes"

Expected: skill loads destination_node (TransitionTable component in svc-jit),
          calls get_parent(destination_node) to reconstruct ancestry,
          pushes INTEGRATION_POINT + destination onto stack.
          Stack = [..., INTEGRATION_POINT, svc-jit/TransitionTableManager/...]
```

**Checkpoint assertions:**
- [ ] Agent pauses at INTEGRATION_POINT before crossing (does not auto-traverse)
- [ ] `get_parent` called to reconstruct ancestry without loading full svc-jit subgraph
- [ ] Stack contains INTEGRATION_POINT as an explicit entry

---

## Stage 4: Design Mode

**Action:** Continue conversation, enter design mode.

```
User: "what if a record could be Archived after it's Resolved?"

Expected: agent discusses the idea (mentions it would need a new state and transition).
          Does NOT call write_node. This is exploratory.
          write_node is NOT called. (Verify via MCP server tool call log.)
```

```
User: "yes let's add that"

Expected: agent calls enter_design_mode() → gets session token.
          Calls write_spec_update to add Archived state to evolution_record.ioa.toml.
          Calls write_node for the Archived state node.
          Calls write_edge for the Resolved→Archived FLOW edge.
          Explicitly confirms in conversation: "I've added an Archived state..."
          Lists exactly what was written.
```

**Checkpoint assertions:**
- [ ] No write calls before explicit user affirmation
- [ ] After "yes let's add that": write_node called exactly once (Archived state)
- [ ] write_edge called exactly once (Resolved→Archived)
- [ ] write_spec_update called exactly once
- [ ] Conversation contains explicit confirmation of what was written

---

## Stage 5: Commit and Delta

**Action:** User commits the design session.

```
User: "commit this"

Expected: agent calls commit().
          Temper validation runs on evolution_record.ioa.toml.
          All states reachable (Archived is reachable via Open→Resolved→Archived). ✓
          Invariant: terminal states (Superseded, Rejected, Archived) have no_further_transitions ✓
          DesignSessionCommitted event emitted.
          Agent confirms: "Done — committed. The Archived state is now part of the spec."
```

**Checkpoint assertions:**
- [ ] `DesignSessionCommitted` event in event log
- [ ] `evolution_record.ioa.toml` in Temper server now contains "Archived" state
- [ ] `temper verify` on the updated spec returns `all_passed: true`
- [ ] Delta artifact produced contains:
  - `spec_changes[0].spec_file == "evolution_record.ioa.toml"`
  - `spec_changes[0].after` contains the string "Archived"
  - `node_changes` contains one created node (the Archived state)
  - `edge_changes` contains one created edge (Resolved→Archived)
- [ ] Session token invalidated (subsequent write attempt via MCP returns SessionError)

---

## Stage 6: Commit with Failure (Regression Test)

**Action:** Start a new design session, intentionally create an unreachable state.

```
User: "enter design mode"
User: "add a Quarantined state but don't connect it to anything"

Expected: agent adds Quarantined state with write_node, but no incoming FLOW edges.
```

```
User: "commit"

Expected: agent calls commit().
          Temper L2 (reachability) fails: Quarantined has no path from initial state.
          Agent presents the Temper error in plain language.
          Session remains open.
          DesignSessionCommitted NOT in event log.
          Agent suggests fix: "You could add a transition from Open to Quarantined."
```

**Checkpoint assertions:**
- [ ] `DesignSessionCommitted` NOT emitted
- [ ] `DesignSessionAborted` NOT emitted (session still open)
- [ ] Agent output describes the reachability problem in plain language (not raw Temper JSON)
- [ ] Session token still valid after failed commit (user can continue editing)

---

## Full System Invariants (checked after all stages)

These properties must hold across the entire event log:

1. **Replay consistency**: Replay event log from position 0 into a fresh property graph store.
   Every node, edge, and confidence score matches the live store.
   Assert: `hash(replay_state) == hash(live_state)` using deterministic serialization.

2. **No orphaned events**: Every event that references a `node_id` has a prior `NodeCreated`
   event for that `node_id` in the log.

3. **Checkpoint integrity**: The extraction checkpoint (initial DesignSessionCommitted or
   equivalent) position P satisfies: `read_range(0, P)` contains no DesignSession events
   (extraction does not produce session events).

4. **Temper consistency**: After all stages, `GET /tdata/EvolutionRecords` on the Temper
   server returns a 200. Creating an EvolutionRecord via POST and invoking the `resolve`
   action returns 200. Invoking `resolve` on an already-Resolved record returns 409 Conflict.

5. **LSP grounding confirmed**: At least one node's impl_ref has `blob_hash` set (non-empty).
   This proves LSP was actually used, not just tree-sitter fallback.
