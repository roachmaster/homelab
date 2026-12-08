use super::*;
use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};
use serde_json::json;

fn valid_checklist() -> DeployChecklistInput {
    DeployChecklistInput {
        generated_config_path: "src/resources/deploy/mission-control/portal.env".into(),
        verify_config_path_exists: false,
        expected_unauth_http_status: 401,
        restart_services: vec!["forge-api".into(), "forge-web".into()],
        entry_bridge_dependency: Some("forge-entry-bridge.service".into()),
        startup_grace_seconds: 15,
    }
}

#[test]
fn oversized_diff_triggers_split_into_area_slices() {
    let mut numstat = String::new();
    for i in 0..25 {
        numstat.push_str(&format!("10\t2\tsrc/rust/runtime/forge-work/src/f{i}.rs\n"));
    }
    for i in 0..18 {
        numstat.push_str(&format!("5\t1\tsrc/rust/ui/forge-ui/src/u{i}.rs\n"));
    }
    let stats = parse_git_numstat(&numstat).unwrap();
    let plan = evaluate_diff_size(&stats, &ReviewSizeBudget::default()).unwrap();
    assert_eq!(plan.total_files, 43);
    assert!(plan.needs_split);
    assert_eq!(plan.slices.len(), 2);
    assert_eq!(plan.slices[0].area, "crate:forge-ui");
    assert!(!plan.slices[0].exceeds_single_slice_budget);
    assert_eq!(plan.slices[1].area, "crate:forge-work");
    assert!(plan.slices[1].exceeds_single_slice_budget);
}

#[test]
fn deploy_contract_checklist_rejects_every_postmortem_mistake() {
    assert!(evaluate_deploy_contract_checklist(&valid_checklist()).passed);

    let mut wrong_status = valid_checklist();
    wrong_status.expected_unauth_http_status = 403;
    let r = evaluate_deploy_contract_checklist(&wrong_status);
    assert!(!r.passed);
    assert!(r
        .findings
        .iter()
        .any(|f| f.check_id == "http_401_not_403" && !f.passed));

    let mut zero_grace = valid_checklist();
    zero_grace.startup_grace_seconds = 0;
    let r = evaluate_deploy_contract_checklist(&zero_grace);
    assert!(!r.passed);
    assert!(r
        .findings
        .iter()
        .any(|f| f.check_id == "startup_grace_period" && !f.passed));

    let mut missing_bridge = valid_checklist();
    missing_bridge.entry_bridge_dependency = None;
    let r = evaluate_deploy_contract_checklist(&missing_bridge);
    assert!(!r.passed);
    assert!(r
        .findings
        .iter()
        .any(|f| f.check_id == "entry_bridge_restart_dep" && !f.passed));

    let mut empty_cfg = valid_checklist();
    empty_cfg.generated_config_path = " ".into();
    let r = evaluate_deploy_contract_checklist(&empty_cfg);
    assert!(!r.passed);
    assert!(r
        .findings
        .iter()
        .any(|f| f.check_id == "config_path_present" && !f.passed));
}

#[test]
fn pre_ci_gate_plans_focused_tests_and_fails_on_missing_config_or_test_error() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let numstat = b"12\t4\tsrc/rust/runtime/forge-work/src/queue.rs\n";

    // Case 1: missing generated config fails closed when verify_config_path_exists=true.
    proc.push_response(0, numstat, b"");
    let mut chk = valid_checklist();
    chk.verify_config_path_exists = true;
    let input = PreCiGateInput {
        base_ref: "origin/main".into(),
        candidate_ref: "HEAD".into(),
        budget: ReviewSizeBudget::default(),
        checklist: Some(chk.clone()),
        run_focused_tests: false,
    };
    let report = run_pre_ci_gate(&fs, &proc, Path::new("/repo"), None, &input).unwrap();
    assert_eq!(report.verdict, PreCiGateVerdict::Failed);
    assert!(!report.checklist.as_ref().unwrap().passed);

    // Case 2: seed config file, include AST graph with 1-hop dependent, run focused tests -> Pass.
    fs.seed(
        "/repo/src/resources/deploy/mission-control/portal.env",
        b"BIND=127.0.0.1",
    );
    let graph = json!({
        "format_version": 1,
        "complete": true,
        "global_files": {},
        "modules": [
            {"id": "crate:forge-work", "kind": "rust_crate", "path": "src/rust/runtime/forge-work", "portal_member": false, "files": [{"path": "src/rust/runtime/forge-work/src/queue.rs", "sha256": "1"}]},
            {"id": "crate:forge-host", "kind": "rust_crate", "path": "src/rust/infrastructure/forge-host", "portal_member": false, "files": [{"path": "src/rust/infrastructure/forge-host/src/lib.rs", "sha256": "2"}]}
        ],
        "edges": [{"from": "crate:forge-host", "to": "crate:forge-work", "kind": "normal"}]
    });
    proc.push_response(0, numstat, b"");
    proc.push_response(0, b"test ok", b"");
    proc.push_response(0, b"test ok", b"");
    let mut run_input = input.clone();
    run_input.run_focused_tests = true;
    let ok_report =
        run_pre_ci_gate(&fs, &proc, Path::new("/repo"), Some(&graph), &run_input).unwrap();
    assert_eq!(ok_report.verdict, PreCiGateVerdict::Pass);
    assert_eq!(
        ok_report.focused_packages,
        vec!["forge-host".to_string(), "forge-work".to_string()]
    );
    assert_eq!(ok_report.focused_tests_passed, Some(true));

    // Case 3: focused test failure turns verdict Failed.
    proc.push_response(0, numstat, b"");
    proc.push_response(101, b"", b"assertion failed");
    let fail_report = run_pre_ci_gate(&fs, &proc, Path::new("/repo"), None, &run_input).unwrap();
    assert_eq!(fail_report.verdict, PreCiGateVerdict::Failed);
    assert_eq!(fail_report.focused_tests_passed, Some(false));
}
