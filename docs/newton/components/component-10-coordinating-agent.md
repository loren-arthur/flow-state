# Component 10: Coordinating Agent

## Component Overview

A Claude SDK agent that synthesizes cross-service entities from all service agent outputs. Its primary task is determining the structure of each entity's state machine from multiple partial views — specifically distinguishing sequential stages from parallel state variables and identifying cross-variable guards.

## Dependencies

- **Internal**: Component 09 (Service Extraction Agent) — consumes all service agent outputs; can re-engage agents for clarification
- **External**: Claude Anthropic SDK — agent runtime

## Implementation Scope

### Agent Tools

```
read_service_hypotheses(service_id: string) → ServiceAgentOutput
  Read the full output from a service agent.

list_cross_service_entities() → [{ entity_name, contributing_services: string[] }]
  All entities referenced by more than one service agent.
  Each entry includes the list of service_ids that contributed views.

query_service_agent(service_id: string, question: string) → string
  Re-engage a specific service agent for clarification.
  The service agent receives the question as a new conversation turn.
  Returns the agent's text response (not a structured output).
```

### Key Synthesis Task: Sequential vs. Parallel State Variables

Given multiple service agents proposing states for the same entity, the coordinator determines:

**Sequential stages**: states representing the same aspect of the entity progressing through a lifecycle. `PENDING_PAYMENT → AUTHORIZED → CAPTURED` are sequential — an Order can only be in one of these at a time.

**Parallel state variables**: states representing independent aspects that evolve concurrently. `payment_status` and `fulfillment_status` are parallel — an Order can simultaneously be `PAYMENT_AUTHORIZED` and `ITEMS_RESERVED`.

**Cross-variable guards**: transitions requiring multiple state variables to be in specific states simultaneously. `ship` requires `payment_status=CAPTURED AND fulfillment_status=RESERVED`.

### Output Schema

```
CoordinatorOutput {
  canonical_entities: [{
    entity_name: string

    state_vars: [{
      name:   string                  // e.g. "payment_status"
      states: string[]                // e.g. ["PENDING", "AUTHORIZED", "CAPTURED", "FAILED"]
    }]

    transitions: [{
      name:    string
      requires: [{ var: string, value: string }]   // guards
      effects:  [{ var: string, new_value: string }]
    }]

    invariants: string[]             // e.g. "fulfillment_status != FULFILLED unless payment_status = CAPTURED"

    confidence: float                // coordinator's confidence in the synthesis
    source_services: string[]        // which services contributed
  }]

  conflicts: [{
    entity_name:  string
    description:  string             // why this could not be auto-resolved
    contributions: ServiceContribution[]
  }]
}
```

### Conflict Handling

Genuine conflicts (two service agents proposing the same state name with incompatible semantics) are surfaced in `conflicts` rather than silently resolved. A conflict triggers creation of a gap node for the affected entity in Phase 4.

Heuristic: if two contributions use the same state name but different code evidence and the coordinator cannot determine they're the same, it's a conflict. If they use different state names that clearly model the same lifecycle stage, coordinator merges them and notes the normalization.

### IOA Spec Draft Generation Input

The coordinator's output feeds directly into Phase 5 (IOA Spec Generator). The `canonical_entities` output is structured to map 1:1 to the IOA TOML format:
- `state_vars` → IOA state variable declarations
- `transitions` with `requires`/`effects` → IOA actions with guards and effects
- `invariants` → IOA invariant declarations

### Resource Limits

- Max tool calls: 200 (coordinator has broader scope than service agents)
- Timeout: 10 minutes

## Validation Requirements

LLM outputs are non-deterministic. Tests provide precise structured inputs and assert structural
properties of the output, not exact strings. All inputs are frozen fixtures committed to the repo.

**MUST execute these exact validation steps:**

1. **Schema validation (baseline)**: Every invocation passes the `CoordinatorOutput` JSON schema validator. `canonical_entities` is a non-null array. Every entity has: `entity_name` (string), `state_vars` (non-empty array), `transitions` (non-empty array), `source_services` (non-empty array). Write this validator; it gates all other tests.

2. **Parallel state variable synthesis — frozen fixture**: Use the frozen fixture at `test-fixtures/coordinator-input-order.json` (committed to repo). This fixture contains the three service contributions: order-service, payment-service, inventory-service. Assert output contains an entity where `state_vars.length >= 2` and at least one `state_var.name` matches `payment_status` or `fulfillment_status` (case-insensitive).

3. **Cross-variable guard detected**: Same frozen fixture. Assert at least one transition has `requires.length >= 2` (multi-variable guard). The coordinator does not need to name it "ship" — but a transition requiring two simultaneous state variable conditions must be present.

4. **Invariant present**: Same frozen fixture. Assert `canonical_entities[0].invariants.length >= 1`. Content is not validated (LLM-generated) — just that the field is non-empty.

5. **Genuine conflict surfaces — frozen fixture**: Use `test-fixtures/coordinator-input-conflict.json` (committed): two service agents where `SUSPENDED` appears with incompatible semantics. Assert `conflicts.length >= 1` in the output. The conflict entry has a non-empty `description`.

6. **Source services tracked**: For the order fixture, the Order entity's `source_services` array contains all three contributing service IDs. Assert `source_services.length == 3`.

7. **Temper round-trip**: Take the coordinator output, generate the IOA TOML via Component 13, and run `temper verify`. Assert `all_passed: true`. This is the integrating test that proves the coordinator's output is actually valid — not just structurally correct but formally verifiable. If Temper rejects it, the coordinator output is wrong even if it passed schema validation.

## Integration Points

**Exposes:**
```
CoordinatingAgent.run(service_outputs: ServiceAgentOutput[]) → Promise<CoordinatorOutput>
```

**Consumed by:**
- Component 13 (IOA Spec Generator) — canonical entities as spec input
- Component 15 (Extraction Pipeline Orchestrator) — phases 2→3 handoff
