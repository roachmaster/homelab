//! The ordinary observation loop projects one authenticated coverage stage from the actual protected spool.
use super::*;
use crate::publication::native_jenkins::accounting::binding_version;
use forge_ci_common::{native_policy, workspace_coverage::WorkspaceCoverage};

/// Use the normal reader under namespace root. Ordinary branch tests own only their disposable spool.
struct OwnedResult(std::path::PathBuf);
impl forge_core::io_client::IoClient for OwnedResult {
    type Request = crate::publication::native_ci_proofs::PassProofRead;
    type Response = Vec<u8>;
    type Error = crate::WorkError;
    fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
        assert_eq!(
            req,
            Self::Request::VerificationResult {
                path: self.0.clone()
            }
        );
        crate::publication::durable_files::read_private(
            &self.0,
            262144,
            Some(crate::publication::durable_files::effective_uid()),
        )
        .map_err(crate::WorkError::store)
    }
}

#[test]
fn protected_terminal_result_persists_exact_workspace_measurement_and_rejects_a_changed_spool() {
    for (covered, changed) in [(85, false), (85, true), (86, false)] {
        let passed = covered > 85;
        let status = if passed { "passed" } else { "failed" };
        let mut f = Fixture::new();
        let scope = "branch/feature-codex";
        let profile = native_policy::NATIVE_PROFILE;
        let plan = CiGateContractFactory::new(profile)
            .unwrap()
            .create()
            .plan(scope)
            .unwrap();
        f.binding["version"] = json!(binding_version(profile).unwrap());
        f.binding["logical_checks"] = json!(plan.logical_checks);
        f.binding["policy_required_hosted_checks"] = json!(plan.logical_checks);
        let request = &mut f.binding["request"];
        request["candidate_tree"] = json!("b".repeat(40));
        request["expected_main"] = json!("c".repeat(40));
        request["branch_scope"] = json!(scope);
        request["verification_profile"] = json!(profile);
        request["gate_manifest_sha256"] =
            json!(native_policy::native_gate_contract(scope).unwrap());
        f.owner.transport = Box::new(Script {
            expected: request.clone(),
            exchanges: f.exchanges.clone(),
        });
        let args = native_policy::native_phases_for_scope(scope).unwrap();
        let checks = json!(args
            .iter()
            .enumerate()
            .map(|(i, p)| json!({"index":i,"argv":p.argv,"returncode":0}))
            .collect::<Vec<_>>());
        let failure = (!passed).then_some("workspace_line_coverage_threshold_unmet");
        let mut raw = request.clone();
        raw["checks"] = checks;
        raw["version"] = json!(4);
        raw["failure"] = json!(failure);
        raw["status"] = json!(status);
        raw["build_number"] = json!(17);
        raw["cleanup_confirmed"] = json!(true);
        raw["correlation_id"] = json!(CORRELATION);
        raw["coverage"] = plan.coverage().unwrap();
        raw["gate_manifest_sha256"] = json!(native_policy::native_gate_contract(scope).unwrap());
        raw["stages"] = json!([{"name":"workspace_line_coverage","status":status}]);
        raw["workspace_line_coverage"] = json!(WorkspaceCoverage {
            action_id: ACTION.into(),
            candidate_commit: raw["candidate_commit"].as_str().unwrap().into(),
            candidate_tree: raw["candidate_tree"].as_str().unwrap().into(),
            report_sha256: "e".repeat(64),
            policy_manifest_sha256: native_policy::native_manifest_sha256(scope).unwrap(),
            required_exclusive_percent: 85,
            covered_lines: covered,
            measured_lines: 100
        });
        for (k, v) in native_policy::native_stage_evidence(scope, &raw["checks"], failure)
            .unwrap()
            .as_object()
            .unwrap()
        {
            raw[k] = v.clone();
        }
        let path = f
            .owner
            .delivery
            .config
            .results_root
            .join(format!("{ACTION}.json"));
        if crate::publication::durable_files::effective_uid() != 0 {
            f.owner
                .delivery
                .with_fixture_proof_files(OwnedResult(path.clone()));
        }
        write_json(&path, &raw).unwrap();
        let digest = sha256_hex(&std::fs::read(&path).unwrap());
        let mut receipt = raw.clone();
        receipt["result_version"] = json!(4);
        receipt["check_receipt_sha256"] = json!(digest);
        if changed {
            raw["workspace_line_coverage"]["covered_lines"] = json!(99);
            write_json(&path, &raw).unwrap();
        }
        let response = json!({"status":status,"receipt":receipt,"summary":"Workspace line coverage measured."});
        f.script([Ok(true), Ok(true)], [Exchange::Observe(Ok(response))]);
        let observed = f.run(30.);
        if passed {
            assert!(observed.unwrap().checks_passed);
        } else {
            assert!(!expect_failure(observed).checks_passed);
        }
        let trace = f.trace.lock().unwrap();
        let coverage: Vec<_> = trace
            .stage_evidence
            .iter()
            .filter(|e| e["phase_kind"] == "coverage")
            .collect();
        if changed {
            assert!(
                coverage.is_empty(),
                "a transport echo certified a changed protected spool"
            );
        } else {
            assert_eq!(coverage.len(), 1);
            let stage = coverage[0];
            assert_eq!(stage["logical_stage_id"], "workspace-line-coverage");
            assert_eq!(
                stage["label"],
                format!("Workspace line coverage ({covered} of 100 lines)")
            );
            assert_eq!(stage["status"], status);
            assert_eq!(stage["correlation_id"], CORRELATION);
            assert_eq!(stage["receipt_sha256"], digest);
            assert_eq!(
                stage["test_summary"]["workspace_line_coverage"],
                receipt["workspace_line_coverage"]
            );
        }
    }
}
