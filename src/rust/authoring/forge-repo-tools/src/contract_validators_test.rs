//! Unit tests for `RequirementContract` and `comprehension_manifest` validators.

use super::*;
use serde_json::json;

#[test]
fn requirement_contract_rejects_duplicate_yaml_keys_and_empty_docs() {
    let dup = "id: REQ-1\nid: REQ-2\n";
    let err = validate_requirement_contract_str(dup, DocumentFormat::Yaml).unwrap_err();
    assert!(err.to_string().contains("duplicate"), "got: {err}");

    let empty = validate_requirement_contract_str("   \n", DocumentFormat::Auto).unwrap_err();
    assert!(empty.to_string().contains("empty"), "got: {empty}");

    let no_fm = validate_requirement_contract_str(
        "# No frontmatter\n",
        DocumentFormat::MarkdownFrontmatter,
    )
    .unwrap_err();
    assert!(no_fm.to_string().contains("frontmatter"), "got: {no_fm}");

    let dup_json = r#"{"id": "REQ-1", "id": "REQ-2"}"#;
    let err = validate_requirement_contract_str(dup_json, DocumentFormat::Json).unwrap_err();
    assert!(err.to_string().contains("duplicate"), "got: {err}");

    let zero_ver = json!({
        "id": "REQ-ZERO-01",
        "version": "0.0.0",
        "statement": "Reject zero semver",
        "touched_compartments": ["authoring/forge-repo-tools"],
        "production_entrypoints": ["src/lib.rs"],
        "invariants": ["Non-zero version"],
        "failure_behavior": "Reject with invalid_version",
        "scenario_obligations": ["0.0.0 fails"]
    });
    let zero_rep = validate_requirement_contract_value(&zero_ver);
    assert!(!zero_rep.is_ok());
    assert!(zero_rep
        .errors
        .iter()
        .any(|e| e.field == "version" && e.code == "invalid_version"));
}

#[test]
fn requirement_contract_accepts_semver_and_structured_scenario_obligations() {
    let val = json!({
        "id": "HIST-20261211-01",
        "version": "1.2.0",
        "statement": "Every production PreparedGroup and Bridge registrar must be reachable from a production binary.",
        "touched_compartments": ["authoring/forge-repo-tools"],
        "production_entrypoints": ["src/rust/authoring/forge-repo-tools/src/bin/forge-repo/main.rs"],
        "invariants": ["Zero DB and zero NATS in Stage-1 checks"],
        "failure_behavior": {
            "unwired_registrar": "Return non-zero exit code and list registrar file and function."
        },
        "scenario_obligations": [
            { "id": "SC-01", "scenario": "Unwired QuarantinePrecheck fails reachability check" }
        ]
    });
    let report = validate_requirement_contract_value(&val);
    assert!(report.is_ok(), "unexpected errors: {:?}", report.errors);
}

#[test]
fn comprehension_cross_check_catches_missing_contract_id_and_entrypoint() {
    let contract = json!({
        "id": "REQ-Q21-99",
        "version": 1,
        "statement": "Enforce parity",
        "touched_compartments": ["authoring/forge-repo-tools"],
        "production_entrypoints": ["src/bin/forge-repo/main.rs", "src/check_credential_parity/mod.rs"],
        "invariants": ["Bidirectional parity"],
        "failure_behavior": "Fail closed with exact unit and credential name",
        "scenario_obligations": ["Missing coding-worker.token fails parity check"]
    });
    let manifest = json!({
        "requirement_ids": ["REQ-OTHER-01"],
        "interpreted_behavior": "Check credentials",
        "production_entrypoints_wired": ["src/bin/forge-repo/main.rs"],
        "invariants_preserved": ["Bidirectional parity"],
        "out_of_scope_confirmed": ["migrations"],
        "planned_evidence_by_stage": {
            "stage1_feature": ["unit tests", "component tests"]
        }
    });
    let report = validate_comprehension_against_contract(&manifest, &contract);
    assert!(!report.is_ok());
    assert!(report
        .errors
        .iter()
        .any(|e| e.code == "missing_contract_id" && e.field == "requirement_ids"));
    assert!(report.errors.iter().any(|e| {
        e.code == "missing_contract_entrypoint" && e.field == "production_entrypoints_wired"
    }));
}
