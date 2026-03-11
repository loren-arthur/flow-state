//! Probe registry store — normalized store of probe definitions.
//!
//! Event-sourced from the event log. Nodes reference probes by ID;
//! all probe mechanics live here. Pluggable by kind.
//! See docs/newton/components/component-03-probe-registry.md.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::event_log::Event;

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

/// Errors produced by the probe registry.
#[derive(Debug, thiserror::Error)]
pub enum ProbeRegistryError {
    /// Probe not found.
    #[error("probe not found: {0}")]
    ProbeNotFound(String),
}

// ---------------------------------------------------------------------------
// Validation result
// ---------------------------------------------------------------------------

/// Result of validating a probe spec against its kind schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationResult {
    /// Whether the spec is valid.
    pub valid: bool,
    /// Reason for invalidity (populated when valid=false).
    pub reason: Option<String>,
}

// ---------------------------------------------------------------------------
// Probe record
// ---------------------------------------------------------------------------

/// A probe definition in the registry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeRecord {
    /// Unique probe identifier.
    pub id: String,
    /// Probe kind (e.g. "DD_METRIC", "DD_SPAN").
    pub kind: String,
    /// Service this probe belongs to.
    pub service: String,
    /// Kind-specific specification.
    pub spec: serde_json::Value,
    /// Whether the probe spec is invalid.
    pub invalid: bool,
    /// Reason for invalidity.
    pub invalid_reason: Option<String>,
    /// Whether the probe has been removed.
    pub removed: bool,
}

// ---------------------------------------------------------------------------
// Kind registry
// ---------------------------------------------------------------------------

/// Type alias for a kind validator function.
pub type KindValidator = Box<dyn Fn(&serde_json::Value) -> ValidationResult + Send + Sync>;

/// Registry of probe kinds and their schema validators.
pub struct KindRegistry {
    /// Registered kinds: name → validator.
    validators: BTreeMap<String, KindValidator>,
}

impl Default for KindRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl KindRegistry {
    /// Create a new kind registry with DD_METRIC and DD_SPAN pre-registered.
    pub fn new() -> Self {
        let mut registry = Self {
            validators: BTreeMap::new(),
        };
        registry.register_kind("DD_METRIC", Box::new(validate_dd_metric));
        registry.register_kind("DD_SPAN", Box::new(validate_dd_span));
        registry
    }

    /// Register a probe kind with its validator.
    pub fn register_kind(&mut self, name: &str, validator: KindValidator) {
        debug_assert!(!name.is_empty(), "kind name must not be empty");
        self.validators.insert(name.to_string(), validator);
    }

    /// Validate a spec against its kind schema.
    pub fn validate(&self, kind: &str, spec: &serde_json::Value) -> ValidationResult {
        match self.validators.get(kind) {
            Some(validator) => validator(spec),
            None => ValidationResult {
                valid: false,
                reason: Some(format!("unknown kind: {kind}")),
            },
        }
    }

    /// List all known kind names.
    pub fn known_kinds(&self) -> Vec<&str> {
        self.validators.keys().map(|s| s.as_str()).collect()
    }
}

/// Validate a DD_METRIC spec.
fn validate_dd_metric(spec: &serde_json::Value) -> ValidationResult {
    let obj = match spec.as_object() {
        Some(o) => o,
        None => {
            return ValidationResult {
                valid: false,
                reason: Some("spec must be an object".to_string()),
            }
        }
    };
    let required = ["metric", "window", "condition"];
    for field in &required {
        if !obj.contains_key(*field) {
            return ValidationResult {
                valid: false,
                reason: Some(format!("missing required field: {field}")),
            };
        }
    }
    ValidationResult {
        valid: true,
        reason: None,
    }
}

/// Validate a DD_SPAN spec.
fn validate_dd_span(spec: &serde_json::Value) -> ValidationResult {
    let obj = match spec.as_object() {
        Some(o) => o,
        None => {
            return ValidationResult {
                valid: false,
                reason: Some("spec must be an object".to_string()),
            }
        }
    };
    let required = ["operation", "resource", "window"];
    for field in &required {
        if !obj.contains_key(*field) {
            return ValidationResult {
                valid: false,
                reason: Some(format!("missing required field: {field}")),
            };
        }
    }
    ValidationResult {
        valid: true,
        reason: None,
    }
}

// ---------------------------------------------------------------------------
// Probe registry
// ---------------------------------------------------------------------------

/// Normalized store of probe definitions. Event-sourced from the event log.
pub struct ProbeRegistry {
    /// All probes by ID.
    probes: BTreeMap<String, ProbeRecord>,
    /// Kind registry for validation.
    kind_registry: KindRegistry,
}

impl Default for ProbeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ProbeRegistry {
    /// Create a new probe registry with default kind validators.
    pub fn new() -> Self {
        Self {
            probes: BTreeMap::new(),
            kind_registry: KindRegistry::new(),
        }
    }

    /// Apply an event to update the registry.
    pub fn apply_event(&mut self, event: &Event) {
        match event {
            Event::ProbeRegistryUpdated {
                probe_id,
                kind,
                service,
                spec,
            } => {
                let validation = self.kind_registry.validate(kind, spec);
                let probe = ProbeRecord {
                    id: probe_id.clone(),
                    kind: kind.clone(),
                    service: service.clone(),
                    spec: spec.clone(),
                    invalid: !validation.valid,
                    invalid_reason: validation.reason,
                    removed: false,
                };
                self.probes.insert(probe_id.clone(), probe);
            }
            Event::ProbeRegistryRemoved { probe_id } => {
                if let Some(probe) = self.probes.get_mut(probe_id) {
                    probe.removed = true;
                }
            }
            _ => {}
        }
    }

    /// Get a probe by ID. Returns None if not found or removed.
    pub fn get_probe(&self, probe_id: &str) -> Option<&ProbeRecord> {
        self.probes.get(probe_id).filter(|p| !p.removed)
    }

    /// List probes by service name.
    pub fn list_probes_by_service(&self, service: &str) -> Vec<&ProbeRecord> {
        self.probes
            .values()
            .filter(|p| !p.removed && p.service == service)
            .collect()
    }

    /// Validate a binding to a probe. Returns whether the probe is valid
    /// and a reason if not.
    pub fn validate_binding(&self, probe_id: &str) -> ValidationResult {
        match self.get_probe(probe_id) {
            None => ValidationResult {
                valid: false,
                reason: Some(format!("probe not found: {probe_id}")),
            },
            Some(probe) if probe.invalid => ValidationResult {
                valid: false,
                reason: probe.invalid_reason.clone(),
            },
            Some(_) => ValidationResult {
                valid: true,
                reason: None,
            },
        }
    }

    /// Register a new probe kind. Re-validates all pending probes of that kind.
    pub fn register_kind(&mut self, name: &str, validator: KindValidator) {
        self.kind_registry.register_kind(name, validator);
        // Re-validate all probes of this kind
        let ids_to_revalidate: Vec<String> = self
            .probes
            .values()
            .filter(|p| !p.removed && p.kind == name)
            .map(|p| p.id.clone())
            .collect();
        for id in ids_to_revalidate {
            if let Some(probe) = self.probes.get_mut(&id) {
                let result = self.kind_registry.validate(&probe.kind, &probe.spec);
                probe.invalid = !result.valid;
                probe.invalid_reason = result.reason;
            }
        }
    }

    /// List all known probe kinds.
    pub fn known_kinds(&self) -> Vec<&str> {
        self.kind_registry.known_kinds()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn dd_metric_event(id: &str, service: &str) -> Event {
        Event::ProbeRegistryUpdated {
            probe_id: id.to_string(),
            kind: "DD_METRIC".to_string(),
            service: service.to_string(),
            spec: serde_json::json!({
                "metric": "payments.count",
                "filters": {},
                "window": "5m",
                "condition": "sum > 0"
            }),
        }
    }

    // Validation 1: Valid DD_METRIC probe
    #[test]
    fn test_valid_dd_metric_probe() {
        let mut registry = ProbeRegistry::new();
        registry.apply_event(&dd_metric_event("p1", "payment-service"));

        let probe = registry.get_probe("p1").expect("probe must exist");
        assert_eq!(probe.spec["metric"], "payments.count");
        assert!(!probe.invalid);

        let binding = registry.validate_binding("p1");
        assert!(binding.valid);
        assert!(binding.reason.is_none());
    }

    // Validation 2: Invalid probe schema
    #[test]
    fn test_invalid_probe_schema() {
        let mut registry = ProbeRegistry::new();
        registry.apply_event(&Event::ProbeRegistryUpdated {
            probe_id: "p2".to_string(),
            kind: "DD_METRIC".to_string(),
            service: "payment-service".to_string(),
            spec: serde_json::json!({}),
        });

        let probe = registry.get_probe("p2").expect("probe must exist");
        assert!(probe.invalid);

        let binding = registry.validate_binding("p2");
        assert!(!binding.valid);
        assert!(binding.reason.is_some());
    }

    // Validation 3: Unknown kind
    #[test]
    fn test_unknown_kind() {
        let mut registry = ProbeRegistry::new();
        registry.apply_event(&Event::ProbeRegistryUpdated {
            probe_id: "p3".to_string(),
            kind: "MY_CUSTOM_PROBE".to_string(),
            service: "custom-service".to_string(),
            spec: serde_json::json!({"custom_field": "value"}),
        });

        let probe = registry.get_probe("p3").expect("probe must exist");
        assert!(probe.invalid);
        assert!(
            probe
                .invalid_reason
                .as_ref()
                .expect("reason")
                .contains("unknown kind")
        );

        let binding = registry.validate_binding("p3");
        assert!(!binding.valid);
    }

    // Validation 4: Dynamic kind registration
    #[test]
    fn test_dynamic_kind_registration() {
        let mut registry = ProbeRegistry::new();
        // Add probe with unknown kind
        registry.apply_event(&Event::ProbeRegistryUpdated {
            probe_id: "p3".to_string(),
            kind: "MY_CUSTOM_PROBE".to_string(),
            service: "custom-service".to_string(),
            spec: serde_json::json!({"custom_field": "value"}),
        });
        assert!(registry.get_probe("p3").expect("p3").invalid);

        // Register the kind — re-validation should run
        registry.register_kind(
            "MY_CUSTOM_PROBE",
            Box::new(|_spec| ValidationResult {
                valid: true,
                reason: None,
            }),
        );

        let probe = registry.get_probe("p3").expect("p3");
        assert!(!probe.invalid, "probe should be valid after kind registration");

        let binding = registry.validate_binding("p3");
        assert!(binding.valid);
    }

    // Validation 5: Removal and dangling
    #[test]
    fn test_removal_and_dangling() {
        let mut registry = ProbeRegistry::new();
        registry.apply_event(&dd_metric_event("p1", "payment-service"));
        assert!(registry.get_probe("p1").is_some());

        registry.apply_event(&Event::ProbeRegistryRemoved {
            probe_id: "p1".to_string(),
        });

        // get_probe returns None for removed probes
        assert!(registry.get_probe("p1").is_none());

        // Binding validation reports not found
        let binding = registry.validate_binding("p1");
        assert!(!binding.valid);
        assert!(binding.reason.expect("reason").contains("probe not found"));
    }

    #[test]
    fn test_list_probes_by_service() {
        let mut registry = ProbeRegistry::new();
        registry.apply_event(&dd_metric_event("p1", "payment-service"));
        registry.apply_event(&dd_metric_event("p2", "payment-service"));
        registry.apply_event(&dd_metric_event("p3", "order-service"));

        let payment_probes = registry.list_probes_by_service("payment-service");
        assert_eq!(payment_probes.len(), 2);

        let order_probes = registry.list_probes_by_service("order-service");
        assert_eq!(order_probes.len(), 1);
    }

    #[test]
    fn test_known_kinds() {
        let registry = ProbeRegistry::new();
        let kinds = registry.known_kinds();
        assert!(kinds.contains(&"DD_METRIC"));
        assert!(kinds.contains(&"DD_SPAN"));
    }

    #[test]
    fn test_dd_span_validation() {
        let mut registry = ProbeRegistry::new();
        registry.apply_event(&Event::ProbeRegistryUpdated {
            probe_id: "s1".to_string(),
            kind: "DD_SPAN".to_string(),
            service: "payment-service".to_string(),
            spec: serde_json::json!({
                "operation": "payment.authorize",
                "resource": "PaymentAuthorizer.handle_authorize",
                "required_tags": {"env": "prod"},
                "window": "5m"
            }),
        });

        let probe = registry.get_probe("s1").expect("probe");
        assert!(!probe.invalid);
    }
}
