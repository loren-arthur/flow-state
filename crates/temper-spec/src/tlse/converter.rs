//! TLSE to IOA converter.
//!
//! Converts a [`TlseSystem`] into a vector of [`Automaton`] specs that can be
//! verified by Temper's verification cascade.

use thiserror::Error;

use crate::automaton::{Action, Automaton, AutomatonMeta, Effect, Guard, Invariant, Liveness, StateVar};

use super::types::*;

/// Errors that can occur during TLSE conversion.
#[derive(Debug, Error)]
pub enum TlseConversionError {
    #[error("Service not found: {0}")]
    ServiceNotFound(String),
    #[error("Invalid knob configuration for {service}.{metric}")]
    InvalidKnob { service: String, metric: String },
}

/// Convert a TLSE system spec to IOA automaton specs.
///
/// Returns one `Automaton` per service in the system.
pub fn tlse_to_ioa(system: &TlseSystem) -> Result<Vec<Automaton>, TlseConversionError> {
    let physics = CircaPhysics::default();

    system
        .services
        .iter()
        .map(|service| convert_service(service, system, &physics))
        .collect()
}

fn convert_service(
    service: &TlseService,
    system: &TlseSystem,
    physics: &CircaPhysics,
) -> Result<Automaton, TlseConversionError> {
    let name = pascal_case(&service.name);

    // All TLSE services have the same status states
    let states = vec![
        "Healthy".to_string(),
        "Degraded".to_string(),
        "Overloaded".to_string(),
        "Down".to_string(),
    ];

    // State variables for TLSE metrics
    let state_vars = build_state_vars(service);

    // Actions: status transitions + knob injections + operations
    let mut actions = Vec::new();

    // Status transition actions (CIRCA physics)
    actions.extend(build_status_transitions(physics));

    // Knob injection actions
    actions.extend(build_knob_actions(service));

    // Operation actions (external load triggers)
    actions.extend(build_operation_actions(service));

    // Dependency propagation actions (for services that are called)
    if is_called_by_others(service, system) {
        actions.extend(build_propagation_actions());
    }

    // Invariants (CIRCA physics constraints)
    let invariants = build_invariants(physics);

    // Liveness (services should recover)
    let liveness = build_liveness();

    Ok(Automaton {
        automaton: AutomatonMeta {
            name,
            states,
            initial: "Healthy".to_string(),
        },
        state: state_vars,
        actions,
        invariants,
        liveness,
        integrations: vec![],
        webhooks: vec![],
        context_entities: vec![],
        agent_triggers: vec![],
    })
}

fn pascal_case(s: &str) -> String {
    s.split(['_', '-'])
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().chain(chars).collect(),
            }
        })
        .collect()
}

fn build_state_vars(_service: &TlseService) -> Vec<StateVar> {
    vec![
        // Traffic counter (requests per second * 100 for integer math)
        StateVar {
            name: "traffic".to_string(),
            var_type: "counter".to_string(),
            initial: "0".to_string(),
        },
        // Saturation counter (0-100 as percentage)
        StateVar {
            name: "saturation".to_string(),
            var_type: "counter".to_string(),
            initial: "0".to_string(),
        },
        // Latency counter (milliseconds)
        StateVar {
            name: "latency_ms".to_string(),
            var_type: "counter".to_string(),
            initial: "10".to_string(), // Default base latency
        },
        // Base latency (constant, set from service config if available)
        StateVar {
            name: "base_latency_ms".to_string(),
            var_type: "counter".to_string(),
            initial: "10".to_string(),
        },
        // Error rate counter (0-100 as percentage)
        StateVar {
            name: "error_rate".to_string(),
            var_type: "counter".to_string(),
            initial: "0".to_string(),
        },
        // Latency injection flag
        StateVar {
            name: "latency_injected".to_string(),
            var_type: "bool".to_string(),
            initial: "false".to_string(),
        },
        // Saturation injection flag
        StateVar {
            name: "saturation_injected".to_string(),
            var_type: "bool".to_string(),
            initial: "false".to_string(),
        },
        // Dependency degraded flag (set when a called service is degraded)
        StateVar {
            name: "dependency_degraded".to_string(),
            var_type: "bool".to_string(),
            initial: "false".to_string(),
        },
    ]
}

fn build_status_transitions(physics: &CircaPhysics) -> Vec<Action> {
    let degraded_threshold = (physics.saturation_degraded_threshold * 100.0) as usize;
    let overloaded_threshold = (physics.saturation_overloaded_threshold * 100.0) as usize;

    vec![
        // Healthy → Degraded: when saturation crosses threshold OR latency injected OR dependency degraded
        Action {
            name: "BecomeDegraded".to_string(),
            kind: "internal".to_string(),
            from: vec!["Healthy".to_string()],
            to: Some("Degraded".to_string()),
            guard: vec![],  // Complex guard expressed in hint
            effect: vec![],
            params: vec![],
            hint: Some(format!(
                "Transition when saturation >= {}% OR latency_injected OR dependency_degraded",
                degraded_threshold
            )),
        },
        // Degraded → Healthy: when conditions normalize
        Action {
            name: "BecomeHealthy".to_string(),
            kind: "internal".to_string(),
            from: vec!["Degraded".to_string()],
            to: Some("Healthy".to_string()),
            guard: vec![
                Guard::MaxCount {
                    var: "saturation".to_string(),
                    max: degraded_threshold,
                },
            ],
            effect: vec![],
            params: vec![],
            hint: Some(format!(
                "Recover when saturation < {}% AND no injections AND no degraded dependencies",
                degraded_threshold
            )),
        },
        // Degraded → Overloaded: when saturation crosses high threshold
        Action {
            name: "BecomeOverloaded".to_string(),
            kind: "internal".to_string(),
            from: vec!["Degraded".to_string()],
            to: Some("Overloaded".to_string()),
            guard: vec![Guard::MinCount {
                var: "saturation".to_string(),
                min: overloaded_threshold,
            }],
            effect: vec![],
            params: vec![],
            hint: Some(format!(
                "Transition when saturation >= {}%",
                overloaded_threshold
            )),
        },
        // Overloaded → Degraded: when saturation drops below high threshold
        Action {
            name: "RecoverFromOverloaded".to_string(),
            kind: "internal".to_string(),
            from: vec!["Overloaded".to_string()],
            to: Some("Degraded".to_string()),
            guard: vec![Guard::MaxCount {
                var: "saturation".to_string(),
                max: overloaded_threshold,
            }],
            effect: vec![],
            params: vec![],
            hint: Some(format!(
                "Recover when saturation < {}%",
                overloaded_threshold
            )),
        },
        // Overloaded → Down: when errors exceed threshold
        Action {
            name: "GoDown".to_string(),
            kind: "internal".to_string(),
            from: vec!["Overloaded".to_string()],
            to: Some("Down".to_string()),
            guard: vec![Guard::MinCount {
                var: "error_rate".to_string(),
                min: 50, // 50% error rate
            }],
            effect: vec![],
            params: vec![],
            hint: Some("Transition when error_rate >= 50%".to_string()),
        },
        // Down → Overloaded: when errors drop
        Action {
            name: "RecoverFromDown".to_string(),
            kind: "internal".to_string(),
            from: vec!["Down".to_string()],
            to: Some("Overloaded".to_string()),
            guard: vec![Guard::MaxCount {
                var: "error_rate".to_string(),
                max: 50,
            }],
            effect: vec![],
            params: vec![],
            hint: Some("Recover when error_rate < 50%".to_string()),
        },
    ]
}

fn build_knob_actions(service: &TlseService) -> Vec<Action> {
    let mut actions = Vec::new();

    // Latency knob
    if let Some(ref knob) = service.tlse.latency.knob {
        actions.push(Action {
            name: "InjectLatency".to_string(),
            kind: "input".to_string(),
            from: vec![
                "Healthy".to_string(),
                "Degraded".to_string(),
                "Overloaded".to_string(),
            ],
            to: Some("Degraded".to_string()),
            guard: vec![],
            effect: vec![Effect::SetBool {
                var: "latency_injected".to_string(),
                value: true,
            }],
            params: vec!["delay_ms".to_string()],
            hint: Some(format!(
                "Inject latency via {} method",
                knob.method
            )),
        });

        actions.push(Action {
            name: "ClearLatencyInjection".to_string(),
            kind: "input".to_string(),
            from: vec!["Degraded".to_string(), "Overloaded".to_string()],
            to: None, // Self-loop
            guard: vec![Guard::IsTrue {
                var: "latency_injected".to_string(),
            }],
            effect: vec![Effect::SetBool {
                var: "latency_injected".to_string(),
                value: false,
            }],
            params: vec![],
            hint: Some("Remove latency injection".to_string()),
        });
    }

    // Saturation knob
    if let Some(ref knob) = service.tlse.saturation.knob {
        actions.push(Action {
            name: "InjectSaturation".to_string(),
            kind: "input".to_string(),
            from: vec![
                "Healthy".to_string(),
                "Degraded".to_string(),
                "Overloaded".to_string(),
            ],
            to: None, // Depends on the saturation value
            guard: vec![],
            effect: vec![Effect::SetBool {
                var: "saturation_injected".to_string(),
                value: true,
            }],
            params: vec!["target_percent".to_string()],
            hint: Some(format!(
                "Inject saturation via {} method",
                knob.method
            )),
        });

        actions.push(Action {
            name: "ClearSaturationInjection".to_string(),
            kind: "input".to_string(),
            from: vec!["Degraded".to_string(), "Overloaded".to_string()],
            to: None,
            guard: vec![Guard::IsTrue {
                var: "saturation_injected".to_string(),
            }],
            effect: vec![Effect::SetBool {
                var: "saturation_injected".to_string(),
                value: false,
            }],
            params: vec![],
            hint: Some("Remove saturation injection".to_string()),
        });
    }

    actions
}

fn build_operation_actions(service: &TlseService) -> Vec<Action> {
    service
        .operations
        .iter()
        .filter_map(|op| {
            match &op.trigger {
                TlseTrigger::ExternalLoad { path, method, .. } => {
                    Some(Action {
                        name: pascal_case(&op.name),
                        kind: "input".to_string(),
                        from: vec![
                            "Healthy".to_string(),
                            "Degraded".to_string(),
                            "Overloaded".to_string(),
                        ],
                        to: None, // Self-loop, doesn't change status
                        guard: vec![],
                        effect: vec![Effect::Increment {
                            var: "traffic".to_string(),
                        }],
                        params: vec![],
                        hint: Some(format!(
                            "{} {} - increments traffic counter",
                            method, path
                        )),
                    })
                }
                TlseTrigger::Upstream { .. } => {
                    // Upstream operations are internal, triggered by callers
                    Some(Action {
                        name: pascal_case(&op.name),
                        kind: "internal".to_string(),
                        from: vec![
                            "Healthy".to_string(),
                            "Degraded".to_string(),
                            "Overloaded".to_string(),
                        ],
                        to: None,
                        guard: vec![],
                        effect: vec![Effect::Increment {
                            var: "traffic".to_string(),
                        }],
                        params: vec![],
                        hint: Some(format!(
                            "Internal operation triggered by upstream - {}",
                            op.trace.join(", ")
                        )),
                    })
                }
            }
        })
        .collect()
}

fn build_propagation_actions() -> Vec<Action> {
    vec![
        // Receive latency propagation from caller
        Action {
            name: "ReceiveUpstreamLoad".to_string(),
            kind: "input".to_string(),
            from: vec![
                "Healthy".to_string(),
                "Degraded".to_string(),
                "Overloaded".to_string(),
            ],
            to: None,
            guard: vec![],
            effect: vec![Effect::Increment {
                var: "traffic".to_string(),
            }],
            params: vec!["load_factor".to_string()],
            hint: Some("Receive traffic from upstream caller".to_string()),
        },
        // Propagate degraded status to callers
        Action {
            name: "NotifyCallersDegraded".to_string(),
            kind: "output".to_string(),
            from: vec!["Degraded".to_string(), "Overloaded".to_string(), "Down".to_string()],
            to: None,
            guard: vec![],
            effect: vec![Effect::Emit {
                event: "DependencyDegraded".to_string(),
            }],
            params: vec![],
            hint: Some("Emit event to notify callers of degraded status".to_string()),
        },
        // Propagate recovery to callers
        Action {
            name: "NotifyCallersHealthy".to_string(),
            kind: "output".to_string(),
            from: vec!["Healthy".to_string()],
            to: None,
            guard: vec![],
            effect: vec![Effect::Emit {
                event: "DependencyHealthy".to_string(),
            }],
            params: vec![],
            hint: Some("Emit event to notify callers of recovery".to_string()),
        },
    ]
}

fn is_called_by_others(service: &TlseService, system: &TlseSystem) -> bool {
    system
        .services
        .iter()
        .any(|s| s.calls.contains(&service.name))
}

fn build_invariants(physics: &CircaPhysics) -> Vec<Invariant> {
    let degraded_threshold = (physics.saturation_degraded_threshold * 100.0) as usize;
    let overloaded_threshold = (physics.saturation_overloaded_threshold * 100.0) as usize;

    vec![
        // Healthy means low saturation and no injections
        Invariant {
            name: "HealthyMeansLowSaturation".to_string(),
            when: vec!["Healthy".to_string()],
            assert: format!("saturation < {}", degraded_threshold),
        },
        // Overloaded means high saturation
        Invariant {
            name: "OverloadedMeansHighSaturation".to_string(),
            when: vec!["Overloaded".to_string()],
            assert: format!("saturation >= {}", overloaded_threshold),
        },
        // Down means very high error rate
        Invariant {
            name: "DownMeansHighErrors".to_string(),
            when: vec!["Down".to_string()],
            assert: "error_rate >= 50".to_string(),
        },
    ]
}

fn build_liveness() -> Vec<Liveness> {
    vec![
        // Services should eventually recover from Degraded
        Liveness {
            name: "EventuallyHealthy".to_string(),
            from: vec!["Degraded".to_string()],
            reaches: vec!["Healthy".to_string()],
            has_actions: None,
        },
        // Overloaded should either recover or go down
        Liveness {
            name: "OverloadedResolves".to_string(),
            from: vec!["Overloaded".to_string()],
            reaches: vec!["Degraded".to_string(), "Down".to_string()],
            has_actions: None,
        },
        // Down should eventually recover
        Liveness {
            name: "EventuallyRecovers".to_string(),
            from: vec!["Down".to_string()],
            reaches: vec!["Overloaded".to_string()],
            has_actions: None,
        },
    ]
}

/// Serialize an Automaton to TOML string.
pub fn automaton_to_toml(automaton: &Automaton) -> Result<String, toml::ser::Error> {
    toml::to_string_pretty(automaton)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tlse::parse_tlse_xml;

    fn load_minimal_api_xml() -> String {
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let path = std::path::Path::new(&manifest)
            .join("../../../../../gensim/experimental/v2/test-apps/minimal-api/spec.xml");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("gensim fixture not found at {}", path.display()))
    }

    #[test]
    #[ignore = "requires gensim repo fixture"]
    fn test_convert_minimal_api() {
        let xml = load_minimal_api_xml();
        let system = parse_tlse_xml(&xml).expect("should parse");
        let automata = tlse_to_ioa(&system).expect("should convert");

        assert_eq!(automata.len(), 2);

        // Check Api automaton
        let api = automata.iter().find(|a| a.automaton.name == "Api").unwrap();
        assert_eq!(api.automaton.states, vec!["Healthy", "Degraded", "Overloaded", "Down"]);
        assert_eq!(api.automaton.initial, "Healthy");

        // Should have state variables
        assert!(api.state.iter().any(|v| v.name == "traffic"));
        assert!(api.state.iter().any(|v| v.name == "saturation"));
        assert!(api.state.iter().any(|v| v.name == "latency_ms"));

        // Should have status transition actions
        assert!(api.actions.iter().any(|a| a.name == "BecomeDegraded"));
        assert!(api.actions.iter().any(|a| a.name == "BecomeHealthy"));
        assert!(api.actions.iter().any(|a| a.name == "BecomeOverloaded"));

        // Should have operation actions
        assert!(api.actions.iter().any(|a| a.name == "ListItems"));
        assert!(api.actions.iter().any(|a| a.name == "CreateItem"));

        // Should have saturation knob (stress_ng)
        assert!(api.actions.iter().any(|a| a.name == "InjectSaturation"));

        // Should have invariants
        assert!(api.invariants.iter().any(|i| i.name == "HealthyMeansLowSaturation"));

        // Check Postgres automaton
        let postgres = automata.iter().find(|a| a.automaton.name == "Postgres").unwrap();

        // Should have latency knob (tc_netem)
        assert!(postgres.actions.iter().any(|a| a.name == "InjectLatency"));

        // Should have propagation actions (postgres is called by api)
        assert!(postgres.actions.iter().any(|a| a.name == "ReceiveUpstreamLoad"));
    }

    #[test]
    #[ignore = "requires gensim repo fixture"]
    fn test_automaton_to_toml() {
        let xml = load_minimal_api_xml();
        let system = parse_tlse_xml(&xml).expect("should parse");
        let automata = tlse_to_ioa(&system).expect("should convert");

        let api = automata.iter().find(|a| a.automaton.name == "Api").unwrap();
        let toml_str = automaton_to_toml(api).expect("should serialize");

        // Should contain key sections
        assert!(toml_str.contains("[automaton]"));
        assert!(toml_str.contains("name = \"Api\""));
        assert!(toml_str.contains("[[state]]"));
        assert!(toml_str.contains("[[action]]"));
        assert!(toml_str.contains("[[invariant]]"));
    }

    #[test]
    fn test_pascal_case() {
        assert_eq!(pascal_case("list_items"), "ListItems");
        assert_eq!(pascal_case("api"), "Api");
        assert_eq!(pascal_case("http-server"), "HttpServer");
        assert_eq!(pascal_case("create_item"), "CreateItem");
    }
}
