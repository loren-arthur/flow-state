use std::convert::Infallible;

use axum::extract::Json;
use axum::http::StatusCode;
use tokio_stream::wrappers::ReceiverStream;
use temper_spec::cross_invariant::{lint_cross_invariants, parse_cross_invariants};
use temper_spec::cross_invariant::CrossInvariantLintSeverity;
use temper_spec::automaton::LintSeverity;

use super::types::LoadInlineRequest;
use super::super::specs_helpers::{
    EntityLintFinding, build_ndjson_response, lint_ndjson_line, cross_lint_ndjson_line,
    to_pascal_case, lint_loaded_specs,
};


/// POST /api/specs/validate-inline -- validate specs without updating the registry.
///
/// Accepts the same JSON body as load-inline (`tenant`, `specs`, optional
/// `cross_invariants_toml`).  Runs linting and the full L0-L3 verification
/// cascade, streaming NDJSON results in the same format as load-inline/load-dir.
/// Does **not** persist anything or touch the spec registry.
pub(crate) async fn handle_validate_inline(
    Json(body): Json<LoadInlineRequest>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    let tenant = body.tenant.clone();

    // Write specs to a temp directory so the CSDL/IOA parsers can read files.
    let tmp_dir = std::env::temp_dir().join(format!("temper-validate-{}", tenant)); // determinism-ok: HTTP handler writes user specs to temp dir for validation
    let _ = std::fs::remove_dir_all(&tmp_dir); // determinism-ok: HTTP handler cleans previous temp dir
    std::fs::create_dir_all(&tmp_dir).map_err(|e| { // determinism-ok: HTTP handler creates temp dir
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to create temp dir: {e}"),
        )
    })?;

    for (filename, content) in &body.specs {
        let path = tmp_dir.join(filename);
        std::fs::write(&path, content).map_err(|e| { // determinism-ok: HTTP handler writes specs to temp dir
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to write {filename}: {e}"),
            )
        })?;
    }

    if let Some(source) = body.cross_invariants_toml.as_deref() {
        std::fs::write(tmp_dir.join("cross-invariants.toml"), source).map_err(|e| { // determinism-ok: HTTP handler writes cross-invariants
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to write cross-invariants.toml: {e}"),
            )
        })?;
    }

    // Parse CSDL
    let csdl_path = tmp_dir.join("model.csdl.xml");
    if !csdl_path.exists() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Inline specs must include model.csdl.xml".to_string(),
        ));
    }
    let csdl_xml = std::fs::read_to_string(&csdl_path).map_err(|e| { // determinism-ok: HTTP handler reads spec files
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to read CSDL: {e}"),
        )
    })?;
    let csdl = temper_spec::csdl::parse_csdl(&csdl_xml).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("Failed to parse CSDL: {e}"),
        )
    })?;

    // Collect IOA sources from inline specs map.
    let mut ioa_sources: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for (filename, content) in &body.specs {
        if filename.ends_with(".ioa.toml") {
            let entity_name = filename.strip_suffix(".ioa.toml").unwrap_or_default();
            let entity_name = to_pascal_case(entity_name);
            ioa_sources.insert(entity_name, content.clone());
        }
    }
    if ioa_sources.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "No .ioa.toml files found in specs".to_string(),
        ));
    }

    // Lint
    let lint_findings = lint_loaded_specs(&csdl, &ioa_sources)?;
    let cross_lint_findings = if let Some(source) = body.cross_invariants_toml.as_deref() {
        let spec = parse_cross_invariants(source).map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                format!("Failed to parse cross-invariants.toml: {e}"),
            )
        })?;
        lint_cross_invariants(&spec)
    } else {
        Vec::new()
    };

    let ioa_lint_errors = lint_findings
        .iter()
        .filter(|f| matches!(f.severity, LintSeverity::Error))
        .count();
    let ioa_lint_warnings = lint_findings
        .iter()
        .filter(|f| matches!(f.severity, LintSeverity::Warning))
        .count();
    let cross_lint_errors = cross_lint_findings
        .iter()
        .filter(|f| matches!(f.severity, CrossInvariantLintSeverity::Error))
        .count();
    let cross_lint_warnings = cross_lint_findings
        .iter()
        .filter(|f| matches!(f.severity, CrossInvariantLintSeverity::Warning))
        .count();
    let lint_errors = ioa_lint_errors + cross_lint_errors;
    let lint_warnings = ioa_lint_warnings + cross_lint_warnings;

    let entity_names: Vec<String> = ioa_sources.keys().cloned().collect();

    // Abort early on lint errors.
    if lint_errors > 0 {
        let mut lines = vec![serde_json::json!({
            "type": "specs_loaded",
            "tenant": &tenant,
            "entities": &entity_names,
        })];
        lines.extend(lint_findings.iter().map(lint_ndjson_line));
        lines.extend(cross_lint_findings.iter().map(cross_lint_ndjson_line));
        lines.push(serde_json::json!({
            "type": "summary",
            "tenant": &tenant,
            "all_passed": false,
            "lint_errors": lint_errors,
            "lint_warnings": lint_warnings,
            "ioa_lint_errors": ioa_lint_errors,
            "ioa_lint_warnings": ioa_lint_warnings,
            "cross_lint_errors": cross_lint_errors,
            "cross_lint_warnings": cross_lint_warnings,
        }));
        return build_ndjson_response(StatusCode::BAD_REQUEST, lines);
    }

    // Stream NDJSON: verification only, no persistence or registry mutations.
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, Infallible>>(100);
    let lint_warnings_for_stream: Vec<EntityLintFinding> = lint_findings
        .into_iter()
        .filter(|f| matches!(f.severity, LintSeverity::Warning))
        .collect();
    let cross_lint_warnings_for_stream: Vec<_> = cross_lint_findings
        .into_iter()
        .filter(|f| matches!(f.severity, CrossInvariantLintSeverity::Warning))
        .collect();

    tokio::spawn(async move { // determinism-ok: HTTP handler streams verification results inline
        // Emit specs_loaded line
        let _ = tx
            .send(Ok(serde_json::to_string(&serde_json::json!({
                    "type": "specs_loaded",
                    "tenant": &tenant,
                    "entities": &entity_names,
                }))
                .unwrap() // ci-ok: infallible serialization
                    + "\n"))
            .await;

        for finding in &lint_warnings_for_stream {
            let _ = tx
                .send(Ok(serde_json::to_string(&lint_ndjson_line(finding))
                    .unwrap() // ci-ok: infallible serialization
                    + "\n"))
                .await;
        }
        for finding in &cross_lint_warnings_for_stream {
            let _ = tx
                .send(Ok(serde_json::to_string(&cross_lint_ndjson_line(finding))
                    .unwrap() // ci-ok: infallible serialization
                    + "\n"))
                .await;
        }

        let mut entity_results: std::collections::BTreeMap<String, bool> =
            std::collections::BTreeMap::new();

        for entity_name in &entity_names {
            // Stream verification_started
            let _ = tx
                .send(Ok(serde_json::to_string(&serde_json::json!({
                        "type": "verification_started",
                        "entity": entity_name,
                    }))
                    .unwrap() // ci-ok: infallible serialization
                        + "\n"))
                .await;

            // Run verification
            let ioa_source = ioa_sources[entity_name].clone();
            let result = tokio::task::spawn_blocking(move || {
                // determinism-ok: HTTP handler offloads CPU-intensive verification
                temper_verify::VerificationCascade::from_ioa(&ioa_source)
                    .with_sim_seeds(5)
                    .with_prop_test_cases(100)
                    .run()
            })
            .await;

            match result {
                Ok(cascade_result) => {
                    let levels_json: Vec<serde_json::Value> = cascade_result
                        .levels
                        .iter()
                        .map(|l| {
                            let mut obj = serde_json::json!({
                                "level": format!("{}", l.level),
                                "passed": l.passed,
                                "summary": &l.summary,
                            });
                            // Include failure details
                            let mut dets = Vec::<serde_json::Value>::new();
                            if !l.passed {
                                if let Some(sim) = &l.simulation {
                                    for v in &sim.liveness_violations {
                                        dets.push(serde_json::json!({
                                            "kind": "liveness_violation",
                                            "property": &v.property,
                                            "description": &v.description,
                                            "actor_id": &v.actor_id,
                                        }));
                                    }
                                    for v in &sim.violations {
                                        dets.push(serde_json::json!({
                                            "kind": "invariant_violation",
                                            "property": &v.invariant,
                                            "description": format!(
                                                "Actor {} violated invariant at tick {} during action {}",
                                                v.actor_id, v.tick, v.action
                                            ),
                                            "actor_id": &v.actor_id,
                                        }));
                                    }
                                }
                                if let Some(mc) = &l.verification {
                                    for cx in &mc.counterexamples {
                                        dets.push(serde_json::json!({
                                            "kind": "counterexample",
                                            "property": &cx.property,
                                            "description": format!(
                                                "Counterexample found with {} step trace",
                                                cx.trace.len()
                                            ),
                                        }));
                                    }
                                }
                                if let Some(pt) = &l.prop_test
                                    && let Some(failure) = &pt.failure
                                {
                                    dets.push(serde_json::json!({
                                        "kind": "proptest_failure",
                                        "property": &failure.invariant,
                                        "description": format!(
                                            "Property test failed after sequence: {}",
                                            failure.action_sequence.join(" -> ")
                                        ),
                                    }));
                                }
                            }
                            if !dets.is_empty() {
                                obj["details"] = serde_json::Value::Array(dets);
                            }
                            obj
                        })
                        .collect();

                    let _ = tx
                        .send(Ok(serde_json::to_string(&serde_json::json!({
                                "type": "verification_result",
                                "entity": entity_name,
                                "all_passed": cascade_result.all_passed,
                                "levels": levels_json,
                            }))
                            .unwrap() // ci-ok: infallible serialization
                                + "\n"))
                        .await;

                    entity_results.insert(entity_name.clone(), cascade_result.all_passed);
                }
                Err(e) => {
                    entity_results.insert(entity_name.clone(), false);
                    let _ = tx
                        .send(Ok(serde_json::to_string(&serde_json::json!({
                                "type": "verification_error",
                                "entity": entity_name,
                                "error": format!("{e}"),
                            }))
                            .unwrap() // ci-ok: infallible serialization
                                + "\n"))
                        .await;
                }
            }
        }

        // Stream final summary
        let all_passed = entity_results.values().all(|&p| p);
        let _ = tx
            .send(Ok(serde_json::to_string(&serde_json::json!({
                    "type": "summary",
                    "tenant": &tenant,
                    "all_passed": all_passed,
                    "entities": entity_results,
                }))
                .unwrap() // ci-ok: infallible serialization
                    + "\n"))
            .await;
    });

    let stream = ReceiverStream::new(rx);
    let body = axum::body::Body::from_stream(stream);
    Ok(axum::response::Response::builder()
        .header("content-type", "application/x-ndjson")
        .body(body)
        .unwrap()) // ci-ok: Response::builder with valid headers is infallible
}

