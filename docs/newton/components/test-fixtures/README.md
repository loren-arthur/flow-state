# Test Fixtures: Temper Extracts Itself

The fixture service for all component tests and the end-to-end integration test is
**Temper's own codebase** at `../../temper/`. We run extraction on Temper to produce
a representation of Temper. Extremely meta. Very fun.

## Why This Works

Temper has two perfect entities for extraction tests:

### Entity 1: EvolutionRecord (primary fixture)

The O-P-A-D-I record chain in `temper-evolution` is a state machine hiding in plain sight.
`RecordStatus` is the primary state variable: `Open → Resolved | Superseded | Rejected`.
The `derived_from` field encodes the O→P→A→D→I chain as sequential transitions.
It even has invariants: a `Decision::Rejected` record cannot become `Resolved`.

**Why it's a great fixture:**
- Real Rust code with real symbols at known exact line numbers
- Clear lifecycle with terminal states
- Cross-record dependencies (D-record links back to A-record) — tests provenance
- The `VerificationSummary` field creates a natural data shape test

### Entity 2: TransitionTable (secondary fixture)

`TransitionTable` in `temper-jit` is itself a state machine engine — which means we're
extracting a state machine engine and representing it as a state machine. Beautiful.

It has `states: Vec<String>`, `initial_state: String`, `rules: Vec<TransitionRule>` —
exactly the structure our extraction agents should find and map to IOA spec fields.

---

## Exact Symbol Locations

All tests that reference "a real Rust service with known symbol" use these:

### temper-evolution (Rust service root: `../../temper/crates/temper-evolution/`)

| Symbol | File | Line | Type |
|--------|------|------|------|
| `RecordType` | `src/records.rs` | 16 | enum |
| `RecordHeader` | `src/records.rs` | 44 | struct |
| `RecordStatus` | `src/records.rs` | 61 | enum |
| `RecordStatus::Open` | `src/records.rs` | 63 | variant |
| `RecordStatus::Resolved` | `src/records.rs` | 65 | variant |
| `RecordStatus::Superseded` | `src/records.rs` | 67 | variant |
| `RecordStatus::Rejected` | `src/records.rs` | 69 | variant |
| `ObservationRecord` | `src/records.rs` | 79 | struct |
| `InsightRecord` | `src/records.rs` | 241 | struct |
| `RecordHeader::new` | `src/records.rs` | 285 | fn |
| `RecordHeader::derived_from` | `src/records.rs` | 302 | fn |

### temper-jit (Rust service root: `../../temper/crates/temper-jit/`)

| Symbol | File | Line | Type |
|--------|------|------|------|
| `TransitionTable` | `src/table/types.rs` | 17 | struct |
| `TransitionRule` | `src/table/types.rs` | 63 | struct |
| `Guard` | `src/table/types.rs` | 78 | enum |
| `Guard::check` | `src/table/types.rs` | 185 | fn |
| `EvalContext` | `src/table/types.rs` | 144 | struct |
| `Effect` | `src/table/types.rs` | 101 | enum |
| `TransitionResult` | `src/table/types.rs` | 130 | struct |
| `TransitionTable::rebuild_index` | `src/table/types.rs` | 158 | fn |

---

## Expected Extraction Output

When the `/extract` skill runs on `../../temper/`, the minimum expected output is:

### From temper-evolution:

**Entity: EvolutionRecord**
```toml
[automaton]
name    = "EvolutionRecord"
states  = ["Open", "Resolved", "Superseded", "Rejected"]
initial = "Open"

[[action]]
name = "resolve"
from = ["Open"]
to   = "Resolved"

[[action]]
name = "supersede"
from = ["Open"]
to   = "Superseded"

[[action]]
name = "reject"
from = ["Open"]
to   = "Rejected"

[[invariant]]
name   = "terminal_states_are_final"
when   = ["Resolved", "Superseded", "Rejected"]
assert = "no_further_transitions"
```

### From temper-jit:

**Entity: TransitionTable** (the engine itself, represented as a state machine)
```toml
[automaton]
name    = "TransitionTable"
states  = ["Uninitialized", "Indexed", "Hot"]
initial = "Uninitialized"

[[action]]
name = "build"
from = ["Uninitialized"]
to   = "Indexed"

[[action]]
name = "hot_swap"
from = ["Indexed", "Hot"]
to   = "Hot"
```

---

## Graph Seed Script

For tests that need a pre-populated graph (walkthrough skill tests, MCP server tests),
use the seed script at `seed-graph.sh` in this directory. It emits event log events
to populate a known graph state without running a full extraction.

```bash
./test-fixtures/seed-graph.sh <event-log-port>
```

The seeded graph always contains:
- Service node: `temper-evolution` (id: `svc-evolution`)
- Service node: `temper-jit` (id: `svc-jit`)
- Component: `EvolutionRecordHandler` under `temper-evolution`
- States: `Open`, `Resolved`, `Superseded`, `Rejected` under the component
- FLOW edges: Open→Resolved (action: resolve), Open→Superseded, Open→Rejected
- INTEGRATION_POINT: temper-evolution → temper-jit (kind: INTERNAL, represents the
  record chain driving TransitionTable rebuilds)
- Layer bindings: all states bound to `evolution_record.ioa.toml`
