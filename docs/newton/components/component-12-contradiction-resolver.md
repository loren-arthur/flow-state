# Component 12: Contradiction Resolver

## Component Overview

For each CONTRADICTED hypothesis, re-engages the originating service agent with structured feedback from the grounding engine. The agent either corrects the evidence, accepts the contradiction as a gap, or finds the state under a different name. Max 1 revision cycle per hypothesis.

## Dependencies

- **Internal**: Component 09 (Service Extraction Agent) — re-engages the agent with contradiction context
- **Internal**: Component 11 (Grounding Engine) — receives CONTRADICTED hypotheses; may re-ground revised hypotheses

## Implementation Scope

### Re-engagement Message Format

The contradiction is delivered to the service agent as a structured tool feedback message (not a free-form question). The format is identical to what the Grounding Engine produces in `contradiction_detail`:

```
"You proposed state 'Suspended' grounded at payment_service/src/processor.rs:142.
 lsp_definition finds no symbol 'SUSPENDED' at that location.
 The enum at processor.rs:89 has values: PENDING, AUTHORIZED, CAPTURED, FAILED.
 Use your tools to determine: does a Suspended state exist under a different name,
 or is it absent from this service?"
```

### Agent Response Outcomes

Three valid outcomes from re-engagement:

1. **Revised hypothesis**: agent finds the state under a different name, provides corrected impl_ref and symbol. → The revised hypothesis is re-grounded (one more grounding pass).

2. **Gap acceptance**: agent confirms the state does not exist in its service. → Hypothesis becomes a gap node (confidence 0.20, retained in graph).

3. **Corrected binding**: agent finds the concept exists but bound to a different entity/state name. → Layer binding corrected; hypothesis re-grounded with new evidence.

### Iteration Limit

- Max 1 revision cycle per CONTRADICTED hypothesis (re-engage once, accept outcome)
- If re-grounding after revision still yields CONTRADICTED → gap node

### Gap Node Specification

When a hypothesis becomes a gap:
```
GapNode {
  ...NodeSpec
  confidence:         0.20
  gap_reason:         string    // the contradiction detail
  gap_source:         "CONTRADICTED_AFTER_REVISION" | "CONTRADICTED_NO_REVISION"
}
```

Gap nodes are retained in the graph. They surface to the user in the confidence report as explicit unknowns. They are not discarded.

### Resolution Report

```
ResolutionReport {
  resolved: [{
    original_hypothesis: string    // node name
    outcome:             "REVISED" | "GAP" | "CORRECTED_BINDING"
    revised_evidence:    ImplRef[] | null
    gap_reason:          string | null
  }]
}
```

## Validation Requirements

The resolver's core logic (routing, iteration limit, event emission) is tested with a MOCK agent.
The real agent behavior is tested in the end-to-end integration test.
This separation makes the resolver deterministically testable.

**MUST execute these exact validation steps:**

1. **REVISED outcome — mock agent**: Configure resolver with a mock agent that returns a preset revised hypothesis: `{symbol: "RecordStatus::Resolved", file: "records.rs", line: 65}`. Send CONTRADICTED hypothesis for `SUSPENDED`. Mock agent responds with the revised hypothesis. Re-grounding (on the real fixture) CONFIRMS it (Resolved exists at line 65). Assert `outcome == "REVISED"`. Event log contains `NodeImplRefSet` with the updated line/symbol.

2. **GAP outcome — mock agent**: Configure mock agent to return `{accepts_gap: true, reason: "SUSPENDED does not exist in temper-evolution"}`. Send CONTRADICTED hypothesis. Assert `outcome == "GAP"`. Event log contains: `NodeCreated` for the gap node, `NodeConfidenceSet{score: 0.20}`, `NodeImplRefSet` with the `gap_reason` string matching the agent's response. Verify the exact event sequence in the log: NodeCreated BEFORE NodeConfidenceSet.

3. **CONFIRMED/PARTIALLY_CONFIRMED pass through**: Call `resolve([confirmed_hypothesis, partially_confirmed_hypothesis])`. Assert mock agent is NEVER called. Assert both hypotheses appear in `resolution_report.resolved` with `outcome == "PASS_THROUGH"` (or equivalent). No events emitted for them.

4. **Iteration limit — mock agent always revises, grounding always contradicts**: Mock agent always returns a revised hypothesis. Grounding engine (real) always returns CONTRADICTED (because the revised symbol also doesn't exist). Assert: mock agent called exactly ONCE (max 1 revision). Final outcome == "GAP". Gap node emitted with `gap_source == "CONTRADICTED_AFTER_REVISION"`.

5. **Gap node event ordering**: After gap creation in step 2, run `EventLog.read_by_node(gap_node_id)`. Assert events appear in this order: `NodeCreated`, then `NodeConfidenceSet{score: 0.20}`, then `NodeImplRefSet`. Any other ordering is a bug.

6. **Multiple contradictions in one batch**: Send 3 CONTRADICTED hypotheses. Mock agent returns: gap for first, revision for second (grounding confirms), gap for third. Assert all 3 are resolved independently. Gap count in event log == 2. REVISED count == 1. No hypothesis's resolution affects another's.

## Integration Points

**Exposes:**
```
ContradictionResolver.resolve(
  contradicted: GroundingReport.hypotheses[],
  agent_factory: (service_id: string) → ServiceExtractionAgent
) → ResolutionReport
```

**Consumed by:**
- Component 15 (Extraction Pipeline Orchestrator) — Phase 4 execution
