# Component Index

| # | Component | Description | Complexity | Wave |
|---|-----------|-------------|-----------|------|
| 01 | [Event Log](component-01-event-log.md) | Append-only immutable write-ahead record for all graph stores | Simple | 1 |
| 02 | [Property Graph Store](component-02-property-graph.md) | Traversable node/edge store; lazy loading; confidence propagation | Complex | 2 |
| 03 | [Probe Registry Store](component-03-probe-registry.md) | Normalized probe definitions; pluggable kind validators | Simple | 2 |
| 04 | [Provenance Graph Store](component-04-provenance-graph.md) | Field-level ownership directed graph; cross-service dep detection | Simple | 2 |
| 05 | [Graph Query Engine](component-05-graph-query.md) | Full-text + structured search across property graph; relevance ranking | Moderate | 3 |
| 06 | [Graph MCP Server](component-06-graph-mcp-server.md) | MCP tool server exposing all graph read/write operations | Moderate | 4 |
| 07 | [LSP Client](component-07-lsp-client.md) | LSP subprocess management (gopls/pyright/rust-analyzer/ts-server) | Moderate | 3 |
| 08 | [Tree-sitter Query Engine](component-08-tree-sitter.md) | Structural syntax queries; grounding helpers; LSP fallback | Simple | 1 |
| 09 | [Service Extraction Agent](component-09-service-extraction-agent.md) | Claude SDK agent producing entity contributions per service | Complex | 4 |
| 10 | [Coordinating Agent](component-10-coordinating-agent.md) | Claude SDK agent synthesizing cross-service entities and parallel state vars | Complex | 5 |
| 11 | [Grounding Engine](component-11-grounding-engine.md) | Mechanical hypothesis verification via LSP + tree-sitter | Moderate | 5 |
| 12 | [Contradiction Resolver](component-12-contradiction-resolver.md) | Re-engages service agents with contradictions; produces gap nodes | Moderate | 6 |
| 13 | [IOA Spec Generator](component-13-ioa-spec-generator.md) | Drafts IOA TOML; runs Temper L0–L3 cascade; revision cycle | Moderate | 6 |
| 14 | [Confidence Scorer](component-14-confidence-scorer.md) | Scoring rules + no-silent-failures probe enforcement | Simple | 7 |
| 15 | [Extraction Orchestrator](component-15-extraction-orchestrator.md) | Coordinates all 6 extraction phases; event ordering; LSP lifecycle | Complex | 7 |
| 16 | [Representation Manager](component-16-representation-manager.md) | Design session lifecycle; token enforcement; confidence propagation | Moderate | 8 |
| 17 | [Delta Projector](component-17-delta-projector.md) | Projects uncommitted event buffer to structured TOML coding artifact | Moderate | 8 |
| 18 | [Walkthrough Agent](component-18-walkthrough-agent.md) | Claude SDK agent; traversal stack; design mode with affirmation gate | Complex | 9 |
| 19 | [Temper Data Layer](component-19-temper-data-layer.md) | Forked Temper; IOA spec management; L0–L3 validation; oracle | Moderate | 1 |
| 20 | [DD Trace Enrichment](component-20-dd-trace-enrichment.md) | Optional Datadog APM enrichment pass; confidence upgrades; implicit states | Moderate | 9 |

## Complexity Summary

- **Simple** (5): 01, 03, 04, 08, 14
- **Moderate** (10): 05, 06, 07, 11, 12, 13, 16, 17, 19, 20
- **Complex** (5): 02, 09, 10, 15, 18

## Root Components (no internal dependencies)

- Component 01 (Event Log)
- Component 08 (Tree-sitter Query Engine)
- Component 19 (Temper Data Layer)

## Leaf Consumers (nothing depends on them)

- Component 18 (Walkthrough Agent) — user-facing
- Component 20 (DD Trace Enrichment) — optional enrichment
