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
    let native = forge_jenkins::native_policy::NATIVE_PROFILE;
    let mut valid = valid_merge();
    valid["verification"]["action_id"] = json!(CORRELATION);
    valid["verification"]["branch_scope"] = json!("branch/feature-codex");
    let baseline = json!({"status":"passed","cleanup_confirmed":true,"action_id":CORRELATION,
        "workflow_id":valid["workflow_id"],"candidate_commit":CANDIDATE,"candidate_tree":TREE,
        "expected_main":BASE,"branch_scope":"branch/feature-codex","verification_profile":native,
        "gate_manifest_sha256":valid["gate_manifest_sha256"],"workspace_line_coverage":{
        "action_id":CORRELATION,"candidate_commit":CANDIDATE,"candidate_tree":TREE,
        "required_exclusive_percent":85,"covered_lines":85001,"measured_lines":100000,"report_sha256":"a".repeat(64)}});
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
        ("/workflow_id", json!(CORRELATION)),
        ("/cleanup_confirmed", json!(false)),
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
    fixture.main(ADVANCED);
    fixture.fetch_main(ADVANCED);
    fixture.git(
        Some(fixture.canonical()),
        &[
            "rev-list",
            "--max-count=1",
            "--count",
            CANDIDATE,
            "--not",
            ADVANCED,
        ],
        None,
        Ok(b"1\n".to_vec()),
    );
    assert_eq!(
        fixture.port.merge(&valid, &lease_ok).unwrap()["status"],
        "main_changed"
    );
    fixture.assert_finished();
}
