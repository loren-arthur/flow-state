# Component 13: IOA Spec Generator

## Component Overview

Drafts IOA TOML spec files from the coordinating agent's canonical entity output. Submits each spec to the Temper L0–L3 validation cascade. On failure, re-engages the coordinating agent (max 2 revisions). Persistent failures are stored as low-confidence partial specs.

## Dependencies

- **Internal**: Component 10 (Coordinating Agent) — canonical entity structures as spec input
- **Internal**: Component 19 (Temper Data Layer) — L0–L3 validation cascade

## Implementation Scope

### IOA TOML Generation

Maps `CoordinatorOutput.canonical_entities` to Temper IOA TOML format:

```toml
# Example: Payment entity with parallel state variables
[entity.Payment]
initial_state = { payment_status = "PENDING" }

[entity.Payment.state_vars]
payment_status     = ["PENDING", "AUTHORIZED", "CAPTURED", "FAILED"]
fulfillment_status = ["UNCONFIRMED", "RESERVED", "FULFILLED"]

[[entity.Payment.actions]]
name     = "authorize"
requires = [{ var = "payment_status", value = "PENDING" }]
effects  = [{ var = "payment_status", new_value = "AUTHORIZED" }]

[[entity.Payment.actions]]
name     = "ship"
requires = [
  { var = "payment_status",     value = "CAPTURED" },
  { var = "fulfillment_status", value = "RESERVED" }
]
effects  = [{ var = "fulfillment_status", new_value = "FULFILLED" }]

[[entity.Payment.invariants]]
expression = "fulfillment_status != FULFILLED unless payment_status = CAPTURED"
```

### Temper Validation Cascade

L0–L3 checks (in order):
- **L0**: Syntactic validity — well-formed TOML, required fields present
- **L1**: Structural validity — all referenced states exist, all transitions reference valid states
- **L2**: Reachability — all states reachable from the initial state
- **L3**: Invariant inductiveness — invariants held by initial state and preserved by every transition

Temper returns structured error messages identifying the specific violation.

### Revision Cycle

On validation failure:
1. Send the failing spec + Temper error message to the coordinating agent as a revision request
2. Agent revises the spec (may use its tool set to investigate)
3. Re-submit to Temper
4. Max 2 revision iterations per entity

If spec still fails after 2 revisions:
- Store as **partial spec** with the Temper failure reason recorded
- Mark affected nodes **low-confidence** (score: 0.50, reason: "IOA spec validation failed after revision")
- Continue (do not block other entities)

### Output

```
SpecGenerationResult {
  entities: [{
    entity_name:       string
    spec_file:         string           // e.g. "payment.ioa.toml"
    validation_level:  "L0"|"L1"|"L2"|"L3"|"partial"
    failure_reason:    string | null
    is_partial:        bool
    revision_count:    int              // 0, 1, or 2
  }]
}
```

### Spec File Naming

Convention: `{entity_name_lowercase}.ioa.toml`. Specs are written to the representation directory managed by the Temper Data Layer. The event log records a `SpecUpdated` event for each spec file written.

### Fast-Path: Existing IOA TOML

If Phase 1 ingestion harvested existing IOA TOML files for an entity, those files skip Phase 2 hypothesis generation and go directly to Temper validation. If they pass, they are bound to the graph immediately with full confidence. The spec generator handles this fast-path.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Valid spec generation**: Provide canonical entity with two state variables and cross-variable guard. Generated TOML parses correctly. Temper L3 validates successfully. `validation_level == "L3"`.

2. **L0 failure**: Introduce a malformed TOML (missing required field). Temper returns L0 error. Revision request sent. After revision, spec is well-formed. Second Temper run passes L3.

3. **L2 reachability failure**: Entity has an unreachable state. Temper L2 fails. Revision adds a path to the unreachable state. Second Temper run passes.

4. **Persistent failure → partial spec**: Entity fails L3 validation after 2 revisions. `is_partial == true`. `failure_reason` contains the Temper error. Affected node has confidence 0.50 in the event log.

5. **Fast-path existing TOML**: Provide pre-existing `payment.ioa.toml`. It passes Temper validation directly. Event log contains `SpecUpdated` but no agent was invoked. `revision_count == 0`.

6. **SpecUpdated event**: For each successfully generated spec, `EventLog` contains a `SpecUpdated{spec_file, change}` event.

## Integration Points

**Exposes:**
```
IOASpecGenerator.generate(
  coordinator_output: CoordinatorOutput,
  existing_specs: { [entity_name]: string }   // pre-existing TOML content from Phase 1
) → SpecGenerationResult
```

**Consumed by:**
- Component 14 (Confidence Scorer) — spec validation results affect confidence scores
- Component 15 (Extraction Pipeline Orchestrator) — Phase 5 execution
