# Component 18: Walkthrough Agent

## Component Overview

The primary human-facing component. A Claude SDK agent that traverses the graph on behalf of the user, answers questions about system behavior, renders diagrams and code, and during design sessions translates conversation into proposed graph updates. Accesses the graph exclusively through MCP tool calls.

## Dependencies

- **Internal**: Component 06 (Graph MCP Server) — all graph access (read and write)
- **Internal**: Component 16 (Representation Manager) — `enter_design_mode()`, `commit()`, `abort()`
- **External**: Claude Anthropic SDK — agent runtime (tool-calling loop)

## Implementation Scope

### Agent Context

The agent maintains two interleaved contexts:

**Traversal stack** — the agent's current position in the graph hierarchy. Each entry = a node reached by following a real graph edge. Maintained explicitly as a short list of `{ node_id, name, layer }`:

```
Stack operations:
  push(node)    — after load_subgraph or following FLOW edge to new node
  pop()         — user asks to "zoom out"; resume from parent
  replace_top(node)   — lateral move (next state at same level)
  clear() + push(node) — jump (graph_query reset)
```

**Navigation history** — the user's conceptual focus path across the session. Not a separate data structure: the conversation history is the navigation history. Node IDs are annotated in the conversation at points where the agent loaded or presented specific nodes.

### Traversal Operations

**Descend:**
```
User: "show me what happens during authorization"
Agent: load_subgraph(current_top_of_stack)
       find target child via get_adjacent(component, CONTAINS)
       load_node(target_child)
       push target_child
```

**Ascend:**
```
User: "zoom out"
Agent: pop() → current node = parent
       get_adjacent(parent, CONTAINS) to show siblings
```

**Lateral move:**
```
User: "what happens after this?"
Agent: get_adjacent(current_node, FLOW) → next state nodes
       load_node(next_state)
       replace_top(next_state)
```

**Cross-subgraph follow:**
```
Agent follows FLOW edge → lands on INTEGRATION_POINT
Agent pauses: "This flow crosses into <destination_service>. Continue?"
User: "yes"
Agent: load_node(destination_node)
       get_parent(destination_node)  → reconstruct ancestry
       push INTEGRATION_POINT, then destination_node
```

If `destination_node = null`: surface as gap — "The entry point in <destination_service> was not resolved during extraction."

**Jump:**
```
User: "how does notification service know to send confirmation email?"
Agent: graph_query("notification service payment confirmation")
       clear stack
       push result_node
       Navigation history: records the topic transition
```

### Design Mode

Mode transition: user says "let's add X" or "enter design mode" → agent calls `RepresentationManager.enter_design_mode()`.

**Affirmation requirement**: The agent never writes to proposed without explicit user affirmation. "What if we added a suspended state?" → exploratory, no write. "Yes, add that" → affirmed, agent writes and confirms:

> "I've added a Suspended state to the Payment entity, bound to a new SuspensionHandler component. Here's what was written: [listing of NodeCreated, NodeLayerBound events]"

Each write is confirmed in the conversation. The conversation is the audit trail.

**Write operations (design mode only):**
```
write_node(spec, session_token)   → create new node in proposed
write_edge(spec, session_token)   → create new edge in proposed
write_spec_update(...)            → modify proposed IOA spec
```

**Commit/abort**: triggered by user. On commit, agent calls `RepresentationManager.commit()`. If Temper validation fails, agent presents the error and the session remains open. On abort, agent calls `RepresentationManager.abort()`.

### Rendering

The agent selects rendering format based on what the user asked:

- **State diagram**: Mermaid `stateDiagram-v2` from `get_adjacent(node, FLOW)` edges. Used for state machine exploration.
- **Code snippet**: `impl_ref` content rendered with file path and line range.
- **Data shape table**: `| field | type | readable_by | provenance |` from `data_shape.fields`.
- **Parallel branch diagram**: Mermaid showing parallel FLOW fork and `CROSS_BRANCH_DEP` edges.
- **Provenance chain**: inline text `field → WRITES sources → DERIVES parents`.

The agent does not default to diagrams when text suffices.

### Low-Confidence Boundary

When `load_subgraph` returns `LowConfidenceError`:
> "This node has confidence [X] — below the traversal threshold. I can tell you what's known at this level but can't descend further. Type 'continue anyway' to override."

### Context Management

Conversation history is the session context. No parallel summary buffer.

For long sessions where older conversation scrolls out of context: the agent summarizes receding sections, preserving node IDs visited, key findings, and affirmed design decisions. Compressed summaries include node IDs so content can be re-loaded via MCP tools if referenced later.

The traversal stack is maintained as an explicit short list in the system prompt (updated after each traversal operation). Typical depth: 3–8 nodes.

## Validation Requirements

The walkthrough skill is a Claude Code skill, not a compiled component. Its tests are
**conversation tests** run against a seeded graph. Before running any skill test:

```bash
# Seed the graph with known state (uses exact node IDs and structure from test-fixtures/README.md)
./test-fixtures/seed-graph.sh <mcp-server-port>
```

The seeded graph always contains: `svc-evolution`, `svc-jit`, the `EvolutionRecord` state machine
(Open/Resolved/Superseded/Rejected), FLOW edges, and the INTEGRATION_POINT between services.
After seeding, start a Claude Code session with the graph MCP server configured.

These are integration tests. They verify the skill's conversation behavior against the real MCP
server and the seeded graph. Run them manually or via a scripted Claude Code session.

**MUST verify these behaviors:**

1. **Discovery on first message**: `/walkthrough` invoked with no additional input. Assert: skill silently calls `graph_query` (no graph queries shown to user). Response mentions "EvolutionRecord" or "evolution" in plain language. Response does NOT contain any raw node IDs (UUIDs), JSON, or field names like `layer_binding`. Response ends with a question inviting action.

2. **Descend and Mermaid render**: User says "show me the EvolutionRecord lifecycle." Assert: skill response contains a Mermaid `stateDiagram-v2` block with at least these transitions: `Open --> Resolved`, `Open --> Superseded`, `Open --> Rejected`. Traversal stack (visible in skill context) ends with a state node from the EvolutionRecord component.

3. **Code snippet on request**: User says "show me the code for the Open state." Assert: response contains a code block with file reference `records.rs` and line number `61`. No Mermaid diagram in this response.

4. **INTEGRATION_POINT pause**: From `svc-evolution`, user follows the flow toward `svc-jit`. Assert: skill output contains a phrase asking for confirmation before crossing ("continue", "proceed", or equivalent). Assert: `load_subgraph("svc-jit")` is NOT called until user confirms. The skill does NOT auto-traverse.

5. **Design mode affirmation gate**: User says "what if we had an Archived state for resolved records?" Assert: `write_node` NOT called. Skill discusses the idea. User says "add it." Assert: `write_node` IS called (exactly once). Response contains explicit list of what was written (node name, spec file updated).

6. **Commit with Temper failure — plain language error**: Follow step 5, then add an isolated Quarantined state (no incoming transitions). User says "commit." Assert: skill calls `commit()`. Temper L2 fails. Skill response describes the problem in plain language — no raw Temper JSON in the response. Session token remains valid (design tools still work). Response suggests a fix ("you could add a transition to Quarantined from...").

7. **Full integration path**: Stages 1–6 of `test-fixtures/integration-test.md` executed in sequence. All checkpoints pass. This is the acceptance test for the complete system.

## Integration Points

**Exposes:**
- The user-facing conversation interface (via host application)

**Consumes:**
```
GraphMCPServer: graph_query, load_node, load_subgraph, get_adjacent,
                get_provenance, get_ioa_spec, get_parent, get_verification_flows,
                write_node, write_edge, write_spec_update
RepresentationManager: enter_design_mode, commit, abort
```
