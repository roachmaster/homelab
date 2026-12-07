//! Exercise the installed measurement coordinator with scripted process results and exact retained bytes.
use super::super::workspace_measurement::{collect, counts, inspect_summary};
use crate::verifier::filesystem::digest;
use crate::verifier::source::SealedSource;
use crate::verifier::{ActionRequest, ExecutionResult};
use forge_ci_common::workspace_coverage::WorkspaceCoverage;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

fn layout() -> SealedSource {
    SealedSource {
        paths: vec!["src/rust/pkg/src/lib.rs".into()],
        source: "/sealed".into(),
        target: "/target".into(),
        package_targets: "/package-targets".into(),
        environment: BTreeMap::new(),
    }
}

fn request() -> ActionRequest {
    ActionRequest {
        version: 4,
        action_id: "166111ec-a95b-4290-885f-ae9af3276987".into(),
        workflow_id: "97dabaeb-9cff-4ec7-89f9-b6865576b649".into(),
        project_alias: "homelab".into(),
        candidate_commit: "a".repeat(40),
        candidate_tree: "b".repeat(40),
        expected_main: "c".repeat(40),
        gate_manifest_sha256: "e".repeat(64),
        bundle_sha256: "f".repeat(64),
        verification_profile: forge_ci_common::native_policy::NATIVE_PROFILE.into(),
        correlation_id: "c956b658-7a82-40d1-bc02-f80203ecf817".into(),
        branch_scope: "branch/feature-codex".into(),
    }
}

fn summary(hit: u64) -> Value {
    let lines = json!({"count":100000,"covered":hit,"percent":100.0});
    json!({"type":"llvm.coverage.json.export","version":"3.1.0",
        "cargo_llvm_cov":{"version":"0.9.2","manifest_path":"/sealed/src/rust/Cargo.toml"},
        "data":[{"totals":{"lines":lines},"files":[{"filename":"/sealed/src/rust/pkg/src/lib.rs","summary":{"lines":lines}}]}]})
}

fn run(hit: u64) -> Result<(WorkspaceCoverage, Vec<u8>), String> {
    let mut observed = Vec::new();
    let mut stored = Vec::new();
    let bytes = serde_json::to_vec(&summary(hit)).unwrap();
    let proof = collect(
        &request(),
        &layout(),
        |phase, name, args| {
            observed.push(name.to_owned());
            if phase < 2 {
                assert_eq!(
                    args,
                    [
                        "--workspace",
                        "--offline",
                        "--locked",
                        "--jobs",
                        "4",
                        "--no-report"
                    ]
                );
                Ok(ExecutionResult {
                    code: 0,
                    interrupted: false,
                    stdout: summary(100000).to_string().into_bytes(),
                })
            } else {
                assert_eq!(args, ["report", "--json", "--summary-only"]);
                Ok(ExecutionResult {
                    code: 0,
                    interrupted: false,
                    stdout: bytes.clone(),
                })
            }
        },
        |hash, raw| {
            assert_eq!(hash, digest(&bytes));
            stored.extend_from_slice(raw);
            Ok(())
        },
    )?;
    assert_eq!(observed, ["prebuild", "test", "report"]);
    assert_eq!(stored, bytes);
    Ok((proof, stored))
}

#[derive(Default)]
struct World {
    results: Vec<(WorkspaceCoverage, Vec<u8>)>,
}

#[test]
fn branch_measurement_records_the_exact_shortfall_and_prevents_merge_eligibility() {
    let steps = Steps::<World>::new()
        .given("Forge can measure coverage across the workspace's own executable Rust source lines using the branch test suites", |_,_| Ok(()))
        .when("the required checks pass but coverage is exactly 85 percent or lower", |w,_| {
            for count in [85000,84999] {w.results.push(run(count)?);}
            Ok(())
        })
        .then("the receipt reports the measured coverage and the unmet threshold", |w,_| {
            ensure(w.results.len()==2,"missing measurements")?;
            for ((proof,bytes),hit) in w.results.iter().zip([85000,84999]) {
                ensure(proof.required_exclusive_percent == 85 && proof.covered_lines==hit && proof.measured_lines==100000 && proof.report_sha256==digest(bytes),
                    "protected counts disagree with the retained LLVM report")?;
                ensure(!proof.qualifies(&proof.action_id,&proof.candidate_commit,&proof.candidate_tree),"rounded gate passed")?;
            }
            Ok(())
        })
        .then("the candidate is ineligible for merge", |w,_| {
            let action=request();
            for (proof,_) in &w.results {
                let receipt=json!({"action_id":action.action_id,"candidate_commit":action.candidate_commit,
                    "candidate_tree":action.candidate_tree,"branch_scope":action.branch_scope,"workspace_line_coverage":proof});
                ensure(!forge_ci_common::workspace_coverage::qualifying_receipt(&receipt),"publication accepted an insufficient ratio")?;
            }
            Ok(())
        });
    let title = "Coverage must be strictly greater than 85 percent";
    assert_eq!(
        verify_scenarios(
            include_str!(
                "../../../../../../authoring/forge-scene/features/forge_pipeline_branch_verification.feature"
            ),
            &steps,
            &[title]
        )
        .unwrap()
        .scenarios,
        1
    );
}

#[test]
fn malformed_foreign_and_inconsistent_reports_never_supply_counts() {
    let base = summary(85001);
    let check = |v: &Value| {
        inspect_summary(
            &serde_json::to_vec(v).unwrap(),
            &layout().source,
            &layout().paths,
        )
    };
    assert_eq!(check(&base).unwrap(), (85001, 100000));
    for (pointer, replacement) in [
        (
            "/cargo_llvm_cov/manifest_path",
            json!("/other/src/rust/Cargo.toml"),
        ),
        ("/cargo_llvm_cov/version", json!("0.8")),
        (
            "/data/0/files/0/filename",
            json!("/sealed/src/rust/untracked.rs"),
        ),
        (
            "/data/0/files/0/filename",
            json!("/sealed/src/rust/../untracked.rs"),
        ),
        ("/data/0/totals/lines/count", json!(10)),
        ("/data/0/files/0/summary/lines/covered", json!(100001)),
        ("/data/0/files", json!([])),
        ("/data", json!([{}, {}])),
    ] {
        let mut sample = base.clone();
        *sample.pointer_mut(pointer).unwrap() = replacement;
        assert!(check(&sample).is_err(), "{pointer}");
    }
    let mut alias = base.clone();
    alias["data"][0]["files"][0]["filename"] = json!("/sealed/src/rust/pkg/src/oauth/../lib.rs");
    assert_eq!(check(&alias).unwrap(), (85001, 100000));
    let mut overlap = alias.clone();
    overlap["data"][0]["files"]
        .as_array_mut()
        .unwrap()
        .push(base["data"][0]["files"][0].clone());
    // The arithmetic alone would agree, but the same physical source counts once.
    overlap["data"][0]["totals"]["lines"] = json!({"covered":170002,"count":200000});
    assert!(check(&overlap).is_err());
    alias["data"][0]["files"][0]["filename"] = json!("/sealed/src/rust/../rust/pkg/src/lib.rs");
    assert!(check(&alias).is_err());
    let mut duplicate = base.clone();
    duplicate["data"][0]["files"]
        .as_array_mut()
        .unwrap()
        .push(base["data"][0]["files"][0].clone());
    assert!(check(&duplicate).is_err());
    assert!(inspect_summary(
        br#"{"type":"x","type":"y"}"#,
        &layout().source,
        &layout().paths
    )
    .is_err());
}

#[test]
fn stopped_collection_report_failure_and_failed_retention_issue_no_proof() {
    for fail in [0, 1, 2, 3] {
        let mut stages = Vec::new();
        let result = collect(
            &request(),
            &layout(),
            |phase, _, _| {
                stages.push(phase);
                Ok(ExecutionResult {
                    code: if phase == fail { 1 } else { 0 },
                    interrupted: phase == fail,
                    stdout: summary(100000).to_string().into_bytes(),
                })
            },
            |_, _| {
                assert_eq!(fail, 3);
                Err("protected storage full".into())
            },
        );
        assert!(result.is_err());
        assert_eq!(stages.len(), (fail + 1).min(3));
    }
    let (proof, _) = run(85001).unwrap();
    assert!(proof.qualifies(
        &request().action_id,
        &request().candidate_commit,
        &request().candidate_tree
    ));
}

/// A real two-file cargo-llvm-cov 0.9.2 export. Only its source prefix is
/// normalized. Run the same check on the full retained export when supplied.
#[test]
fn retained_real_workspace_report_preserves_its_exact_line_denominator() {
    let fixture = include_bytes!("../../tests/fixtures/retained-llvm-summary.json");
    let inventory = [
        "src/rust/src/lib.rs".to_owned(),
        "src/rust/src/second.rs".to_owned(),
    ];
    assert_eq!(
        inspect_summary(fixture, Path::new("/sealed"), &inventory).unwrap(),
        (7, 8)
    );
    assert!(inspect_summary(fixture, Path::new("/sealed"), &inventory[..1]).is_err());
    match (
        std::env::var_os("FORGE_COVERAGE_SUMMARY"),
        std::env::var_os("FORGE_COVERAGE_PATHS"),
    ) {
        (None, None) => (),
        (Some(summary), Some(paths)) => {
            let raw = std::fs::read(summary).unwrap();
            let inventory = std::fs::read_to_string(paths)
                .unwrap()
                .split_terminator('\0')
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let report: Value = serde_json::from_slice(&raw).unwrap();
            let manifest = Path::new(report["cargo_llvm_cov"]["manifest_path"].as_str().unwrap());
            let source = manifest.ancestors().nth(3).unwrap();
            assert_eq!(
                inspect_summary(&raw, source, &inventory).unwrap(),
                counts(&report["data"][0]["totals"]["lines"]).unwrap()
            );
        }
        _ => panic!(
            "retained workspace replay requires both the LLVM summary and Git source inventory"
        ),
    }
}
