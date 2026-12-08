//! Step bindings for features/forge_repo_pre_ci.feature.

use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use forge_repo_tools::boot::memory::{MemoryRepoFs, MemoryRepoProcess};
use forge_repo_tools::{
    evaluate_deploy_contract_checklist, evaluate_diff_size, register_repo_tools_with,
    run_pre_ci_gate, DeployChecklistInput, DeployChecklistReport, DiffFileStat, PreCiGateInput,
    PreCiGateReport, PreCiGateVerdict, ReviewSizeBudget,
};
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::PathBuf;

const FEATURE: &str = include_str!("../features/forge_repo_pre_ci.feature");

#[derive(Default)]
struct World {
    gate_report: Option<PreCiGateReport>,
    checklist_report: Option<DeployChecklistReport>,
    diff_plan_exceeds: bool,
    diff_slice_count: usize,
}

fn valid_checklist(verify_exists: bool) -> DeployChecklistInput {
    DeployChecklistInput {
        generated_config_path: "src/resources/deploy/mission-control/portal.env".into(),
        verify_config_path_exists: verify_exists,
        expected_unauth_http_status: 401,
        restart_services: vec!["forge-api".into(), "forge-web".into()],
        entry_bridge_dependency: Some("forge-entry-bridge.service".into()),
        startup_grace_seconds: 15,
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the pre-CI gate can read repository diffs and config files",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the pre-CI gate can partition diffs against a review budget",
            |_, _| Ok(()),
        )
        .given(
            "the pre-CI gate needs valid deployment contract values",
            |_, _| Ok(()),
        )
        .given(
            "the pre-CI gate can verify the generated config file on disk",
            |_, _| Ok(()),
        )
        .when(
            "a small diff with an HTTP 401 checklist and startup grace period runs through the gate",
            |w, _| {
                let fs = MemoryRepoFs::new();
                fs.seed("/repo/src/resources/deploy/mission-control/portal.env", b"PORT=8788");
                let proc = MemoryRepoProcess::default();
                proc.push_response(0, b"10\t2\tsrc/rust/runtime/forge-work/src/queue.rs\n", b"");
                let reg = Registry::new()
                    .register(
                        register_repo_tools_with(
                            forge_repo_tools::RepoToolsConfig {
                                repo_root: PathBuf::from("/repo"),
                                rust_root: PathBuf::from("/repo/src/rust"),
                            },
                            fs,
                            proc,
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("{e:?}"))?;
                let ((), factories) = reg.into_factories();
                let svc = factories.service.create().map_err(|e| e.to_string())?;
                let report = svc
                    .run_pre_ci_gate(&PreCiGateInput {
                        base_ref: "origin/main".into(),
                        candidate_ref: "HEAD".into(),
                        budget: ReviewSizeBudget::default(),
                        checklist: Some(valid_checklist(true)),
                        run_focused_tests: false,
                    })
                    .map_err(|e| e.to_string())?;
                w.gate_report = Some(report);
                Ok(())
            },
        )
        .when(
            "a forty-three file diff exceeds the single-review budget",
            |w, _| {
                let mut stats = Vec::new();
                for i in 0..25 {
                    stats.push(DiffFileStat {
                        path: format!("src/rust/runtime/forge-work/src/f{i}.rs"),
                        added: 12,
                        deleted: 3,
                    });
                }
                for i in 0..18 {
                    stats.push(DiffFileStat {
                        path: format!("src/rust/applications/forge-portal-web/src/u{i}.rs"),
                        added: 8,
                        deleted: 1,
                    });
                }
                let plan = evaluate_diff_size(&stats, &ReviewSizeBudget::default())
                    .map_err(|e| e.to_string())?;
                w.diff_plan_exceeds = plan.needs_split;
                w.diff_slice_count = plan.slices.len();
                Ok(())
            },
        )
        .when(
            "a checklist specifies HTTP 403 or zero-second startup grace without an entry bridge",
            |w, _| {
                let mut bad = valid_checklist(false);
                bad.expected_unauth_http_status = 403;
                bad.startup_grace_seconds = 0;
                bad.entry_bridge_dependency = None;
                w.checklist_report = Some(evaluate_deploy_contract_checklist(&bad));
                Ok(())
            },
        )
        .when(
            "the target generated config path is absent from the filesystem",
            |w, _| {
                let fs = MemoryRepoFs::new();
                let proc = MemoryRepoProcess::default();
                proc.push_response(0, b"4\t1\tsrc/rust/runtime/forge-work/src/lib.rs\n", b"");
                let report = run_pre_ci_gate(
                    &fs,
                    &proc,
                    &PathBuf::from("/repo"),
                    None,
                    &PreCiGateInput {
                        base_ref: "origin/main".into(),
                        candidate_ref: "HEAD".into(),
                        budget: ReviewSizeBudget::default(),
                        checklist: Some(valid_checklist(true)),
                        run_focused_tests: false,
                    },
                )
                .map_err(|e| e.to_string())?;
                w.gate_report = Some(report);
                Ok(())
            },
        )
        .then(
            "the gate returns pass with focused crate commands",
            |w, _| {
                let report = w.gate_report.as_ref().ok_or("missing gate report")?;
                ensure(
                    report.verdict == PreCiGateVerdict::Pass,
                    format!("expected Pass, got {:?}", report.verdict),
                )?;
                ensure(
                    report.focused_packages == vec!["forge-work".to_string()],
                    format!("unexpected packages: {:?}", report.focused_packages),
                )?;
                ensure(
                    !report.focused_commands.is_empty(),
                    "expected focused test commands",
                )
            },
        )
        .then(
            "the gate returns split-required across separated area slices",
            |w, _| {
                ensure(w.diff_plan_exceeds, "expected needs_split=true")?;
                ensure(
                    w.diff_slice_count == 2,
                    format!("expected 2 slices, got {}", w.diff_slice_count),
                )
            },
        )
        .then(
            "the checklist fails closed with explicit findings",
            |w, _| {
                let r = w.checklist_report.as_ref().ok_or("missing checklist")?;
                ensure(!r.passed, "expected invalid checklist to fail")?;
                let failed_count = r.findings.iter().filter(|f| !f.passed).count();
                ensure(
                    failed_count == 3,
                    format!("expected 3 failed findings, got {failed_count}"),
                )
            },
        )
        .then(
            "the gate returns failed before running focused tests",
            |w, _| {
                let report = w.gate_report.as_ref().ok_or("missing gate report")?;
                ensure(
                    report.verdict == PreCiGateVerdict::Failed,
                    format!("expected Failed verdict, got {:?}", report.verdict),
                )?;
                ensure(
                    report.focused_tests_passed.is_none(),
                    "focused tests should not run after checklist failure",
                )
            },
        )
}

#[test]
fn forge_repo_pre_ci_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_repo_pre_ci.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 4);
}
