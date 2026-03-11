# Component 15: Extraction Pipeline Orchestrator

## Component Overview

Coordinates all six extraction phases in order. Manages service discovery, LSP lifecycle, agent parallelism, and the phase-by-phase handoffs. Produces the initial `actual` representation: a populated property graph, IOA spec files, and a confidence report.

## Dependencies

- **Internal**: Component 01 (Event Log) — writes all extraction events
- **Internal**: Component 07 (LSP Client) — lifecycle management
- **Internal**: Component 08 (Tree-sitter Query Engine) — initialized at startup
- **Internal**: Component 09 (Service Extraction Agent) — Phase 2 parallel execution
- **Internal**: Component 10 (Coordinating Agent) — Phase 2 synthesis
- **Internal**: Component 11 (Grounding Engine) — Phase 3
- **Internal**: Component 12 (Contradiction Resolver) — Phase 4
- **Internal**: Component 13 (IOA Spec Generator) — Phase 5
- **Internal**: Component 14 (Confidence Scorer) — Phase 6
- **Internal**: Component 19 (Temper Data Layer) — spec file management

## Implementation Scope

### Phase 1: Ingestion

**Service discovery:**
```
discover_services(root_path: string) → [ServiceDescriptor]

ServiceDescriptor {
  service_id:    string     // uuid
  name:          string
  path:          string
  language:      string
  build_file:    string     // go.mod, Cargo.toml, etc.
  docker_config: string | null
}
```

Sources (in priority): directory layout, build files (`go.mod`, `Cargo.toml`, `package.json`, `pyproject.toml`), Docker configs. Each discovered service becomes a top-level `CONTAINS` node candidate.

**LSP launch:** For each service, call `LSPClient.initialize(service.path)`. Run concurrently. Record which services have `fallback: true` (for confidence cap enforcement later).

**Existing spec harvesting:**
```
harvest_existing_specs(root_path: string) → ExistingSpecs {
  openapi:    [{ service_id, endpoints: [{ method, path }] }]
  db_schemas: [{ service_id, tables: [{ name, fields }] }]
  proto_avro: [{ service_id, message_schemas }]
  ioa_toml:   [{ entity_name, content: string }]   // fast-path entities
}
```

**Event log initialization:** Emit `NodeCreated` for each top-level service node.

### Phase 2: Agent Hypothesis Generation

**Service agents (parallel):**
```
run_service_agents(services: ServiceDescriptor[], existing_specs: ExistingSpecs)
  → ServiceAgentOutput[]
```
Run one `ServiceExtractionAgent` per service concurrently. Skip entities covered by fast-path IOA TOML.

**Coordinating agent (sequential, after all service agents complete):**
```
run_coordinating_agent(service_outputs: ServiceAgentOutput[]) → CoordinatorOutput
```

### Phase 3: Grounding

```
run_grounding(
  service_outputs: ServiceAgentOutput[],
  coordinator_output: CoordinatorOutput
) → GroundingReport
```

After grounding, emit initial node events to the event log:
- `NodeCreated` for each component/state/function node
- `NodeImplRefSet` for confirmed impl_refs
- `NodeProbeBindingSet` with preliminary binding state

### Phase 4: Contradiction Resolution

```
run_contradiction_resolution(grounding_report: GroundingReport) → ResolutionReport
```

After resolution, emit `NodeCreated` for gap nodes with confidence 0.20.

### Phase 5: IOA Spec Validation

```
run_spec_generation(
  coordinator_output: CoordinatorOutput,
  existing_specs: ExistingSpecs.ioa_toml
) → SpecGenerationResult
```

After generation, emit `SpecUpdated` for each spec file written.

### Phase 6: Binding and Confidence Scoring

```
run_confidence_scoring(
  grounding_report: GroundingReport,
  spec_results: SpecGenerationResult,
  resolution_report: ResolutionReport
) → ConfidenceReport
```

Emit in order:
1. `ContainsRelAdded` — parent → child relationships
2. `EdgeCreated` — FLOW and CROSS_BRANCH_DEP edges
3. `NodeDataShapeSet` — confirmed data shapes
4. `NodeProbeBindingSet` — all probe bindings (active or pending)
5. `NodeConfidenceSet` — all confidence scores
6. `NodeLayerBound` / `EdgeLayerBound` — confirmed layer bindings
7. Final `SpecUpdated` for any spec revisions during Phase 5

**Extraction checkpoint:** Write `DesignSessionCommitted` equivalent checkpoint to mark extraction complete.

### Phase 6 Event Ordering Enforcement

The orchestrator enforces ordering constraints before emitting:
1. All `NodeCreated` events before any events referencing those node IDs
2. `ContainsRelAdded` only after parent exists
3. `ProbeRegistryUpdated` before `NodeProbeBindingSet` for that probe_id
4. `ProvenanceEdgeAdded` before `NodeDataShapeSet` referencing that provenance_ref

### Optional: Datadog Enrichment

If Datadog traces are provided:
```
run_datadog_enrichment(traces_path: string) → void
```
Invokes Component 20 as a post-extraction pass. Appended to event log after the extraction checkpoint.

### Progress Reporting

The orchestrator emits progress events during extraction (not to the event log; to a separate progress channel):
```
ExtractionProgress {
  phase:    1 | 2 | 3 | 4 | 5 | 6
  message:  string
  services_complete: int
  services_total:    int
}
```

## Validation Requirements

**MUST execute these exact validation steps:**

1. **End-to-end on minimal fixture**: Run extraction on a fixture with 2 services (Go + Python), each with 1 entity and 3 states. Event log after extraction contains: `NodeCreated` × (2 service nodes + components), `SpecUpdated` × 1, `NodeConfidenceSet` for all nodes. Confidence report generated.

2. **Phase order**: Log events appear in phase order: NodeCreated for services (Phase 1) before NodeCreated for components (Phase 3), before EdgeCreated (Phase 6).

3. **Parallel service agents**: With 3 services, Phase 2 runs 3 service agent processes concurrently. Elapsed time is bounded by the slowest single agent, not the sum of all agents.

4. **LSP lifecycle**: After extraction completes, all LSP server subprocesses are shut down. No orphaned processes.

5. **Checkpoint**: Event log ends with a checkpoint event after Phase 6.

6. **Fast-path existing TOML**: Service with an existing `.ioa.toml` skips Phase 2 agent for that entity. `SpecUpdated` emitted for the existing spec. Phase 2 agent output does not include that entity.

7. **Confidence report delivered**: After extraction, `confidence_report` is available and non-empty for any service with pending probes or gap nodes.

## Integration Points

**Exposes:**
```
ExtractionOrchestrator.run(
  root_path: string,
  options?: { datadog_traces_path?: string }
) → { event_log_position: u64, confidence_report: ConfidenceReport }
```

**Consumed by:**
- The top-level CLI/server entry point
- Component 16 (Representation Manager) — extraction completion triggers mode availability
