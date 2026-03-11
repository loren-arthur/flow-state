# Component 19: Temper Data Layer

## Component Overview

The formal specification layer. A fork of the Temper framework — owns IOA spec TOML file management, the L0–L3 validation cascade, and the verification oracle. The entire existing Temper system is forked; this component documents the interfaces this system exposes to other components and the extensions required beyond what Temper provides today.

## Dependencies

- **External**: Temper repository (fork base) — all existing Temper functionality inherited
- **Internal**: Component 01 (Event Log) — emits `SpecUpdated` events when specs are written/modified

## Implementation Scope

### What Temper Already Provides

The following are assumed to exist in the forked Temper codebase:
- IOA TOML spec parsing and storage
- L0 validation: syntactic validity (well-formed TOML, required fields)
- L1 validation: structural validity (referenced states exist, transitions reference valid states)
- L2 validation: reachability (all states reachable from initial state)
- L3 validation: invariant inductiveness (invariants held by initial state, preserved by every transition)
- Structured error messages identifying specific violations

### Extensions Required from Fork

**1. Validation cascade API (if not already exposed as library)**

Temper may be primarily a CLI tool. The fork must expose validation as a callable function (not a subprocess):

```
temper_validate(spec_file: string) → ValidationResult {
  level_reached:  "L0" | "L1" | "L2" | "L3" | "none"
  passed:         bool
  errors:         [{ level: string, message: string, location?: string }]
}
```

**2. Oracle interface**

If not already present in Temper, add:

```
temper_oracle(entity: string, current_state: StateMap, action: string) → OracleResult {
  reachable:      bool         // is this action applicable in current_state?
  expected_state: StateMap     // resulting state after action
  guard_violated: string | null
}

StateMap = { [state_var_name]: string }  // e.g. { payment_status: "AUTHORIZED" }
```

**3. Spec file management**

The Temper fork manages the canonical IOA TOML files on disk. Other components reference specs by filename; this component owns the files.

```
write_spec(entity_name: string, content: string) → { spec_file: string }
  Write or overwrite a spec file. Emit SpecUpdated event to event log.

read_spec(spec_file: string) → string
  Read raw TOML content.

read_spec_entity(spec_file: string, entity: string) → ParsedEntity
  Read parsed entity definition.

list_specs() → [{ spec_file: string, entities: string[], validation_level: string }]
```

**4. Parallel state variable support**

Standard Temper IOA may model single state variables. Verify that the fork's spec format supports:
- Multiple `state_vars` per entity
- Guards referencing multiple state variables (`requires = [{ var, value }, ...]`)
- Effects updating specific state variables

If Temper does not support this natively, the fork must add it.

### Interface Summary

```
TemperDataLayer.validate(spec_file: string) → ValidationResult
TemperDataLayer.validate_content(content: string) → ValidationResult
TemperDataLayer.oracle(entity: string, state: StateMap, action: string) → OracleResult
TemperDataLayer.write_spec(entity_name: string, content: string) → { spec_file: string }
TemperDataLayer.read_spec(spec_file: string) → string
TemperDataLayer.read_spec_entity(spec_file: string, entity: string) → ParsedEntity
TemperDataLayer.list_specs() → SpecSummary[]
```

### Validation Cascade Run Order

Always runs L0 → L1 → L2 → L3 in order. Stops at first failure — if L1 fails, L2 and L3 are not run. Returns the level reached and all errors at the failing level.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **L3 valid spec**: Write a valid Payment spec with two state variables and cross-variable guard. `validate(spec_file).passed == true` and `level_reached == "L3"`.

2. **L0 failure**: Write malformed TOML (syntax error). `validate().level_reached == "none"` and `errors[0].level == "L0"`.

3. **L2 reachability failure**: Write spec with an unreachable state. `validate().level_reached == "L1"` (L2 fails). `errors[0].level == "L2"` and `errors[0].message` identifies the unreachable state.

4. **L3 invariant failure**: Write spec where invariant is not preserved by a transition. `validate().level_reached == "L2"`. `errors[0].level == "L3"`.

5. **Oracle — valid action**: `oracle("Payment", {payment_status: "PENDING"}, "authorize")` → `{ reachable: true, expected_state: {payment_status: "AUTHORIZED"} }`.

6. **Oracle — guard violated**: `oracle("Payment", {payment_status: "CAPTURED"}, "authorize")` → `{ reachable: false, guard_violated: "payment_status must be PENDING" }`.

7. **Parallel state variable oracle**: `oracle("Order", {payment_status: "CAPTURED", fulfillment_status: "RESERVED"}, "ship")` → `{ reachable: true, expected_state: {payment_status: "CAPTURED", fulfillment_status: "FULFILLED"} }`.

8. **SpecUpdated event — representation event log**: `write_spec("EvolutionRecord", content)` → our representation `EventLog` (component-01, NOT Temper's entity event store) contains `SpecUpdated{spec_file="evolution_record.ioa.toml"}`. Verify via `EventLog.read_from(0)`, not via Temper's own storage. These are two distinct event stores. Temper persists spec files to its own registry; we emit a `SpecUpdated` event to our log so the delta projector can find it.

9. **Oracle API exists and handles multi-var state (verify before implementing)**: Before writing tests 5–7, confirm `temper-jit` exposes an oracle-style function accepting a `StateMap` (BTreeMap of variable→value). The audit confirmed `EvalContext` supports multiple variables in `evaluate_ctx()`, but verify the public API surface before implementing. If the API differs from the design, update the oracle interface to match what actually exists rather than wrapping it awkwardly.

## Integration Points

**Exposes:**
```
TemperDataLayer.validate(spec_file: string) → ValidationResult
TemperDataLayer.oracle(entity: string, state: StateMap, action: string) → OracleResult
TemperDataLayer.write_spec(entity_name: string, content: string) → { spec_file: string }
TemperDataLayer.read_spec(spec_file: string) → string
TemperDataLayer.list_specs() → SpecSummary[]
```

**Consumed by:**
- Component 06 (Graph MCP Server) — `get_ioa_spec` tool
- Component 13 (IOA Spec Generator) — L0–L3 validation during extraction
- Component 16 (Representation Manager) — L0–L3 gate on design session commit
