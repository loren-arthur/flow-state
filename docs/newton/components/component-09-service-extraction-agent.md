# Component 09: Service Extraction Agent

## Component Overview

A Claude SDK agent that actively investigates a single service's codebase and produces entity contributions: partial views of cross-service entities as seen from this service, plus component/node hypotheses with grounding evidence. Runs in parallel (one per service).

## Dependencies

- **Internal**: Component 07 (LSP Client) — `lsp_definition`, `lsp_references` tools
- **Internal**: Component 08 (Tree-sitter Query Engine) — `tree_sitter_query` tool
- **External**: Claude Anthropic SDK — agent runtime (tool-calling loop)

## Implementation Scope

### Agent Tools

The agent is given the following tool set at runtime:

```
read_file(path: string) → string
  Read any source file within the service directory.

lsp_definition(file: string, symbol: string) → { file, line, character } | null
  Resolve symbol definition location.

lsp_references(file: string, symbol: string) → [{ file, line, character }]
  Find all call sites for a symbol.

tree_sitter_query(file: string, query: string) → Match[]
  Structured syntax query.

read_schema(name: string) → string
  Read a harvested schema (DB migration, OpenAPI, Protobuf/Avro).
  Available schemas are passed in the agent's context.

read_adjacent_hypotheses(node_id: string) → Hypothesis[]
  Read already-confirmed hypotheses for adjacent nodes.
  Maintains cross-node consistency within a service.
```

### Agent Context (provided at invocation)

```
ServiceContext {
  service_id:      string
  service_name:    string
  service_path:    string
  language:        string
  entry_points:    [{ file, function }]       // main handlers, top-level routes
  top_level_modules: string[]
  readme:          string | null
  available_schemas: string[]                 // names passable to read_schema
}
```

### Agent Output Schema

```
ServiceAgentOutput {
  service_id: string

  entity_contributions: [{
    entity_name:    string
    service_view:   string           // "payment_status: PENDING → AUTHORIZED → CAPTURED | FAILED"
    states:         [{ name, description, code_refs: [{ file, line, symbol }] }]
    transitions:    [{ name, from_state, to_state, code_refs }]
    state_var_hint: string           // "payment_status" — the aspect this view represents
  }]

  nodes: [{
    name:       string
    layer:      "SERVICE" | "COMPONENT" | "ENTITY" | "FUNCTION"
    type:       "STATE" | "PROBE_POINT" | "INTEGRATION_POINT"
    data_shape: { fields: [{ name, type, values? }] }
    actions:    string[]
    impl_refs:  [{ file, line, function, symbol }]
  }]

  probe_specs: [{
    node_name:  string
    kind:       "DD_METRIC" | "DD_SPAN"
    spec:       object
  }]

  layer_bindings: [{
    node_name:  string
    entity:     string
    state:      string | null
    action:     string | null
  }]
}
```

### Evidence Tagging

Every hypothesis (entity contribution, node, probe spec) must cite the code evidence that grounded it:
- `code_refs`: `[{ file: string, line: int, symbol: string }]`

Evidence is required. The agent is instructed to not include hypotheses it cannot ground in specific file/line evidence.

### Agent Prompt Design

The system prompt instructs the agent to:
1. Start by reading entry points and README
2. Follow the data: trace state-bearing data structures through their lifecycle
3. For each entity it encounters, produce a contribution showing this service's view of that entity's states
4. For each component, cite the specific code implementing each state/transition
5. Distinguish between states this service manages vs. states it only reads
6. Do not guess — if a state's code location is unclear, emit it with a note about uncertainty

The agent is explicitly told: "You are not producing the complete IOA spec. You are producing your service's view of each entity. The coordinating agent will synthesize the full spec."

### Parallelism

Service agents run concurrently. Each agent has access only to its own service's files. They do not share context or communicate during Phase 2.

### Resource Limits

- Max tool calls per agent: 100 (configurable; prevents runaway agents on very large services)
- Max output size: 50KB serialized JSON
- Timeout: 5 minutes per agent

## Validation Requirements

LLM outputs are non-deterministic. These tests verify STRUCTURE and COVERAGE, not exact content.
The fixture is `../../temper/crates/temper-evolution/` — we know exactly what it contains.

**MUST execute these exact validation steps:**

1. **Schema validation**: Every invocation must produce output that passes the `ServiceAgentOutput` JSON schema validator without errors. Specifically: `entity_contributions` is a non-null array, every contribution has non-empty `entity_name` and non-empty `states`, every state has non-empty `code_refs`. Write this as a schema validator and run it on every test output — it is the baseline pass/fail gate for all agent tests.

2. **Fixture coverage — known entities found**: Invoke on `temper-evolution/`. Assert output contains an `entity_contribution` where `entity_name` matches one of: `["EvolutionRecord", "RecordStatus", "RecordHeader", "ObservationRecord"]`. The agent is not required to name it exactly "EvolutionRecord" — but at least one entity contribution must reference `records.rs` in its `code_refs`.

3. **Evidence grounding — real file paths**: All `code_refs[].file` values in the output are paths that actually exist on disk. Assert: for every `code_ref`, `fs::metadata(code_ref.file).is_ok() == true`. No hallucinated paths.

4. **Evidence grounding — line numbers in range**: All `code_refs[].line` values are within the actual file's line count. Assert: for every `code_ref`, `line <= line_count(code_ref.file)`.

5. **State discovery**: Output contains at least 3 states for the `EvolutionRecord` entity (we know there are 4: Open, Resolved, Superseded, Rejected). This is a lower bound — the agent may not find all states, but finding < 3 on this specific fixture is a failure signal.

6. **Tool call limit enforcement**: Invoke on a fixture that would require > `max_tool_calls` to fully explore (e.g., the entire temper workspace). Agent stops at the limit and returns output with `truncated: true`. The returned output still passes schema validation (step 1). It does NOT throw an exception or return an error object.

7. **Fallback tagging propagates**: Invoke with LSP disabled (override to unavailable). All `code_refs` in the output have `via_fallback: true`. Schema validation still passes.

## Integration Points

**Exposes:**
```
ServiceExtractionAgent.run(context: ServiceContext) → Promise<ServiceAgentOutput>
```

**Consumed by:**
- Component 10 (Coordinating Agent) — reads all service agent outputs
- Component 12 (Contradiction Resolver) — re-engages agent with contradiction feedback
