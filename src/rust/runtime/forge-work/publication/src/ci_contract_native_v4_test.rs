use super::*;
use serde_json::json;
#[test]
fn native_v4_plan_preserves_old_graphs_and_protects_rust_authority() {
    let old = CiGateContractFactory::new(EVENT_PROFILE)
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    let native = CiGateContractFactory::new(NATIVE_PROFILE).unwrap().create();
    let plan = native.plan("main").unwrap();
    assert_eq!(plan.result_version(), 4);
    assert_eq!(old.result_version(), 3);
    assert_eq!(plan.coverage().unwrap()["backend_suites"], json!("rust"));
    assert_eq!(old.coverage().unwrap()["backend_suites"], json!("all_four"));
    assert_eq!(plan.checks[0], old.checks[0]);
    assert_ne!(plan.checks[1], old.checks[1]);
    assert_eq!(
        plan.checks[1],
        vec![
            "/usr/bin/make",
            "test",
            "PACKAGE=forge-repo-tools",
            "FEATURES=",
            "ALL_FEATURES=0",
            "NO_DEFAULT_FEATURES=0",
        ]
    );
    // Indices 17 (test-compile) and 39 (test) are the system-node
    // slots: v3 legitimately carries PACKAGE=forge-system while v4
    // carries the retargeted PACKAGE=forge-clients (facade removal,
    // b2fa6847a). Every other check in the range must be identical,
    // and at 17/39 the PACKAGE token must be the ONLY difference.
    for idx in 2..45usize {
        if idx == 17 || idx == 39 {
            let retargeted: Vec<String> = old.checks[idx]
                .iter()
                .map(|arg| {
                    if arg == "PACKAGE=forge-system" {
                        "PACKAGE=forge-clients".to_string()
                    } else {
                        arg.clone()
                    }
                })
                .collect();
            assert_eq!(plan.checks[idx], retargeted, "check {idx} differs beyond the sanctioned PACKAGE retarget");
        } else {
            assert_eq!(plan.checks[idx], old.checks[idx], "check {idx} must be preserved across v3 -> v4");
        }
    }
    assert_ne!(plan.checks[45], old.checks[45]);
    for prefix in forge_ci_common::native_policy::NATIVE_PROTECTED_PREFIXES {
        let path = format!("{prefix}authority.rs");
        assert!(native.protects(&path, |_| false));
        assert!(crate::worker::review_job::protected_gate_path(
            &path,
            NATIVE_PROFILE
        ));
    }
    assert_eq!(plan.required_hosted_checks()[0][1], "Forge main CI v4");
}

#[test]
fn native_branch_and_detached_plans_retain_their_required_in_memory_coverage_scope() {
    let factory = CiGateContractFactory::new(forge_ci_common::native_policy::NATIVE_PROFILE)
        .unwrap()
        .create();
    for scope in ["branch/feature-codex", "detached", "main"] {
        let plan = factory.plan(scope).unwrap();
        assert_eq!(
            plan.coverage(),
            Some(forge_ci_common::native_policy::native_coverage(scope).unwrap())
        );
        assert_eq!(
            forge_ci_common::native_policy::requires_workspace_line_coverage(scope).unwrap(),
            scope != "main"
        );
    }
    assert!(forge_ci_common::native_policy::requires_workspace_line_coverage("branch").is_err());
}
