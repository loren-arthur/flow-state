//! Confidence Scorer — computes confidence scores for nodes after grounding and spec validation.
//!
//! Enforces the no-silent-failures constraint: probe bindings that cannot be validated
//! are marked `pending` with reasons before confidence is finalized.
//!
//! See docs/newton/components/component-14-confidence-scorer.md

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use temper_graph::Event;

// ---------------------------------------------------------------------------
// Input types
// ---------------------------------------------------------------------------

/// Grounding status for a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroundingStatus {
    /// Fully confirmed by LSP + structural analysis.
    Confirmed,
    /// Partially confirmed — some checks passed, some did not.
    PartiallyConfirmed,
    /// Contradicted by evidence — gap node.
    Contradicted,
    /// External dependency stub (unresolvable).
    ExternalStub,
}

/// A single grounding check result.
#[derive(Debug, Clone)]
pub struct GroundingCheck {
    /// Whether this check was performed via tree-sitter fallback (no LSP).
    pub via_fallback: bool,
    /// Whether the check passed.
    pub passed: bool,
}

/// Grounding report for a single node.
#[derive(Debug, Clone)]
pub struct NodeGroundingReport {
    /// The node ID.
    pub node_id: String,
    /// Overall grounding status.
    pub status: GroundingStatus,
    /// Individual checks.
    pub checks: Vec<GroundingCheck>,
    /// Contradiction description (only for `Contradicted` status).
    pub contradiction: Option<String>,
}

/// Aggregate grounding report (all nodes).
#[derive(Debug, Clone, Default)]
pub struct GroundingReport {
    /// Per-node reports.
    pub nodes: Vec<NodeGroundingReport>,
}

/// Spec generation result for a single entity.
#[derive(Debug, Clone)]
pub struct SpecResult {
    /// Entity name.
    pub entity_name: String,
    /// Spec file path.
    pub spec_file: String,
    /// Whether Temper L3 passed.
    pub l3_passed: bool,
    /// Failure reason, if any.
    pub failure_reason: Option<String>,
    /// Number of revision attempts.
    pub revision_count: u32,
}

/// Aggregate spec generation results.
#[derive(Debug, Clone, Default)]
pub struct SpecGenerationResult {
    /// Per-entity results keyed by node_id.
    pub results: BTreeMap<String, SpecResult>,
}

/// Probe binding info for scoring.
#[derive(Debug, Clone)]
pub struct ProbeBindingInfo {
    /// Probe ID.
    pub probe_id: String,
    /// Node ID this binding belongs to.
    pub node_id: String,
    /// Whether the probe is valid in the registry.
    pub registry_valid: bool,
    /// Reason if invalid.
    pub invalid_reason: Option<String>,
}

/// Resolution report (from contradiction resolver).
#[derive(Debug, Clone, Default)]
pub struct ResolutionReport {
    /// Gap node IDs.
    pub gap_nodes: Vec<String>,
}

// ---------------------------------------------------------------------------
// Output types
// ---------------------------------------------------------------------------

/// A pending probe entry in the confidence report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingProbeEntry {
    /// Node that owns this binding.
    pub node_id: String,
    /// Probe ID.
    pub probe_id: String,
    /// Why the probe is pending.
    pub reason: String,
}

/// A gap node entry in the confidence report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GapNodeEntry {
    /// Node ID.
    pub node_id: String,
    /// Confidence score (always 0.20).
    pub confidence: f64,
    /// What produced the gap.
    pub contradiction: String,
}

/// A partial spec entry in the confidence report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartialSpecEntry {
    /// Entity name.
    pub entity_name: String,
    /// Spec file.
    pub spec_file: String,
    /// Failure reason.
    pub failure_reason: String,
}

/// A fallback-grounded node entry in the confidence report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FallbackNodeEntry {
    /// Node ID.
    pub node_id: String,
    /// Confidence score (capped at 0.65).
    pub confidence: f64,
    /// Explanatory note.
    pub note: String,
}

/// Confidence report enumerating all non-green outcomes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConfidenceReport {
    /// Probes in pending state.
    pub pending_probes: Vec<PendingProbeEntry>,
    /// Gap nodes (contradicted).
    pub gap_nodes: Vec<GapNodeEntry>,
    /// Specs that failed validation.
    pub partial_specs: Vec<PartialSpecEntry>,
    /// Nodes grounded via fallback (tree-sitter only).
    pub fallback_nodes: Vec<FallbackNodeEntry>,
}

/// Events emitted by the scorer (to be appended to the event log).
#[derive(Debug, Clone)]
pub struct ScorerOutput {
    /// The confidence report.
    pub report: ConfidenceReport,
    /// Events to append to the event log (probe binding + confidence events).
    pub events: Vec<Event>,
}

// ---------------------------------------------------------------------------
// ConfidenceScorer
// ---------------------------------------------------------------------------

/// Computes confidence scores for all nodes after grounding and spec validation.
pub struct ConfidenceScorer;

impl ConfidenceScorer {
    /// Score all nodes based on grounding, spec validation, and resolution results.
    ///
    /// Returns a `ScorerOutput` containing the report and events to emit.
    pub fn score(
        grounding_report: &GroundingReport,
        spec_results: &SpecGenerationResult,
        _resolution_report: &ResolutionReport,
        probe_bindings: &[ProbeBindingInfo],
    ) -> ScorerOutput {
        let mut report = ConfidenceReport::default();
        let mut events: Vec<Event> = Vec::new();

        // Group probe bindings by node_id
        let mut probes_by_node: BTreeMap<String, Vec<&ProbeBindingInfo>> = BTreeMap::new();
        for pb in probe_bindings {
            probes_by_node
                .entry(pb.node_id.clone())
                .or_default()
                .push(pb);
        }

        // Phase 1: Emit probe binding state events for ALL probes
        for pb in probe_bindings {
            let (state, reason) = if pb.registry_valid {
                ("active".to_string(), None)
            } else {
                let reason = pb
                    .invalid_reason
                    .clone()
                    .unwrap_or_else(|| "unknown probe kind".to_string());
                ("pending".to_string(), Some(reason.clone()))
            };

            events.push(Event::NodeProbeBindingSet {
                node_id: pb.node_id.clone(),
                probe_id: pb.probe_id.clone(),
                assertion: serde_json::json!({}),
                state: state.clone(),
                reason: reason.clone(),
            });

            if state == "pending" {
                report.pending_probes.push(PendingProbeEntry {
                    node_id: pb.node_id.clone(),
                    probe_id: pb.probe_id.clone(),
                    reason: reason.unwrap_or_default(),
                });
            }
        }

        // Phase 2: Compute and emit confidence scores per node
        for node_report in &grounding_report.nodes {
            let node_id = &node_report.node_id;
            let node_probes = probes_by_node.get(node_id);

            let has_fallback = node_report
                .checks
                .iter()
                .any(|c| c.via_fallback);
            let all_fallback = !node_report.checks.is_empty()
                && node_report.checks.iter().all(|c| c.via_fallback);

            let (score, reason) = match node_report.status {
                GroundingStatus::ExternalStub => {
                    (0.0, Some("external dependency stub".to_string()))
                }
                GroundingStatus::Contradicted => {
                    let contradiction = node_report
                        .contradiction
                        .clone()
                        .unwrap_or_else(|| "contradicted hypothesis".to_string());
                    report.gap_nodes.push(GapNodeEntry {
                        node_id: node_id.clone(),
                        confidence: 0.20,
                        contradiction,
                    });
                    (0.20, Some("contradicted gap node".to_string()))
                }
                GroundingStatus::PartiallyConfirmed => {
                    let total_checks = node_report.checks.len() as f64;
                    let confirmed_checks = node_report
                        .checks
                        .iter()
                        .filter(|c| c.passed)
                        .count() as f64;
                    let ratio = if total_checks > 0.0 {
                        confirmed_checks / total_checks
                    } else {
                        0.0
                    };
                    let raw_score = 0.40 + ratio * 0.25;

                    // Check if there's a spec result with a failure
                    if let Some(spec_result) = spec_results.results.get(node_id) {
                        if !spec_result.l3_passed {
                            report.partial_specs.push(PartialSpecEntry {
                                entity_name: spec_result.entity_name.clone(),
                                spec_file: spec_result.spec_file.clone(),
                                failure_reason: spec_result
                                    .failure_reason
                                    .clone()
                                    .unwrap_or_default(),
                            });
                        }
                    }

                    (raw_score, Some("partially confirmed".to_string()))
                }
                GroundingStatus::Confirmed => {
                    // Check spec results
                    let spec_result = spec_results.results.get(node_id);
                    let l3_passed = spec_result.map(|s| s.l3_passed).unwrap_or(true);

                    if !l3_passed {
                        let spec = spec_result.expect("spec result must exist if l3 not passed");
                        if spec.revision_count > 0 {
                            report.partial_specs.push(PartialSpecEntry {
                                entity_name: spec.entity_name.clone(),
                                spec_file: spec.spec_file.clone(),
                                failure_reason: spec
                                    .failure_reason
                                    .clone()
                                    .unwrap_or_default(),
                            });
                            (
                                0.50,
                                Some("IOA spec validation failed after revision".to_string()),
                            )
                        } else {
                            (0.50, Some("IOA spec validation failed".to_string()))
                        }
                    } else {
                        // L3 passed — compute probe-based score
                        let probes = node_probes
                            .map(|p| p.as_slice())
                            .unwrap_or(&[]);
                        let total_probes = probes.len() as f64;
                        let active_probes = probes
                            .iter()
                            .filter(|p| p.registry_valid)
                            .count() as f64;
                        let has_pending = probes.iter().any(|p| !p.registry_valid);

                        if has_pending {
                            (0.70, Some("pending probe binding".to_string()))
                        } else if total_probes > 0.0 {
                            let ratio = active_probes / total_probes;
                            let raw_score = 0.85 + ratio * 0.10;
                            (raw_score, None)
                        } else {
                            (0.85, None)
                        }
                    }
                }
            };

            // Apply fallback cap
            let (final_score, final_reason) = if all_fallback && score > 0.65 {
                report.fallback_nodes.push(FallbackNodeEntry {
                    node_id: node_id.clone(),
                    confidence: 0.65,
                    note: "LSP unavailable; grounded via tree-sitter (lower precision)"
                        .to_string(),
                });
                (
                    0.65,
                    Some("capped by fallback grounding".to_string()),
                )
            } else if has_fallback && !all_fallback && score > 0.65 {
                // Any check via fallback caps at 0.65
                report.fallback_nodes.push(FallbackNodeEntry {
                    node_id: node_id.clone(),
                    confidence: 0.65,
                    note: "LSP unavailable; grounded via tree-sitter (lower precision)"
                        .to_string(),
                });
                (
                    0.65,
                    Some("capped by fallback grounding".to_string()),
                )
            } else {
                (score, reason)
            };

            events.push(Event::NodeConfidenceSet {
                node_id: node_id.clone(),
                score: final_score,
                reason: final_reason,
            });
        }

        ScorerOutput { report, events }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn confirmed_node(node_id: &str, checks: Vec<GroundingCheck>) -> NodeGroundingReport {
        NodeGroundingReport {
            node_id: node_id.to_string(),
            status: GroundingStatus::Confirmed,
            checks,
            contradiction: None,
        }
    }

    fn active_probe(node_id: &str, probe_id: &str) -> ProbeBindingInfo {
        ProbeBindingInfo {
            probe_id: probe_id.to_string(),
            node_id: node_id.to_string(),
            registry_valid: true,
            invalid_reason: None,
        }
    }

    fn pending_probe(node_id: &str, probe_id: &str, reason: &str) -> ProbeBindingInfo {
        ProbeBindingInfo {
            probe_id: probe_id.to_string(),
            node_id: node_id.to_string(),
            registry_valid: false,
            invalid_reason: Some(reason.to_string()),
        }
    }

    fn lsp_check() -> GroundingCheck {
        GroundingCheck {
            via_fallback: false,
            passed: true,
        }
    }

    fn fallback_check() -> GroundingCheck {
        GroundingCheck {
            via_fallback: true,
            passed: true,
        }
    }

    #[test]
    fn test_full_confidence_node() {
        let grounding = GroundingReport {
            nodes: vec![confirmed_node("n1", vec![lsp_check(), lsp_check()])],
        };
        let mut spec_results = SpecGenerationResult::default();
        spec_results.results.insert(
            "n1".to_string(),
            SpecResult {
                entity_name: "Entity".to_string(),
                spec_file: "entity.ioa.toml".to_string(),
                l3_passed: true,
                failure_reason: None,
                revision_count: 0,
            },
        );
        let probes = vec![active_probe("n1", "p1"), active_probe("n1", "p2")];

        let output = ConfidenceScorer::score(
            &grounding,
            &spec_results,
            &ResolutionReport::default(),
            &probes,
        );

        // Find the confidence event
        let conf_event = output
            .events
            .iter()
            .find(|e| matches!(e, Event::NodeConfidenceSet { node_id, .. } if node_id == "n1"))
            .expect("must have confidence event for n1");

        if let Event::NodeConfidenceSet { score, .. } = conf_event {
            assert!(
                *score >= 0.85 && *score <= 0.95,
                "expected score in [0.85, 0.95], got {score}"
            );
        }
    }

    #[test]
    fn test_pending_probe_reduces_score() {
        let grounding = GroundingReport {
            nodes: vec![confirmed_node("n1", vec![lsp_check()])],
        };
        let mut spec_results = SpecGenerationResult::default();
        spec_results.results.insert(
            "n1".to_string(),
            SpecResult {
                entity_name: "Entity".to_string(),
                spec_file: "entity.ioa.toml".to_string(),
                l3_passed: true,
                failure_reason: None,
                revision_count: 0,
            },
        );
        let probes = vec![
            active_probe("n1", "p1"),
            pending_probe("n1", "p2", "failed schema"),
        ];

        let output = ConfidenceScorer::score(
            &grounding,
            &spec_results,
            &ResolutionReport::default(),
            &probes,
        );

        let conf_event = output
            .events
            .iter()
            .find(|e| matches!(e, Event::NodeConfidenceSet { node_id, .. } if node_id == "n1"))
            .expect("must have confidence event");

        if let Event::NodeConfidenceSet { score, .. } = conf_event {
            assert!(
                (*score - 0.70).abs() < f64::EPSILON,
                "expected 0.70, got {score}"
            );
        }

        // Probe binding event must be emitted BEFORE confidence event
        let probe_pos = output
            .events
            .iter()
            .position(|e| matches!(e, Event::NodeProbeBindingSet { probe_id, state, .. } if probe_id == "p2" && state == "pending"))
            .expect("pending probe event must exist");
        let conf_pos = output
            .events
            .iter()
            .position(|e| matches!(e, Event::NodeConfidenceSet { node_id, .. } if node_id == "n1"))
            .expect("confidence event must exist");
        assert!(
            probe_pos < conf_pos,
            "probe binding must be emitted before confidence"
        );
    }

    #[test]
    fn test_partial_spec_reduces_score() {
        let grounding = GroundingReport {
            nodes: vec![confirmed_node("n1", vec![lsp_check()])],
        };
        let mut spec_results = SpecGenerationResult::default();
        spec_results.results.insert(
            "n1".to_string(),
            SpecResult {
                entity_name: "Entity".to_string(),
                spec_file: "entity.ioa.toml".to_string(),
                l3_passed: false,
                failure_reason: Some("unreachable state".to_string()),
                revision_count: 2,
            },
        );

        let output = ConfidenceScorer::score(
            &grounding,
            &spec_results,
            &ResolutionReport::default(),
            &[],
        );

        let conf_event = output
            .events
            .iter()
            .find(|e| matches!(e, Event::NodeConfidenceSet { node_id, .. } if node_id == "n1"))
            .expect("must have confidence event");

        if let Event::NodeConfidenceSet { score, reason, .. } = conf_event {
            assert!((*score - 0.50).abs() < f64::EPSILON, "expected 0.50, got {score}");
            assert!(
                reason
                    .as_ref()
                    .expect("reason must exist")
                    .contains("failed after revision")
            );
        }
    }

    #[test]
    fn test_gap_node() {
        let grounding = GroundingReport {
            nodes: vec![NodeGroundingReport {
                node_id: "gap1".to_string(),
                status: GroundingStatus::Contradicted,
                checks: vec![],
                contradiction: Some("conflicting evidence".to_string()),
            }],
        };

        let output = ConfidenceScorer::score(
            &grounding,
            &SpecGenerationResult::default(),
            &ResolutionReport::default(),
            &[],
        );

        let conf_event = output
            .events
            .iter()
            .find(|e| matches!(e, Event::NodeConfidenceSet { node_id, .. } if node_id == "gap1"))
            .expect("must have confidence event");

        if let Event::NodeConfidenceSet { score, .. } = conf_event {
            assert!((*score - 0.20).abs() < f64::EPSILON, "expected 0.20, got {score}");
        }

        assert_eq!(output.report.gap_nodes.len(), 1);
        assert_eq!(output.report.gap_nodes[0].node_id, "gap1");
        assert!(!output.report.gap_nodes[0].contradiction.is_empty());
    }

    #[test]
    fn test_fallback_cap() {
        let grounding = GroundingReport {
            nodes: vec![confirmed_node("n1", vec![fallback_check(), fallback_check()])],
        };
        let mut spec_results = SpecGenerationResult::default();
        spec_results.results.insert(
            "n1".to_string(),
            SpecResult {
                entity_name: "Entity".to_string(),
                spec_file: "entity.ioa.toml".to_string(),
                l3_passed: true,
                failure_reason: None,
                revision_count: 0,
            },
        );
        let probes = vec![active_probe("n1", "p1"), active_probe("n1", "p2")];

        let output = ConfidenceScorer::score(
            &grounding,
            &spec_results,
            &ResolutionReport::default(),
            &probes,
        );

        let conf_event = output
            .events
            .iter()
            .find(|e| matches!(e, Event::NodeConfidenceSet { node_id, .. } if node_id == "n1"))
            .expect("must have confidence event");

        if let Event::NodeConfidenceSet { score, reason, .. } = conf_event {
            assert!(*score <= 0.65, "expected <= 0.65, got {score}");
            assert!(
                reason.as_ref().expect("reason").contains("fallback"),
                "reason must mention fallback"
            );
        }

        assert_eq!(output.report.fallback_nodes.len(), 1);
    }

    #[test]
    fn test_no_silent_probe_failures() {
        // 10 nodes, each with 1 probe
        let nodes: Vec<_> = (0..10)
            .map(|i| confirmed_node(&format!("n{i}"), vec![lsp_check()]))
            .collect();
        let grounding = GroundingReport { nodes };

        let mut spec_results = SpecGenerationResult::default();
        for i in 0..10 {
            spec_results.results.insert(
                format!("n{i}"),
                SpecResult {
                    entity_name: format!("Entity{i}"),
                    spec_file: format!("e{i}.ioa.toml"),
                    l3_passed: true,
                    failure_reason: None,
                    revision_count: 0,
                },
            );
        }

        let probes: Vec<_> = (0..10)
            .map(|i| {
                if i % 2 == 0 {
                    active_probe(&format!("n{i}"), &format!("p{i}"))
                } else {
                    pending_probe(&format!("n{i}"), &format!("p{i}"), "invalid kind")
                }
            })
            .collect();

        let output = ConfidenceScorer::score(
            &grounding,
            &spec_results,
            &ResolutionReport::default(),
            &probes,
        );

        // Count probe binding events
        let probe_events: Vec<_> = output
            .events
            .iter()
            .filter(|e| matches!(e, Event::NodeProbeBindingSet { .. }))
            .collect();

        assert_eq!(
            probe_events.len(),
            10,
            "must have one probe binding event per probe"
        );

        // Every binding has a state
        for e in &probe_events {
            if let Event::NodeProbeBindingSet { state, .. } = e {
                assert!(
                    state == "active" || state == "pending",
                    "state must be active or pending, got: {state}"
                );
            }
        }
    }

    #[test]
    fn test_external_stub_zero_score() {
        let grounding = GroundingReport {
            nodes: vec![NodeGroundingReport {
                node_id: "ext1".to_string(),
                status: GroundingStatus::ExternalStub,
                checks: vec![],
                contradiction: None,
            }],
        };

        let output = ConfidenceScorer::score(
            &grounding,
            &SpecGenerationResult::default(),
            &ResolutionReport::default(),
            &[],
        );

        let conf_event = output
            .events
            .iter()
            .find(|e| matches!(e, Event::NodeConfidenceSet { node_id, .. } if node_id == "ext1"))
            .expect("must have confidence event");

        if let Event::NodeConfidenceSet { score, reason, .. } = conf_event {
            assert!((*score).abs() < f64::EPSILON, "expected 0.0, got {score}");
            assert!(
                reason
                    .as_ref()
                    .expect("reason")
                    .contains("external dependency stub")
            );
        }
    }

    #[test]
    fn test_confidence_report_exhaustive_coverage() {
        let grounding = GroundingReport {
            nodes: vec![
                // 2 nodes with pending probes
                confirmed_node("n_pending1", vec![lsp_check()]),
                confirmed_node("n_pending2", vec![lsp_check()]),
                // 1 gap node
                NodeGroundingReport {
                    node_id: "n_gap".to_string(),
                    status: GroundingStatus::Contradicted,
                    checks: vec![],
                    contradiction: Some("evidence conflict".to_string()),
                },
                // 1 partial spec node
                confirmed_node("n_partial", vec![lsp_check()]),
                // 1 fallback node
                confirmed_node("n_fallback", vec![fallback_check()]),
            ],
        };

        let mut spec_results = SpecGenerationResult::default();
        for nid in &["n_pending1", "n_pending2", "n_fallback"] {
            spec_results.results.insert(
                nid.to_string(),
                SpecResult {
                    entity_name: "E".to_string(),
                    spec_file: "e.ioa.toml".to_string(),
                    l3_passed: true,
                    failure_reason: None,
                    revision_count: 0,
                },
            );
        }
        spec_results.results.insert(
            "n_partial".to_string(),
            SpecResult {
                entity_name: "PartialE".to_string(),
                spec_file: "partial.ioa.toml".to_string(),
                l3_passed: false,
                failure_reason: Some("unreachable state".to_string()),
                revision_count: 1,
            },
        );

        let probes = vec![
            pending_probe("n_pending1", "p1", "bad kind"),
            pending_probe("n_pending2", "p2", "bad kind"),
            active_probe("n_fallback", "p3"),
        ];

        let output = ConfidenceScorer::score(
            &grounding,
            &spec_results,
            &ResolutionReport::default(),
            &probes,
        );

        assert_eq!(output.report.pending_probes.len(), 2, "expected 2 pending probes");
        assert_eq!(output.report.gap_nodes.len(), 1, "expected 1 gap node");
        assert_eq!(output.report.partial_specs.len(), 1, "expected 1 partial spec");
        assert_eq!(output.report.fallback_nodes.len(), 1, "expected 1 fallback node");
    }
}
