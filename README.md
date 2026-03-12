# flow-state

**This is research, not a product.**

flow-state is a code understanding tool that automatically extracts state machines from existing codebases, formalizes them as verified I/O Automaton specs, and builds a navigable property graph. It gives engineers a living map of how their system actually behaves — not how it was designed.

Forked from [temper](https://github.com/nerdsane/temper), which provides the IOA spec format and verification infrastructure.

---

## What it does

Most production backends are state machines at their core — an order moves through `Draft → Submitted → Shipped → Delivered`, a cluster cycles through `Provisioning → Running → Draining → Terminated`. flow-state finds those machines automatically.

```
/extract domains/apps/gs-flow domains/shared/tools/episode-ctl
```

The extractor:
1. Discovers service boundaries (Cargo.toml, go.mod, package.json, pyproject.toml)
2. Follows state-bearing data structures through their lifecycle (enums, structs with status fields, match-on-state patterns)
3. Generates I/O Automaton TOML specs with code references for every state and transition
4. Runs a four-level verification cascade (L0 model check → L1 simulation → L2 reachability → L3 property tests)
5. Writes a navigable property graph to `.flow/`

```
/walkthrough
```

The walkthrough guides you through the extracted graph in plain language — zoom into a service, follow a state machine, surface open proposals. Works across repos; builds the graph inline on first run if none exists.

## Property graph

The graph lives in `.flow/events.jsonl` — an append-only JSONL event log. Proposals (proposed changes to the graph) route to `.flow/proposals/{id}/events.jsonl`. On re-extraction, proposals are rebased on the new base, like `git rebase`.

```
.flow/
  events.jsonl          ← base graph (extraction only, source of truth)
  proposals/
    {id}/
      events.jsonl      ← proposed changes (same event format)
      meta.toml         ← name, status, rationale
      handoff.md        ← coding agent handoff doc
  specs/
    model.csdl.xml
    {entity}.ioa.toml
```

## Getting started

```bash
cargo build -p temper-cli

# Start the MCP server (used by Claude Code for /extract and /walkthrough)
cargo run -p temper-cli -- mcp --graph --data .flow/

# Start the spec verification server
cargo run -p temper-cli -- serve --port 3333
```

Configure Claude Code by adding to `.mcp.json`:

```json
{
  "mcpServers": {
    "temper-graph": {
      "command": "cargo",
      "args": ["run", "--quiet", "-p", "temper-cli", "--", "mcp", "--graph", "--data", ".flow/"],
      "cwd": "."
    }
  }
}
```

Then in Claude Code:

```
/extract path/to/your/service
/walkthrough
```

## MCP tools

The graph MCP server exposes tools for reading and writing the property graph:

| Tool | Description |
|------|-------------|
| `write_node` | Write a SERVICE or ENTITY node to the graph |
| `write_edge` | Write a FLOW edge between nodes |
| `write_spec_update` | Propose an IOA spec change (validates via Temper before logging) |
| `load_node` | Load a node with full details |
| `load_subgraph` | Load immediate children of a node |
| `get_adjacent` | Get adjacent nodes by edge type |
| `graph_query` | Full-text search across the graph |
| `create_proposal` | Open a proposal (routes subsequent writes to proposal log) |
| `end_proposal` | Close a proposal and generate handoff.md |
| `list_proposals` | List open proposals |
| `get_ioa_spec` | Fetch current IOA TOML for an entity |
| `graph_status` | Status of the graph store |

## I/O Automaton specs

Extracted entities are formalized as IOA TOML:

```toml
[automaton]
name = "EvolutionRecord"
states = ["Open", "Resolved", "Superseded", "Rejected"]
initial = "Open"

[[action]]
name = "resolve"
kind = "input"
from = ["Open"]
to = "Resolved"
hint = "records.rs:61 (RecordStatus)"

[[invariant]]
name = "TerminalResolved"
when = ["Resolved"]
assert = "no_further_transitions"

[[liveness]]
name = "EventuallyTerminal"
from = ["Open"]
reaches = ["Resolved", "Superseded", "Rejected"]
```

The verification cascade runs on every spec:
- **L0**: SMT symbolic check (guard satisfiability, reachability)
- **L1**: Deterministic simulation (5 seeds)
- **L2**: Exhaustive model checking (Stateright)
- **L3**: Property-based tests (100 cases)

## Cross-repo analysis

The extractor takes arbitrary paths — not just the current directory:

```
/extract ~/dd/dd-source/domains/apps/gs-flow ~/dd/dd-source/domains/shared/tools/episode-ctl
```

Both services appear as SERVICE nodes in the same graph, with transitions between them as FLOW edges.

## Architecture

flow-state is built on top of Temper's verification infrastructure:

| Crate | Role |
|-------|------|
| `temper-graph` | JSONL event log, ProposalStore, PropertyGraph |
| `temper-represent` | RepresentationManager — event routing, proposal context |
| `temper-mcp` | MCP server — graph tools, proposal tools, spec validation |
| `temper-spec` | IOA TOML + CSDL parsers |
| `temper-verify` | L0-L3 verification cascade |
| `temper-server` | HTTP server — spec registry, validate-inline endpoint |
| `temper-jit` | TransitionTable builder from IOA specs |

## Tests

```bash
cargo test --workspace
cargo test -p temper-mcp -p temper-graph -p temper-represent
```

## Relation to Newton

flow-state implements the cold-start scaffolding layer of [Newton](https://docs.google.com/document/d/1-EKokw_qTwGTnA-i-ET3ow-Urzfpj34yCf6EHxte06Y) — specifically:

- **Piece 1 (scaffolding)**: static extraction from source code → entity graph
- **Piece 2 (physics engine)**: I/O automata + verification cascade

The O-P-A-D-I record chain (`temper-evolution`) provides the proposal lifecycle when connected to live telemetry. Runtime verification (checking observed actions against the IOA model) and telemetry-driven graph updates are the next layer.
