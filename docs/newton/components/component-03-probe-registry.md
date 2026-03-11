# Component 03: Probe Registry Store

## Component Overview

Normalized store of probe definitions, event-sourced from the event log. Nodes reference probes by ID; all probe mechanics live here, not on the node. Pluggable by kind — adding a new probe kind requires only a name and a schema validator.

## Dependencies

- **Internal**: Component 01 (Event Log) — subscribes to `ProbeRegistryUpdated` and `ProbeRegistryRemoved` events

## Implementation Scope

### Probe Record Schema

```
ProbeRecord {
  id:      string              // e.g. "p_001"
  kind:    string              // "DD_METRIC" | "DD_SPAN" | ...
  service: string
  spec:    object              // kind-specific fields (see below)
}
```

### Initial Probe Kinds

**DD_METRIC:**
```
{
  metric:    string            // e.g. "payments.authorize.success.count"
  filters:   { string: string }
  window:    string            // e.g. "5m"
  condition: string            // e.g. "sum > 0"
}
```

**DD_SPAN:**
```
{
  operation:     string        // e.g. "payment.authorize"
  resource:      string        // e.g. "PaymentAuthorizer.handle_authorize"
  required_tags: { string: string }
  window:        string
}
```

### Kind Registry

The probe kind registry maps kind names to schema validators:

```
KindRegistry {
  register_kind(name: string, validator: (spec: object) → ValidationResult)
  validate(kind: string, spec: object) → ValidationResult
  known_kinds() → string[]
}

ValidationResult {
  valid:  bool
  reason: string | null    // populated when valid=false
}
```

Initial registration at startup: `DD_METRIC` and `DD_SPAN` with their respective validators.

Unknown kinds: if `kind` not in registry, validation returns `{valid: false, reason: "unknown kind: <kind>"}`. Probe is stored with `pending` binding state on the node.

### Event Processing

- `ProbeRegistryUpdated { probe_id, kind, service, spec }` → validate spec against kind schema; store probe. If validation fails, store probe with `invalid: true` and `invalid_reason`.
- `ProbeRegistryRemoved { probe_id }` → mark probe as removed. Existing node bindings referencing this probe_id are flagged as dangling.

### Binding Validation

When `NodeProbeBindingSet` is processed (in Property Graph Store), it calls `ProbeRegistry.validate_binding(probe_id)`:
- If probe exists and is valid → binding `state = "active"`
- If probe exists but invalid → binding `state = "pending"`, `reason = probe.invalid_reason`
- If probe does not exist → binding `state = "pending"`, `reason = "probe not found: <probe_id>"`

### Adding New Probe Kinds

Registering a new kind does not require code changes to the registry — it's a runtime call to `register_kind`. When a kind is registered after probes of that kind were stored (they were previously `pending`), a re-validation pass runs over all pending bindings for that kind.

## Validation Requirements

**MUST execute these exact validation steps:**

1. **Valid DD_METRIC probe**: Emit `ProbeRegistryUpdated{id="p1", kind="DD_METRIC", service="payment-service", spec={metric="payments.count", filters={}, window="5m", condition="sum > 0"}}`. `get_probe("p1").spec.metric == "payments.count"`. `validate_binding("p1")` returns `{valid: true, reason: null}`. NOTE: the binding state on a specific node (property graph) is tested in component-02, not here — this test only validates the registry's own response.

2. **Invalid probe schema**: Emit `ProbeRegistryUpdated{id="p2", kind="DD_METRIC", spec={}}` (missing required fields). `get_probe("p2").invalid == true`. Node binding for p2 has `state="pending"` with reason populated.

3. **Unknown kind**: Emit `ProbeRegistryUpdated{id="p3", kind="MY_CUSTOM_PROBE", spec={...}}`. `get_probe("p3").invalid_reason` contains "unknown kind". Binding state = "pending".

4. **Dynamic kind registration**: After step 3, call `register_kind("MY_CUSTOM_PROBE", validator)` with a validator that approves the spec. Re-validation runs. Node binding for p3 transitions to `state="active"`.

5. **Removal and dangling**: Create node with binding to p1. Emit `ProbeRegistryRemoved{probe_id="p1"}`. Node's binding for p1 is flagged as dangling. `get_probe("p1")` returns null (or removed status).

## Integration Points

**Exposes:**
```
ProbeRegistry.get_probe(probe_id: string) → ProbeRecord | null
ProbeRegistry.list_probes_by_service(service: string) → ProbeRecord[]
ProbeRegistry.validate_binding(probe_id: string) → { valid: bool, reason?: string }
ProbeRegistry.register_kind(name: string, validator: Validator) → void
ProbeRegistry.known_kinds() → string[]
ProbeRegistry.apply_event(event: Event) → void
```

**Consumed by:**
- Component 02 (Property Graph Store) — validates probe bindings
- Component 06 (Graph MCP Server) — surfaces probe details
- Component 15 (Extraction Pipeline Orchestrator) — registers probe kinds
