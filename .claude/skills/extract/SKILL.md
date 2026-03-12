---
name: extract
description: Extract and analyze a codebase — discovers entities, state machines, and service boundaries, generates verified IOA specs, and populates the Newton property graph for walkthrough.
allowed-tools: Bash, Read, Glob, Grep, Write, Agent, mcp__temper-graph__write_node, mcp__temper-graph__write_edge, mcp__temper-graph__write_spec_update, mcp__temper-graph__list_proposals, mcp__temper-graph__get_proposal, mcp__temper-graph__graph_status
---

# Extract — Code Understanding Pipeline

**Use this skill when the user asks to extract, analyze, or understand a codebase.** This skill scans source code, discovers entities and their state machines, generates IOA specs, and deploys them through Temper's verification cascade.

The extraction pipeline orchestrates parallel sub-agents — one per discovered service — then a coordinating agent synthesizes cross-service entities into verified IOA specs.

## Pipeline Overview

```
1. Discover services (Cargo.toml, go.mod, package.json, pyproject.toml)
2. Harvest existing IOA specs if present
3. PARALLEL: one service extraction sub-agent per service
4. SEQUENTIAL: coordinating agent synthesizes all service outputs
5. Generate IOA TOML + CSDL
6. POST to Temper server for verification (+ retry on failure, max 2 cycles)
7. Populate Newton property graph via temper-graph MCP tools
8. Announce success
```

## Step 1: Discover Services

Scan the target path(s) for service boundaries. Use the Bash tool:

```bash
# Find all service roots by looking for build manifests
find <TARGET_PATH> -maxdepth 3 \( -name "Cargo.toml" -o -name "go.mod" -o -name "package.json" -o -name "pyproject.toml" \) -not -path "*/node_modules/*" -not -path "*/target/*" -not -path "*/.git/*" 2>/dev/null
```

For each discovered manifest:
- Determine the service name (from package name in manifest)
- Determine the language (Rust, Go, TypeScript, Python)
- Find entry points (main.rs/lib.rs, main.go, index.ts, main.py)
- Find README if present

If the user provides specific paths (e.g., `/extract crates/temper-evolution crates/temper-jit`), use those directly instead of scanning.

## Step 2: Harvest Existing Specs

Check if the target already has IOA specs:

```bash
find <TARGET_PATH> -name "*.ioa.toml" 2>/dev/null
```

If found, read them — they provide context for the extraction agents about what's already been specified.

## Step 3: Parallel Service Extraction (Agent tool × N)

Launch one sub-agent per discovered service using the **Agent tool**. All service agents run **in parallel** (send all Agent tool calls in a single message).

### Service Extraction Sub-Agent Prompt

For each service, launch an Agent with this prompt (fill in the service-specific details):

```
You are a service extraction agent analyzing a single service's codebase.

SERVICE CONTEXT:
- Service name: {service_name}
- Service path: {service_path}
- Language: {language}
- Entry points: {entry_points}

YOUR TASK:
1. Start by reading the README (if present) and entry point files to understand what this service does.
2. Follow state-bearing data structures through their lifecycle. Look for:
   - Enums that represent states (e.g., Status, State, Phase)
   - Structs/classes with status fields
   - State machine patterns (match/switch on state, transition functions)
   - Database migrations with status columns
3. For each entity you find, produce a "contribution" — this service's view of that entity:
   - entity_name: the name of the entity (e.g., "EvolutionRecord", "Order", "Payment")
   - states: list of states with evidence (file + line + symbol for each)
   - transitions: what state changes this service performs
   - state_var_hint: the field/variable name that holds the state (e.g., "status", "payment_status")
4. Distinguish between:
   - States this service MANAGES (performs transitions on)
   - States this service only READS (checks but doesn't change)

OUTPUT FORMAT (return as a structured summary):
For each entity found, provide:
  entity_name: <name>
  state_var_hint: <field name>
  states:
    - name: <state name>
      code_ref: <file>:<line> (<symbol>)
      managed_by_this_service: true/false
  transitions:
    - name: <transition name>
      from: <state>
      to: <state>
      code_ref: <file>:<line> (<symbol>)

RULES:
- You are NOT producing the complete IOA spec. You are producing this service's VIEW of each entity.
- Every state and transition MUST have a code_ref (file + line + symbol). No guessing.
- If you're uncertain about a state, include it with a note about the uncertainty.
- Do not invent entities that aren't in the code.
- Read actual source files to find evidence. Do not hallucinate file paths or line numbers.
```

### Collecting Results

Each sub-agent returns its entity contributions. Collect all outputs before proceeding.

## Step 4: Coordinating Agent (Agent tool × 1, SEQUENTIAL)

After ALL service agents complete, launch a single coordinating agent that receives all their outputs.

### Coordinating Agent Prompt

```
You are the coordinating agent. You receive entity contributions from multiple service extraction agents and synthesize them into canonical entity definitions.

SERVICE AGENT OUTPUTS:
{paste all service agent outputs here}

YOUR TASK:
1. For each entity mentioned across services, determine:
   - The COMPLETE set of states (union of all service views)
   - Which states are SEQUENTIAL (one at a time, same lifecycle dimension)
     vs PARALLEL (can coexist, independent dimensions)

   KEY DISTINCTION:
   - SEQUENTIAL: Open → InProgress → Resolved → Closed (entity is in exactly one)
   - PARALLEL: payment_status and fulfillment_status are independent variables.
     An Order can be payment_status=AUTHORIZED AND fulfillment_status=RESERVED simultaneously.
     These are NOT conflicts — they are parallel state variables.

2. For each canonical entity, produce:
   - entity_name
   - state_vars: [{name, states}] — one entry per independent state variable
     (Most entities have just ONE state variable. Only create multiple if the code
     clearly shows independent state dimensions.)
   - transitions: [{name, from_states, to_state, guard (if multi-variable)}]
   - invariants: any rules you can infer (e.g., "can't ship unless paid")

3. Generate IOA TOML for each entity using this format:

   ```toml
   [automaton]
   name = "EntityName"
   states = ["State1", "State2", "State3"]
   initial = "State1"

   [[action]]
   name = "ActionName"
   kind = "input"
   from = ["State1"]
   to = "State2"
   hint = "Description from code evidence"

   [[invariant]]
   name = "InvariantName"
   when = ["TerminalState"]
   assert = "no_further_transitions"

   [[liveness]]
   name = "EventuallyResolved"
   from = ["State1"]
   reaches = ["TerminalState"]
   ```

4. Also generate the CSDL XML (model.csdl.xml) that matches the IOA specs.
   Follow the IOA-to-CSDL mapping rules:
   - Each entity → EntityType with StateMachine annotations
   - Each input/internal action → bound Action in CSDL
   - Output actions do NOT appear in CSDL
   - Every Action has IsBound="true" with bindingParameter

RULES:
- Terminal states (no outgoing transitions) get [[invariant]] with assert = "no_further_transitions"
- Every entity needs at least one [[liveness]] property
- The initial state must be the first state in the states array
- Use code evidence from the service agents to write accurate hints
- If services disagree about an entity's states, flag it as a conflict

OUTPUT:
Return the complete IOA TOML for each entity and the CSDL XML, ready to be written to files.
```

## Step 5: Write Specs and Deploy

After the coordinating agent returns the specs:

### 5a. Write spec files

Use the Write tool to create the spec files. Do NOT create a specs directory inside the temper repo — use inline deployment.

### 5b. Verify the Temper server is running

```bash
curl -s http://localhost:3333/observe/health
```

If not running:
```bash
temper serve --port 3333 &
```

Wait for health check to pass.

### 5c. Deploy via inline specs

```bash
curl -s -N -X POST http://localhost:3333/api/specs/load-inline \
  -H "Content-Type: application/json" \
  -d '{
    "tenant": "<extracted-project-name>",
    "specs": {
      "model.csdl.xml": "<full CSDL XML content>",
      "<entity>.ioa.toml": "<full IOA TOML content>"
    }
  }'
```

Read the streaming NDJSON response. The LAST line has `"type":"summary"` with `"all_passed":true/false`.

## Step 6: Handle Verification Failures (max 2 retry cycles)

If `"all_passed": false`:

1. Read the `verification_result` lines to find which entity failed and why
2. Launch another Agent to fix the IOA TOML based on the error:

```
The following IOA spec failed Temper verification:

SPEC:
{the failing IOA TOML}

ERROR:
{the verification error details}

Fix the spec to address the error. Common fixes:
- Dead guard (L0): guard condition is always false — simplify or remove
- Unreachable state (L0): no transitions lead to this state — add a transition or remove the state
- Non-inductive invariant (L0): a transition reaches a state without establishing the invariant condition
- L1 counterexample: follow the violating trace — the last transition is the problem
- Deadlock (L1): entity stuck with no valid actions — add an exit transition or mark as terminal
- L2 reachability: a state has no path from initial — add connecting transitions

Return the corrected IOA TOML.
```

3. Re-deploy with the fixed specs
4. If still failing after 2 cycles, tell the user what's wrong and ask for guidance

## Step 7: Populate Newton Property Graph

After all entities pass Temper verification, write them into the Newton property graph via the `temper-graph` MCP server (configured in `.mcp.json`).

### 7a. Write service nodes

For each discovered service, write a SERVICE node:

```
write_node({
  layer: "SERVICE",
  type: "STATE",
  name: "<service_name>"
})
→ { node_id: "svc-<uuid>" }
```

Save each service `node_id`.

### 7b. Write entity state nodes

For each canonical entity and each of its states, write an ENTITY node under the service:

```
write_node({
  layer: "ENTITY",
  type: "STATE",
  parent_id: "<svc_node_id>",
  name: "<EntityName>.<StateName>",
  impl_refs: [{ file: "<file>", line: <line>, function: "<symbol>" }],
  layer_binding: { spec: "<entity>.ioa.toml", entity: "<EntityName>", state: "<StateName>" }
})
→ { node_id: "n-<uuid>" }
```

Save the `node_id` for each state (you'll need them for edges).

### 7c. Write transition edges

For each transition between states, write a FLOW edge:

```
write_edge({
  from_id: "<from_state_node_id>",
  to_id: "<to_state_node_id>",
  edge_type: "FLOW",
  action: "<transition_name>",
  layer_binding: { spec: "<entity>.ioa.toml", entity: "<EntityName>", transition: "<transition_name>" }
})
→ { edge_id: "e-<uuid>" }
```

### 7d. Error handling

If the `temper-graph` MCP server is not available (tools not in scope), skip this step silently — the IOA specs are still deployed to Temper and the user can run `/walkthrough` once the MCP server is configured. Log a note:
> "Graph population skipped — `temper-graph` MCP server not connected. The IOA specs are live at Temper. Connect the graph MCP server and re-run `/extract` to populate the graph for `/walkthrough`."

### 7e. Rebase open proposals

After extraction completes, check for open proposals:

```
list_proposals()
→ [{ id, name, status, event_count, created_at }]
```

For each proposal with `status: "open"`:

1. **Attempt to re-apply** the proposal's events on the new base graph. For each event in the proposal log, check whether referenced `node_id` values still exist in the base graph after re-extraction.

2. **If all events apply cleanly**: The proposal is automatically rebased. Report:
   > "Rebased proposal '**{name}**' — {N} changes apply cleanly."

3. **If conflicts are detected** (referenced nodes no longer exist): Collect the failing events and launch an agent to resolve:

```
The following proposal events failed to re-apply after re-extraction:

PROPOSAL: {proposal_name}
CONFLICT: NodeCreated event for "{node_name}" references parent_id "{parent_id}" which no
longer exists in the base graph after re-extraction.

The node may have been renamed, restructured, or removed during re-extraction.

Suggest one of:
- Update the proposal's parent_id to match the new graph structure
- Discard this proposal change (the re-extraction already covers it)
- Flag as a conflict for manual review
```

4. Apply the agent's resolution — updated events replace the conflicting ones in the proposal log, discarded events are removed.

5. Report the outcome:
   > "Rebased proposal '**{name}**' — {M} of {N} changes apply cleanly, {K} conflicts resolved."

   Or if conflicts remain:
   > "Proposal '**{name}**' has {K} unresolved conflicts — review needed."

## Step 8: Announce Success

Once all entities pass verification:

> "Extraction complete! Here's what I found:
>
> **EvolutionRecord** — 4 states: Open → Resolved, Superseded, Rejected
> - Open: the initial state (records.rs:61)
> - Resolved: record has been addressed
> - Superseded: replaced by a newer record
> - Rejected: record was rejected
>
> All specs pass Temper verification. The entities are live at `http://localhost:3333/tdata/`."

Show:
- Each entity with its states and transitions
- Code references (file + line) for key states
- Verification status (all passed)
- How to interact with the entities

## Error Handling

| Situation | Response |
|-----------|----------|
| No services found at target path | "I couldn't find any services at that path. Make sure you're pointing at a directory with source code (look for Cargo.toml, package.json, go.mod, etc.)" |
| Service agent finds no entities | "The **[service]** service doesn't seem to have any state machine patterns. It might be a stateless utility." |
| Temper server not running | Start it automatically with `temper serve --port 3333 &` |
| Verification fails after retries | Show the user what failed in plain language and suggest manual fixes |
| Conflicting state views across services | Flag the conflict: "Two services disagree about [entity]'s states — [describe conflict]. Which view is correct?" |

## Fixture Test

Running `/extract crates/temper-evolution` should produce:

- **EvolutionRecord** entity with states: Open, Resolved, Superseded, Rejected
- Code reference: `crates/temper-evolution/src/records.rs:61` for `RecordStatus`
- Initial state: Open
- Transitions: Open→Resolved (resolve), Open→Superseded (supersede), Open→Rejected (reject)
- Terminal states: Resolved, Superseded, Rejected (with `no_further_transitions` invariants)
- Liveness: from Open, reaches at least one terminal state
- Temper verification: `all_passed: true`

## Example Session

```
User: /extract crates/temper-evolution crates/temper-jit

You:  [Step 1: identify services]
      "Found 2 services:
       - **temper-evolution** (Rust) — evolution record chain
       - **temper-jit** (Rust) — JIT transition table builder

       Analyzing..."

      [Step 3: launch 2 parallel service agents]
      [Step 4: launch coordinating agent with both outputs]
      [Step 5: write specs and deploy to Temper]

      "Extraction complete!

       **EvolutionRecord** — manages the O-P-A-D-I evolution record chain
       - States: Open → Resolved | Superseded | Rejected
       - Defined at: records.rs:61 (RecordStatus enum)
       - All records start Open, then get resolved, superseded, or rejected

       **TransitionTable** — JIT-compiled state machine tables
       - States: Building → Ready | Failed
       - Defined at: transition_table.rs (TransitionTable struct)

       All specs pass verification ✓

       Use `/walkthrough` to explore the graph, or interact via the API:
       curl http://localhost:3333/tdata/EvolutionRecords"
```
