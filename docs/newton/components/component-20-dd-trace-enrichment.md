# Component 20: Datadog Trace Enrichment

## Component Overview

Optional post-extraction pass that uses Datadog APM traces to upgrade extraction quality. Not a re-extraction — adds confidence updates and fills gaps that static analysis could not confirm. Runs after the extraction checkpoint and appends new events to the event log.

## Dependencies

- **Internal**: Component 01 (Event Log) — appends enrichment events after extraction checkpoint
- **Internal**: Component 02 (Property Graph Store) — reads extracted nodes; finds gap nodes and low-confidence nodes
- **Internal**: Component 19 (Temper Data Layer) — validates candidate IOA guard upgrades
- **Internal**: Component 14 (Confidence Scorer) — emits updated NodeConfidenceSet events

## Implementation Scope

### Inputs

```
EnrichmentInput {
  traces_path:   string          // path to Datadog APM trace export (JSON/Parquet)
  service_filter: string[]       // which services to enrich (default: all)
  min_sequences:  int            // min observed sequences for confidence upgrade (default: 100)
}
```

### Enrichment Steps

**Step 1: Span ingestion**

Parse APM spans from `traces_path`. Group into sequences per entity (a sequence = a chain of spans representing one entity's state transitions in a single request trace).

**Step 2: State transition inference**

For each span sequence, infer the state transitions observed:
```
observed_transition {
  entity:       string
  from_state:   string    // inferred from span attributes/tags
  action:       string    // inferred from operation name
  to_state:     string
  span_id:      string
  service:      string
}
```

**Step 3: Transition validation against graph**

For each observed transition, check if it's present in the extracted graph:
- Found → no action (confirms existing extraction)
- Not found → create candidate gap node with `confidence = 0.45` (observed but not extracted)

States appearing in traces but absent from the graph are "implicit states" — e.g., `throttled`, `retry_in_progress`. These are added as low-to-medium confidence nodes for user review.

**Step 4: Daikon-style invariant mining**

For each extracted state with >50 observed span sequences, collect observed field values from span attributes per state. Apply simple invariant candidates:
- Always-true field values per state (e.g., `status == "AUTHORIZED"` in every AUTHORIZED span)
- Range invariants for numeric fields
- Nullability patterns

Surface candidates as `InvariantCandidate` for the IOA spec generator to evaluate against Temper L3.

**Step 5: Active probe validation**

For each node with `state = "active"` probe bindings, validate the probe spec against known-good span responses from the trace corpus:
- If spans matching the probe's operation/resource are observed and match the assertion → probe confirmed
- If no matching spans observed → probe remains active but flagged as "unobserved in traces"

**Step 6: Confidence score upgrades**

For nodes with `>= min_sequences` observed trace sequences:
- CONFIRMED nodes: upgrade confidence by up to +0.10 (capped at 0.95)
- Gap nodes with observed transitions: upgrade to 0.45 (from 0.20) + add `trace_confirmed: true`

### Output Events

Appended to the event log after extraction checkpoint:
```
NodeConfidenceSet    — for upgraded confidence scores
NodeCreated          — for implicit state nodes discovered from traces
NodeProbeBindingSet  — for probe confirmation status updates
SpecUpdated          — for candidate invariant additions (Temper-validated)
```

These events are appended after the initial extraction checkpoint. The extraction checkpoint remains the baseline; enrichment events layer on top.

### Invariant Candidate Handling

Invariant candidates that pass Temper L3 validation are written to the IOA spec via `TemperDataLayer.write_spec()`. Candidates that fail L3 are stored as annotations on the node (not in the spec) for user review.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Confidence upgrade**: Load traces with >100 sequences for a node with current confidence 0.75. After enrichment, `NodeConfidenceSet` event shows confidence ≤ 0.85 (capped) and > 0.75.

2. **Implicit state discovery**: Traces contain spans with operation `payment.throttle` not present in graph. After enrichment, event log contains `NodeCreated` for a new "throttled" state node with confidence 0.45.

3. **Gap node upgrade**: Gap node (confidence 0.20) has 120 observed matching transitions in traces. After enrichment, `NodeConfidenceSet` shows confidence 0.45 and the node has `trace_confirmed: true`.

4. **Invariant mining**: Extracted state with 80 spans all showing `currency == "USD"`. Candidate invariant generated and passes Temper L3. `SpecUpdated` event in log.

5. **No pre-checkpoint modifications**: Enrichment events are all appended AFTER the extraction checkpoint. `EventLog.read_range(0, checkpoint_position)` does not contain any enrichment events.

6. **Service filter**: Invoke with `service_filter = ["payment-service"]`. Enrichment events only for payment-service nodes. Other service nodes unchanged.

## Integration Points

**Exposes:**
```
DDTraceEnrichment.run(input: EnrichmentInput) → EnrichmentSummary {
  nodes_upgraded:      int
  implicit_states_added: int
  invariants_added:    int
  probes_confirmed:    int
}
```

**Consumed by:**
- Component 15 (Extraction Pipeline Orchestrator) — optional post-extraction step
