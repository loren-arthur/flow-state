# TLSE Integration Summary - 2025-03-06

## Overview

This session implemented TLSE (Traffic-Latency-Saturation-Errors) system spec parsing and conversion to Temper IOA specs. The key insight was that instead of building a standalone physics simulator, TLSE specs should be converted to IOA automata that can be verified through Temper's existing verification cascade.

**Key Decision**: Converted from a standalone `temper-tlse` simulation crate to an integrated `tlse` module within `temper-spec` that generates verifiable IOA specs.

## New Features

### TLSE Module in `temper-spec`

Added a new `tlse/` module (~1,754 lines) with three components:

- **`types.rs` (264 lines)**: Complete type system for gensim SystemSpec XML format
  - `TlseSystem`, `TlseService`, `TlseMetrics`, `TlseMetricBinding`
  - `TlseOperation`, `TlseTrigger` (ExternalLoad vs Upstream)
  - `TlseBehavior`, `TlseIncident`, `TlseInjection`
  - `CircaPhysics` with default thresholds (70% degraded, 95% overloaded)

- **`parser.rs` (872 lines)**: XML parser using `quick-xml`
  - `parse_tlse_xml()` - parses gensim SystemSpec XML
  - Handles nested service definitions inside `<system>` element
  - Parses data models, TLSE metric bindings, knobs, operations, behavior/incidents

- **`converter.rs` (583 lines)**: IOA generator
  - `tlse_to_ioa()` - converts `TlseSystem` → `Vec<Automaton>`
  - `automaton_to_toml()` - serializes to TOML string
  - Generates status transitions based on CIRCA physics
  - Creates knob injection actions from TLSE metric knobs
  - Adds propagation actions for called services

### CIRCA Physics Model

The converter encodes CIRCA (Causal Inference for Root Cause Analysis) physics as IOA guards and invariants:

| CIRCA Rule | IOA Translation |
|------------|-----------------|
| Traffic → Saturation | State variable tracking `saturation = traffic / max_rps` |
| Saturation > 70% → Degraded | Guard on `BecomeDegraded` action |
| Saturation > 95% → Overloaded | Guard on `BecomeOverloaded` action |
| Error rate > 50% → Down | Guard on `GoDown` action |
| Latency propagation | `ReceiveUpstreamLoad` action for called services |

### Generated IOA Structure

For each TLSE service, generates an Automaton with:
- **States**: `[Healthy, Degraded, Overloaded, Down]`
- **State variables**: `traffic`, `saturation`, `latency_ms`, `error_rate`, injection flags
- **Actions**:
  - Status transitions (`BecomeDegraded`, `BecomeHealthy`, `BecomeOverloaded`, etc.)
  - Knob injections (`InjectLatency`, `InjectSaturation`) based on metric knobs
  - Operation actions from HTTP endpoints
  - Propagation actions for dependency chain modeling
- **Invariants**: CIRCA physics constraints
- **Liveness**: Recovery properties (e.g., `EventuallyHealthy`)

## Improvements & Enhancements

### Architecture Change

**Before**: Started building `temper-tlse` as a standalone crate with its own physics simulation engine - essentially recreating what Temper already does but for TLSE specifically.

**After**: Integrated into `temper-spec` as a parser/converter that outputs IOA specs. This means:
- TLSE physics rules become verifiable through Stateright model checking
- No duplicate simulation logic
- Leverages existing Temper verification cascade (L0-L3)
- IOA specs can be deployed as entity actors

### Deleted Components

- Removed `temper-tlse` crate (was ~2,000 lines of standalone simulator code)
- Removed `test-fixtures/tlse/` directory (now uses gensim specs directly)

## Technical Details

### XML Parsing Challenges

**Challenge**: Field elements with nested `<generator>` children vs empty field elements caused state corruption.

**Solution**: Separated handling of `Event::Empty` vs `Event::Start` for field elements. Empty elements (`<field ... />`) have no children, while start elements (`<field>...<generator>...</field>`) need child parsing.

**Challenge**: Metric bindings have optional nested `<knob>` elements.

**Solution**: Created separate functions `parse_metric_binding_attrs()` for empty elements and `parse_metric_binding_with_children()` for elements with potential knob children.

### Conversion Architecture

```
SystemSpec XML (gensim format)
      ↓ parse_tlse_xml()
TlseSystem (services, operations, behavior)
      ↓ tlse_to_ioa()
Vec<Automaton> (one per service)
      ↓ to_state_machine() (existing temper-spec)
StateMachine (for verification)
```

### Test Coverage

- 4 dedicated TLSE tests passing
- Tests use gensim's actual `minimal-api/spec.xml` as fixture
- Integration with existing 45 `temper-spec` tests

## Key Learnings

### What Worked Well

1. **Reusing existing infrastructure**: Converting to IOA specs means all of Temper's verification (Stateright model checking, property tests, simulation) works automatically.

2. **CIRCA as guards/invariants**: The physics rules translate naturally to IOA guards (preconditions) and invariants (safety properties).

3. **Separate Empty vs Start element handling**: In XML parsing with `quick-xml`, treating `Event::Empty` and `Event::Start` as separate cases (not combined with `|`) prevents subtle bugs where speculative reads consume unintended events.

### Challenges Encountered

1. **Initial wrong approach**: Built a standalone simulator first, then realized it duplicated Temper's core functionality. Deleted ~2,000 lines and rebuilt as a converter.

2. **XML parser state corruption**: Speculative reads to check for optional child elements (like `<generator>`) would consume the next sibling element if the child didn't exist.

3. **Nested structure**: Services are inside `<system>`, not at top level - required adding `parse_system_contents()` to handle the nesting.

### What to Avoid

- Don't build standalone simulators for domain-specific physics when Temper's IOA model can express the same constraints as guards/invariants.
- Don't use combined pattern matching (`Event::Start | Event::Empty`) when the two cases require different handling logic.

## Future Considerations

### Immediate Next Steps

1. **CSDL generation**: Add CSDL generation alongside IOA to get full OData API
2. **End-to-end test**: Load generated specs into Temper server and verify deployment
3. **Incident simulation**: Use behavior/incident specs to drive test scenarios

### Known Limitations

1. **Counter-based state variables**: IOA uses integer counters, but TLSE metrics are often floating point. Currently using percentages * 100.
2. **Complex expressions**: Guards like "saturation >= 70 AND NOT latency_injected" need compound guard support.
3. **Propagation ordering**: Cross-service effects (callee latency → caller latency) need composition semantics.

### Enhancement Ideas

1. **Bidirectional sync**: Update TLSE spec when IOA is modified
2. **Metric binding validation**: Verify Datadog metric names exist
3. **Incident replay**: Generate test sequences from incident definitions
4. **Physics customization**: Allow overriding CIRCA thresholds per-service

## Files Changed

### New Files
- `crates/temper-spec/src/tlse/mod.rs` (35 lines)
- `crates/temper-spec/src/tlse/types.rs` (264 lines)
- `crates/temper-spec/src/tlse/parser.rs` (872 lines)
- `crates/temper-spec/src/tlse/converter.rs` (583 lines)
- `.claude/skills/tlse.md` (documentation)

### Modified Files
- `crates/temper-spec/src/lib.rs` (+6 lines - module export)

### Deleted Files
- `crates/temper-tlse/` (entire crate)
- `test-fixtures/tlse/` (now uses gensim directly)

## Usage

```rust
use temper_spec::{parse_tlse_xml, tlse_to_ioa, automaton_to_toml};

// Parse gensim SystemSpec XML
let xml = std::fs::read_to_string("spec.xml")?;
let system = parse_tlse_xml(&xml)?;

// Convert to IOA specs
let automata = tlse_to_ioa(&system)?;

// Serialize to TOML for Temper
for automaton in &automata {
    let toml = automaton_to_toml(automaton)?;
    std::fs::write(
        format!("specs/{}.ioa.toml", automaton.automaton.name.to_lowercase()),
        toml
    )?;
}
```

## Test Command

```bash
cargo test -p temper-spec tlse
```

Expected output: 4 tests passing (parser + converter tests using gensim's `minimal-api/spec.xml`).
