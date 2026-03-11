# Component 14: Confidence Scorer

## Component Overview

Computes confidence scores for all nodes after grounding and spec validation, then emits `NodeConfidenceSet` events. Enforces the no-silent-failures constraint: probe bindings that cannot be validated are marked `pending` with reasons before confidence is finalized.

## Dependencies

- **Internal**: Component 01 (Event Log) — emits NodeConfidenceSet and NodeProbeBindingSet events
- **Internal**: Component 11 (Grounding Engine) — grounding results + fallback tags
- **Internal**: Component 13 (IOA Spec Generator) — spec validation levels
- **Internal**: Component 12 (Contradiction Resolver) — gap node designations

## Implementation Scope

### Scoring Rules

| Condition | Score |
|-----------|-------|
| CONFIRMED + Temper L3 pass + active probe | 0.85–0.95 |
| CONFIRMED + Temper L3 pass + pending probe | 0.70 |
| CONFIRMED + Temper fail after revision | 0.50 |
| PARTIALLY_CONFIRMED | 0.40–0.65 |
| CONTRADICTED (gap node) | 0.20 |
| Third-party / external dependency stub | 0.0 |

Refinement within ranges:
- `0.85–0.95`: score = `0.85 + (active_probe_count / total_probe_bindings) * 0.10`
- `0.40–0.65` (PARTIALLY_CONFIRMED): score = `0.40 + (confirmed_checks / total_checks) * 0.25`
- **LSP fallback cap**: nodes grounded via tree-sitter fallback (any check `via_fallback: true`) → score capped at **0.65** regardless of other conditions

### Probe Binding State Enforcement

Before emitting confidence scores, the scorer finalizes all probe binding states:

1. For each node's probe bindings, check probe registry validity (via Component 03)
2. Bindings referencing invalid or unknown probe kinds → `state = "pending"`, `reason` populated
3. Bindings referencing valid probes → `state = "active"`
4. Emit `NodeProbeBindingSet` events for all binding state updates
5. Then emit `NodeConfidenceSet` events

The "no silent failures" invariant: **no probe enters the graph as `active` without passing both syntax schema check AND structural grounding check.**

### External Dependency Stubs

Nodes representing third-party or external dependencies that the extraction pipeline could not resolve:
- `destination_node = null` on an INTEGRATION_POINT
- External service stubs with no impl_refs
Score: **0.0**. These are explicitly unknown; not missing data.

### Confidence Report

The scorer produces a confidence report enumerating all non-green outcomes:

```
ConfidenceReport {
  pending_probes: [{
    node_id:         string
    probe_id:        string
    reason:          string          // validation failure reason
  }]

  gap_nodes: [{
    node_id:         string
    confidence:      float           // always 0.20
    contradiction:   string          // what produced the gap
  }]

  partial_specs: [{
    entity_name:     string
    spec_file:       string
    failure_reason:  string          // Temper failure reason
  }]

  fallback_nodes: [{
    node_id:         string
    confidence:      float
    note:            "LSP unavailable; grounded via tree-sitter (lower precision)"
  }]
}
```

This report is delivered to the Extraction Pipeline Orchestrator and stored alongside the extraction output.

## Validation Requirements

Every test must verify BOTH the in-memory score AND the event log emission.
A score computed but not emitted to the event log is invisible to other components.

**MUST execute these exact validation steps:**

1. **Full-confidence node — score AND event**: CONFIRMED + L3 pass + 2 active probes. Scorer runs. Assert: `node.effective_confidence ∈ [0.85, 0.95]`. AND: `EventLog.read_by_node(node_id)` contains a `NodeConfidenceSet` event with `score ∈ [0.85, 0.95]`. Both assertions required.

2. **Pending probe reduces score — event emitted**: CONFIRMED + L3 pass + 1 active probe + 1 pending probe. Assert: in-memory score == 0.70. AND: event log contains `NodeConfidenceSet{score: 0.70}` for this node. AND: event log contains `NodeProbeBindingSet{state: "pending", reason: <non-empty>}` emitted BEFORE the `NodeConfidenceSet` event.

3. **Partial spec reduces score — event emitted**: CONFIRMED but IOA spec failed Temper after 2 revisions. Assert: score == 0.50. AND: event log contains `NodeConfidenceSet{score: 0.50, reason: "IOA spec validation failed after revision"}`.

4. **Gap node — event and report**: Contradicted hypothesis. Assert: event log contains `NodeConfidenceSet{score: 0.20}`. AND: `ConfidenceReport.gap_nodes` contains an entry with `node_id` and non-empty `contradiction` string.

5. **Fallback cap — score AND event**: Node with `via_fallback: true` on all grounding checks, otherwise CONFIRMED + L3 pass. Assert: score ≤ 0.65. AND: event log `NodeConfidenceSet.score ≤ 0.65`. AND: `NodeConfidenceSet.reason` contains the word "fallback".

6. **No silent probe failures — exhaustive check**: After scorer runs on a batch of 10 nodes with mixed probe states, assert: `EventLog.read_from(start_position)` contains a `NodeProbeBindingSet` event for EVERY probe binding across ALL 10 nodes. Every binding has `state == "active"` or `state == "pending"`. Count of events == total probe bindings across all nodes. Zero bindings with null state.

7. **External stub — zero score AND event**: INTEGRATION_POINT with `destination_node == null`. Assert: score == 0.0. AND: event log `NodeConfidenceSet{score: 0.0, reason: "external dependency stub"}`.

8. **ConfidenceReport exhaustive coverage**: Run scorer on a batch containing: 2 nodes with pending probes, 1 gap node, 1 partial spec node, 1 fallback-grounded node. Assert: `report.pending_probes.length == 2`, `report.gap_nodes.length == 1`, `report.partial_specs.length == 1`, `report.fallback_nodes.length == 1`. No entry appears in two sections.

## Integration Points

**Exposes:**
```
ConfidenceScorer.score(
  grounding_report: GroundingReport,
  spec_results: SpecGenerationResult,
  resolution_report: ResolutionReport
) → ConfidenceReport
```

**Consumed by:**
- Component 15 (Extraction Pipeline Orchestrator) — Phase 6 execution; receives the confidence report
- Component 20 (Datadog Trace Enrichment) — may update scores post-enrichment
