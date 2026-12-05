//! Exact count and identity boundaries for projecting a verifier-issued measurement.
use super::*;

const ACTION: &str = "10000000-0000-4000-8000-000000000001";
const SCOPE: &str = "branch/feature-codex";

fn fixture(covered: u64) -> (Value, Value, StageEvidenceParams) {
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let main = "c".repeat(40);
    let correlation = "10000000-0000-4000-8000-000000000002";
    let request = json!({"action_id":ACTION,"gate_manifest_sha256":native_policy::native_gate_contract(SCOPE).unwrap(),"workflow_id":"10000000-0000-4000-8000-000000000003","expected_main":main,
        "candidate_commit":commit,"candidate_tree":tree,"verification_profile":native_policy::NATIVE_PROFILE,"branch_scope":SCOPE});
    let args = native_policy::native_phases_for_scope(SCOPE).unwrap();
    let mut raw = request.clone();
    raw["version"] = json!(4);
    raw["correlation_id"] = json!(correlation);
    raw["checks"] = json!(args
        .iter()
        .enumerate()
        .map(|(i, p)| json!({"index":i,"returncode":0,"argv":p.argv}))
        .collect::<Vec<_>>());
    raw["gate_manifest_sha256"] = json!(native_policy::native_gate_contract(SCOPE).unwrap());
    raw["stages"] =
        json!([{"name":"workspace_line_coverage","status":if covered>85 {"passed"}else{"failed"}}]);
    raw["workspace_line_coverage"] = json!({"action_id":ACTION,"candidate_commit":commit,"candidate_tree":tree,
        "report_sha256":"1".repeat(64),"policy_manifest_sha256":native_policy::native_manifest_sha256(SCOPE).unwrap(),
        "required_exclusive_percent":85,"covered_lines":covered,"measured_lines":100});
    let params = StageEvidenceParams {
        project_alias: "homelab".into(),
        action_id: ACTION.into(),
        correlation_id: correlation.into(),
        job_name: "forge-native-candidate".into(),
        commit_sha: commit,
        branch_scope: SCOPE.into(),
        pipeline_scope: "branch".into(),
        receipt_sha256: "e".repeat(64),
        task_id: None,
        build_number: Some(17),
        branch_name: Some("feature/codex".into()),
    };
    (raw, request, params)
}

#[test]
fn boundary_results_retain_the_exact_tested_source_and_the_failure_at_equality() {
    for (hit, expected) in [
        (0, "failed"),
        (85, "failed"),
        (86, "passed"),
        (100, "passed"),
    ] {
        let (raw, request, params) = fixture(hit);
        let stage = coverage_stage(&raw, &request, &params).unwrap();
        assert_eq!(stage["correlation_id"], params.correlation_id);
        assert_eq!(stage["commit_sha"], request["candidate_commit"]);
        assert_eq!(
            stage["test_summary"]["workspace_line_coverage"],
            raw["workspace_line_coverage"]
        );
        assert_eq!(stage["status"], expected);
        assert_eq!(
            stage["label"],
            format!("Workspace line coverage ({hit} of 100 lines)")
        );
        assert_eq!(stage["error_excerpt"].is_string(), hit <= 85);
        assert_eq!(
            stage["stage_index"].as_u64().unwrap() as usize,
            raw["checks"].as_array().unwrap().len()
        );
    }
}

#[test]
fn missing_forged_or_replayed_line_evidence_cannot_enter_the_stage_projection() {
    let (raw, request, params) = fixture(85);
    for (path, value) in [
        ("/version", json!(3)),
        ("/workflow_id", json!(ACTION)),
        ("/correlation_id", json!(ACTION)),
        ("/expected_main", json!("d".repeat(40))),
        ("/candidate_commit", json!("f".repeat(40))),
        ("/branch_scope", json!("main")),
        ("/gate_manifest_sha256", json!("other")),
        ("/workspace_line_coverage/action_id", json!("other")),
        (
            "/workspace_line_coverage/candidate_tree",
            json!("e".repeat(40)),
        ),
        (
            "/workspace_line_coverage/policy_manifest_sha256",
            json!("2".repeat(64)),
        ),
        ("/workspace_line_coverage/measured_lines", json!(0)),
        ("/workspace_line_coverage/covered_lines", json!(101)),
        ("/checks/0/returncode", json!(1)),
        ("/checks/0/argv", json!(["untrusted"])),
        ("/checks", json!([])),
        ("/stages/0/status", json!("passed")),
        ("/stages", json!([raw["stages"][0], raw["stages"][0]])),
        ("/workspace_line_coverage", Value::Null),
    ] {
        let mut changed = raw.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(
            coverage_stage(&changed, &request, &params).is_none(),
            "{path}"
        );
    }
}
