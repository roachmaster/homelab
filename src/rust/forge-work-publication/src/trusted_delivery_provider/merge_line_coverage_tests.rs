//! Exercise the production merge operation with the protected-file and Git commands scripted.
use super::*;

struct ResultFile {
    path: PathBuf,
    raw: Vec<u8>,
}
impl IoClient for ResultFile {
    type Request = PassProofRead;
    type Response = Vec<u8>;
    type Error = WorkError;
    fn execute(&self, request: PassProofRead) -> Result<Vec<u8>, WorkError> {
        assert_eq!(
            request,
            PassProofRead::RootOwned {
                path: self.path.clone(),
                maximum_bytes: 262144
            }
        );
        Ok(self.raw.clone())
    }
}

#[test]
fn current_native_merges_require_a_passing_immutable_measurement_before_any_push() {
    let native = forge_ci_common::native_policy::NATIVE_PROFILE;
    let mut valid = valid_merge();
    valid["verification"]["action_id"] = json!(CORRELATION);
    valid["verification"]["branch_scope"] = json!("branch/feature-codex");
    let mut baseline = json!({"status":"passed","cleanup_confirmed":true,"action_id":CORRELATION,
        "workflow_id":valid["workflow_id"],"candidate_commit":CANDIDATE,"candidate_tree":TREE,
        "expected_main":BASE,"branch_scope":"branch/feature-codex","verification_profile":native,
        "gate_manifest_sha256":valid["gate_manifest_sha256"],"workspace_line_coverage":{
        "action_id":CORRELATION,"candidate_commit":CANDIDATE,"candidate_tree":TREE,
        "policy_manifest_sha256":forge_ci_common::native_policy::native_manifest_sha256("branch/feature-codex").unwrap(),
        "required_exclusive_percent":85,"covered_lines":85001,"measured_lines":100000,"report_sha256":"a".repeat(64)}});
    let scope = "branch/feature-codex";
    let phases = forge_ci_common::native_policy::native_phases_for_scope(scope).unwrap();
    baseline["checks"] = json!(phases
        .iter()
        .enumerate()
        .map(|(i, p)| json!({"index":i,"argv":p.argv,"returncode":0}))
        .collect::<Vec<_>>());
    baseline["failure"] = Value::Null;
    let witness =
        forge_ci_common::native_policy::native_stage_evidence(scope, &baseline["checks"], None)
            .unwrap();
    for key in ["phase_results", "passed_kinds", "failure_kind"] {
        baseline[key] = witness[key].clone();
    }
    for (field, value) in [
        (
            "/workspace_line_coverage/required_exclusive_percent",
            json!(70),
        ),
        ("/workspace_line_coverage/covered_lines", json!(85000)),
        ("/workspace_line_coverage/covered_lines", json!(84999)),
        ("/workspace_line_coverage/measured_lines", json!(0)),
        ("/workspace_line_coverage/action_id", json!(PREPARE)),
        ("/workspace_line_coverage/candidate_tree", json!(BASE)),
        ("/workspace_line_coverage/report_sha256", json!("unknown")),
        ("/workspace_line_coverage", Value::Null),
        (
            "/workspace_line_coverage/policy_manifest_sha256",
            json!("f".repeat(64)),
        ),
        ("/workflow_id", json!(CORRELATION)),
        ("/cleanup_confirmed", json!(false)),
        ("/failure", json!("checks_failed")),
        ("/checks/1/returncode", json!(1)),
        ("/phase_results", json!([])),
        ("/branch_scope", json!("main")),
    ] {
        let mut fixture = DeliveryFixture::new();
        let mut request = valid.clone();
        let mut sealed = baseline.clone();
        *sealed.pointer_mut(field).unwrap() = value;
        let raw = serde_json::to_vec(&sealed).unwrap();
        request["verification"]["workspace_line_coverage"] =
            baseline["workspace_line_coverage"].clone();
        request["verification"]["check_receipt_sha256"] = json!(sha256_hex(&raw));
        fixture.port.config.verification_profile = native.into();
        fixture.port.pass_files = Box::new(ResultFile {
            path: fixture
                .port
                .config
                .results_root
                .join(format!("{CORRELATION}.json")),
            raw,
        });
        fixture.main(BASE);
        let error = fixture.port.merge(&request, &lease_ok).unwrap_err();
        assert!(
            error.to_string().contains("workspace line coverage"),
            "{field}: {error}"
        );
        fixture.assert_finished();
    }

    let mut fixture = DeliveryFixture::new();
    let raw = serde_json::to_vec(&baseline).unwrap();
    valid["verification"]["check_receipt_sha256"] = json!(sha256_hex(&raw));
    fixture.port.config.verification_profile = native.into();
    fixture.port.pass_files = Box::new(ResultFile {
        path: fixture
            .port
            .config
            .results_root
            .join(format!("{CORRELATION}.json")),
        raw,
    });
    fixture.main(BASE);
    fixture.git(
        Some(fixture.canonical()),
        &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
        None,
        Ok(TREE.as_bytes().to_vec()),
    );
    fixture.git(
        Some(fixture.canonical()),
        &[
            "-c",
            "credential.helper=!/usr/bin/gh auth git-credential",
            "push",
            "--porcelain",
            "--no-verify",
            "--",
            REMOTE,
            &format!("{CANDIDATE}:refs/heads/forge/external-candidate-{PREPARE}"),
        ],
        None,
        Ok(vec![]),
    );
    fixture.api(
        "GET",
        &format!("git/commits/{CANDIDATE}"),
        None,
        json!({"sha":CANDIDATE,"tree":{"sha":TREE}}),
    );
    fixture.main(BASE);
    fixture.update_main();
    fixture.main(CANDIDATE);
    assert_eq!(
        fixture.port.merge(&valid, &lease_ok).unwrap()["status"],
        "merged"
    );
    fixture.assert_finished();
}

#[test]
fn historical_ambiguous_native_writes_can_be_observed_without_new_coverage_or_another_push() {
    for (current, status) in [(CANDIDATE, "merged"), (BASE, "pending")] {
        let mut fixture = DeliveryFixture::new();
        fixture.port.config.verification_profile =
            forge_ci_common::native_policy::NATIVE_PROFILE.into();
        let mut request = valid_merge();
        request["observation_only"] = true.into();
        request["observation_generation"] = 3.into();
        fixture.main(current);
        assert_eq!(
            fixture.port.merge(&request, &lease_ok).unwrap()["status"],
            status
        );
        fixture.assert_finished();
    }
}
