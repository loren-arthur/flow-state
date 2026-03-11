# Implementation Plan

## Foundation: Branch Temper

All work happens in a branch of the Temper repo at `code-understanding/temper/`. We are not building a separate system — we are extending Temper with new crates and extending its MCP server with graph tools.

**What Temper already provides (do not rebuild):**

| Existing Crate | What we get for free |
|---|---|
| `temper-spec` | IOA TOML parser, CSDL parser, `[[state]]` variables, actions, guards, invariants |
| `temper-verify` | L0–L3 verification cascade (model check, deterministic sim, property tests) |
| `temper-jit` | TransitionTable runtime — data-driven, hot-swappable, parallel state vars ✅ |
| `temper-runtime` | Actor system, bounded mailboxes, sim_now()/sim_uuid(), deterministic replay |
| `temper-server` | HTTP server, OData API, EntityActor, SpecRegistry, multi-tenant, WASM integration |
| `temper-store-postgres` | Event-sourced persistence (EntityEvent table + snapshot + optimistic concurrency) |
| `temper-observe` | WideEvent telemetry, TrajectoryContext, ClickHouse/memory adapters |
| `temper-evolution` | O-P-A-D-I record chain, human approval gate for spec changes |
| `temper-mcp` | MCP server base (partially implemented — we extend this) |
| `temper-authz` | Cedar ABAC authorization |
| `.claude/skills/temper.md` | Developer chat: interview → IOA TOML generation → verify → deploy |
| `.claude/skills/temper-user.md` | User chat: natural language → API calls → natural language |

**Key confirmed fact:** Parallel state variables are fully supported. `EvalContext` has `counters`, `booleans`, and `lists` maps; guards reference named variables; effects modify individual variables. No extension needed for our Order example.

---

## What We Are Building

Six additions to the Temper workspace:

```
temper/
  crates/
    temper-graph/       NEW — property graph + probe registry + provenance + event log
    temper-ground/      NEW — LSP client + tree-sitter + grounding engine + contradiction resolver
    temper-represent/   NEW — representation manager + confidence scorer + delta projector
    temper-mcp/         EXTEND — add graph read/write tools to existing MCP server
  .claude/
    skills/
      extract.md        NEW — extraction pipeline skill (spawns sub-agents)
      walkthrough.md    NEW — walkthrough skill (replaces Component 18 entirely)
```

---

## Dependency Graph

```mermaid
graph TD
    TEMPER[Temper existing crates<br/>spec · verify · jit · server · store · mcp]

    G[temper-graph<br/>property graph + event log<br/>probe registry + provenance<br/>graph query]

    GR[temper-ground<br/>LSP client + tree-sitter<br/>grounding engine<br/>contradiction resolver]

    R[temper-represent<br/>representation manager<br/>confidence scorer<br/>delta projector]

    MCP[temper-mcp extended<br/>graph read tools<br/>graph write tools<br/>session token gate]

    SK_EX[skill: extract.md<br/>service sub-agents<br/>coordinating sub-agent<br/>pushes specs to server]

    SK_WK[skill: walkthrough.md<br/>graph traversal<br/>design mode]

    TEMPER --> G
    TEMPER --> GR
    G --> GR
    G --> R
    TEMPER --> R
    G --> MCP
    TEMPER --> MCP
    R --> MCP
    MCP --> SK_WK
    GR --> SK_EX
    TEMPER --> SK_EX
    R --> SK_EX
```

---

## Recommended Implementation Order

### Wave 1 — temper-graph (new crate, no new dependencies)

The property graph is the core of everything. Build it first as a standalone crate that Temper's other crates can depend on.

**`temper-graph` contains:**

**Event Log** (Component 01)
- Append-only event log using the same Postgres table pattern as `temper-store-postgres`
- Events: NodeCreated, EdgeCreated, ContainsRelAdded, NodeConfidenceSet, NodeProbeBindingSet, NodeDataShapeSet, NodeImplRefSet, NodeLayerBound, EdgeLayerBound, ProbeRegistryUpdated, ProvenanceEdgeAdded, SpecUpdated, DesignSession*, etc.
- `append(event)`, `read_from(position)`, `read_by_node(node_id)`, `read_range(from, to)`, `current_position()`
- Node-ID secondary index for subgraph replay

**Property Graph Store** (Component 02)
- Event-sourced from the event log — same pattern as EntityActor's event replay
- Node schema: id, parent_id, layer, type, confidence, subgraph_ref, loaded, impl_refs, probe_bindings, data_shape, layer_binding
- Edge schema: id, type (FLOW/CONTAINS/CROSS_BRANCH_DEP), from_id, to_id, action, concurrency, branch_id
- INTEGRATION_POINT node type (extends base node)
- Lazy subgraph loading via `load_subgraph(node_id)` — replays events scoped to CONTAINS closure
- Confidence propagation: `effective = min(own, parent_effective)` — cascades to loaded children on NodeConfidenceSet
- CONTAINS acyclicity enforced at write time (walk parent_id chain)
- Confidence traversal threshold: 0.5 default (configurable)

**Probe Registry Store** (Component 03)
- Event-sourced probe definitions: `{ id, kind, service, spec }`
- Initial kinds: DD_METRIC, DD_SPAN — each with a schema validator
- Pluggable: `register_kind(name, validator)` — re-validates pending bindings on new kind registration
- Binding states: `active` (schema valid) | `pending` (invalid, with reason)

**Provenance Graph Store** (Component 04)
- Lightweight directed graph: WRITES, READS, PERSISTS, DERIVES edges
- Nodes: `(service, field_name, state_or_transition)` tuples
- `find_cross_service_deps(field, state)` — identifies integration surfaces
- `find_ambiguous_writes(field, state)` — concurrency risk detection

**Graph Query Engine** (Component 05)
- Full-text search (BM25) over node names, layer bindings, impl_ref function names, data shape fields
- Structured filters: layer, type, confidence_min, service, has_probe, has_gap
- Proximity ranking via optional `context_node_id`
- Incremental index update on NodeCreated / NodeLayerBound / NodeDataShapeSet events
- Bulk rebuild after extraction completes

**Validation (all stores):**
- Each store has unit tests covering event replay, confidence propagation, lazy loading boundary, acyclicity check, probe kind registration
- Integration test: replay all events from position 0 → state matches live store

---

### Wave 2 — temper-ground (new crate)

Can be built in parallel with Wave 1 except for the grounding engine (which needs the property graph for writing results).

**`temper-ground` contains:**

**LSP Client** (Component 07)
- Subprocess management for `gopls`, `pyright`, `rust-analyzer`, `typescript-language-server`
- One instance per `(service_path, language)` pair, kept alive through extraction
- `lsp_definition(file, symbol)` and `lsp_references(file, symbol)`
- Language detection from build files (go.mod, Cargo.toml, etc.)
- Graceful fallback to tree-sitter when LSP binary missing; results tagged `via_fallback: true`
- `shutdown_all()` at end of extraction

**Tree-sitter Query Engine** (Component 08)
- Wraps tree-sitter library + Go, Python, Rust, TypeScript grammars
- `tree_sitter_query(file, s_expr_query)` passthrough
- Grounding helpers: `find_field_declaration`, `find_endpoint`, `check_state_reachability`
- LSP fallback: `tree_sitter_definition_fallback`, `tree_sitter_references_fallback`

**Grounding Engine** (Component 11)
- Mechanical verification of hypotheses: function/method existence, field existence, endpoint existence, state reachability, probe syntax
- Labels: CONFIRMED | PARTIALLY_CONFIRMED | CONTRADICTED
- Produces `contradiction_detail` strings structured for agent re-engagement
- LSP-fallback nodes tagged; confidence cap enforced later by scorer

**Contradiction Resolver** (Component 12)
- Re-engages the originating service agent with structured contradiction feedback
- Three outcomes: REVISED (re-ground), GAP (confidence 0.20), CORRECTED_BINDING
- Max 1 revision cycle per hypothesis
- Gap nodes retained in graph with `gap_reason`

---

### Wave 3 — Extend temper-mcp

Extends the existing `temper-mcp` crate. The MCP server base (protocol, tool dispatch, sandbox) already exists — add the graph tools.

**New read tools (always available):**
```
graph_query(query, filters?, context_node_id?)  → ranked node list
load_node(node_id)                               → full node content
load_subgraph(node_id, override_confidence?)     → immediate children + edges
get_adjacent(node_id, edge_type)                 → outgoing edges
get_provenance(field_name, node_id?)             → provenance subgraph
get_ioa_spec(spec, entity)                       → IOA content + validation level
get_parent(node_id)                              → parent node (via parent_id, O(1))
get_verification_flows(node_id)                  → verification flows (empty until future)
```

**New write tools (session token required):**
```
write_node(spec, session_token)                  → node_id
write_edge(spec, session_token)                  → edge_id
write_spec_update(spec, entity, change, token)   → void; Temper validates at commit
```

**Session token validation:** Calls `RepresentationManager.validate_write(token)` before executing any write. Returns `SessionError` if invalid.

The existing `temper-mcp` tools (Python sandbox, spec access) are unchanged.

---

### Wave 4 — temper-represent (new crate)

Depends on: temper-graph (event log, property graph), Temper's verify (VerificationCascade).

**`temper-represent` contains:**

**Representation Manager** (Component 16)
- Mode management: exploration (read-only) | design (write-gated by session token)
- `enter_design_mode()` → issues session token + records `snapshot_ref = EventLog.current_position()`
- `validate_write(token)` → bool — called by MCP server write tools
- `commit()` → runs `VerificationCascade` on all specs modified in session; if pass: DesignSessionCommitted; if fail: returns Temper errors, session stays open
- `abort()` → replay from `snapshot_ref`, discard uncommitted buffer, emit DesignSessionAborted
- Confidence propagation on NodeConfidenceSet for parent: cascade to all loaded children
- Reject re-extraction during active session
- Concurrent sessions: globally serialized

**Confidence Scorer** (Component 14)
- Scoring table: CONFIRMED+L3+active probe → 0.85–0.95; gap node → 0.20; fallback cap 0.65; etc.
- Enforces no-silent-failures: all probe bindings get `active` or `pending` before confidence is written
- Produces ConfidenceReport: pending probes, gap nodes, partial specs, fallback-grounded nodes

**Delta Projector** (Component 17)
- Projects uncommitted event buffer (`read_range(snapshot_ref, current_position)`) into TOML artifact
- Filters compensating event pairs (NodeCreated + NodeRemoved cancel out)
- Three sections: IOA spec changes (before/after full content), graph changes, new bindings
- Ordered by dependency: spec changes first, then structural nodes, then bindings
- Full before/after content per element (not patches)

---

### Wave 5 — Skills

With the MCP server live and representation manager built, write the two Claude Code skills.

**`.claude/skills/extract.md`** (replaces Components 09, 10, 13, 15)

The extraction pipeline as a Claude Code skill:
1. `Bash`: service discovery — scan for go.mod, Cargo.toml, package.json, pyproject.toml; emit `NodeCreated` for each service via MCP
2. `Bash`: harvest existing specs (OpenAPI, DB migrations, Protobuf, existing `.ioa.toml`)
3. `Agent` × N (parallel): one service extraction sub-agent per service — reads files, uses lsp_definition/tree_sitter_query tools, returns entity contributions + impl_refs
4. `Agent` × 1: coordinating sub-agent — receives all contributions, determines sequential vs. parallel state vars, produces canonical entities + IOA TOML
5. `Bash`: push TOML to Temper via `POST /api/specs/load-inline`, read streaming NDJSON verification results
6. If verification fails: agent revises TOML, re-push (max 2 cycles)
7. `Bash`: run grounding via temper-ground HTTP endpoint — labels hypotheses CONFIRMED/CONTRADICTED
8. `Agent` (if needed): contradiction resolution sub-agents
9. `Bash`: trigger confidence scoring, read ConfidenceReport

The skill is the orchestrator. No separate Extraction Orchestrator crate needed.

**`.claude/skills/walkthrough.md`** (replaces Component 18 entirely)

Follows the `/temper-user` pattern exactly, but against the graph MCP tools instead of the OData API:
- On first message: `graph_query` to discover entry points; greet user with plain-language summary
- Maintains explicit traversal stack in the skill's instructions (short list of node IDs)
- Conversational traversal: descend / ascend / lateral / cross-subgraph / jump
- Pauses at INTEGRATION_POINT nodes before crossing subgraph boundary
- Design mode: `write_node`/`write_edge`/`write_spec_update` only on explicit user affirmation; confirms each write in conversation
- `commit()` / `abort()` via Representation Manager on user request
- Renders Mermaid diagrams, code snippets, data shape tables as appropriate

---

## Revised Component Map

| Original Component | Status | Replacement |
|---|---|---|
| 01 Event Log | **Build** — in temper-graph | new `temper-graph` crate |
| 02 Property Graph | **Build** — in temper-graph | new `temper-graph` crate |
| 03 Probe Registry | **Build** — in temper-graph | new `temper-graph` crate |
| 04 Provenance Graph | **Build** — in temper-graph | new `temper-graph` crate |
| 05 Graph Query | **Build** — in temper-graph | new `temper-graph` crate |
| 06 Graph MCP Server | **Extend** — temper-mcp | add tools to existing `temper-mcp` |
| 07 LSP Client | **Build** — in temper-ground | new `temper-ground` crate |
| 08 Tree-sitter | **Build** — in temper-ground | new `temper-ground` crate |
| 09 Service Extraction Agent | **Replaced by skill** | `extract.md` sub-agents |
| 10 Coordinating Agent | **Replaced by skill** | `extract.md` coordinating sub-agent |
| 11 Grounding Engine | **Build** — in temper-ground | new `temper-ground` crate |
| 12 Contradiction Resolver | **Build** — in temper-ground | new `temper-ground` crate |
| 13 IOA Spec Generator | **Replaced by skill + Temper** | `extract.md` + `temper-verify` (already exists) |
| 14 Confidence Scorer | **Build** — in temper-represent | new `temper-represent` crate |
| 15 Extraction Orchestrator | **Replaced by skill** | `extract.md` |
| 16 Representation Manager | **Build** — in temper-represent | new `temper-represent` crate |
| 17 Delta Projector | **Build** — in temper-represent | new `temper-represent` crate |
| 18 Walkthrough Agent | **Replaced by skill** | `walkthrough.md` |
| 19 Temper Data Layer | **Already exists** | branch, no core changes needed |
| 20 DD Trace Enrichment | **Deferred** | optional post-MVP |

---

## Critical Path

```
temper-graph (wave 1)
  → temper-mcp extended (wave 3) → walkthrough.md skill (wave 5)
  → temper-represent (wave 4)   →

temper-ground (wave 2, parallel with wave 1)
  → extract.md skill (wave 5)
```

Shortest path to a working walkthrough: **temper-graph → temper-mcp extended → walkthrough.md skill**. This can be verified independently before extraction is complete — just manually populate a small graph via event log and traverse it with the skill.

Shortest path to a working extraction: **temper-ground → extract.md skill** (service agents can push specs to the existing Temper server immediately; the graph MCP tools don't block the extraction skill from generating TOML and pushing it).

## What Can Be Verified Before Full Integration

1. `temper-graph` in isolation: replay events, confidence propagation, lazy loading — all unit-testable
2. Extended `temper-mcp`: start server with a manually-seeded graph, invoke all read tools via Claude Code `/walkthrough`, verify traversal works
3. `extract.md` skill on a small fixture service: run extraction, push specs to Temper server, verify L0-L3 passes before graph integration is complete
4. `temper-represent` in isolation: session lifecycle, compensating events, delta projection — all unit-testable

## Assumptions

1. **temper-ground exposes an HTTP endpoint** so the `extract.md` skill can call grounding via `Bash` curl rather than requiring a Rust library call. Alternatively, grounding runs as a subprocess invoked by the skill.
2. **Parallel state variables** in IOA TOML — confirmed supported via `EvalContext.counters/booleans/lists`. No Temper changes needed for the Order example.
3. **Determinism rules apply** to all new crates that integrate with temper-runtime or temper-server (BTreeMap, sim_now(), no std::thread::spawn, etc.). temper-graph and temper-represent must follow the DST compliance ruleset.
4. **DD Trace Enrichment** (original Component 20) deferred — it's purely additive (post-extraction confidence upgrades) and doesn't block any other work.
