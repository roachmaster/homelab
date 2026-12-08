use super::*;
#[test]
fn native_scopes_and_backend_coverage_are_closed() {
    for (scope, count, tail) in [
        ("main", 46, "SCOPE=main"),
        ("detached", 45, "SCOPE=branch"),
        ("branch/feature-codex", 45, "SCOPE=branch"),
    ] {
        let p = native_phases_for_scope(scope).unwrap();
        assert_eq!(p.len(), count);
        assert_eq!(
            p.last().unwrap().argv,
            vec!["/usr/bin/make", "backend-suites", tail]
        );
        assert_eq!(
            native_gate_contract(scope).unwrap(),
            format!("{NATIVE_PROFILE}:{scope}")
        );
        assert!(!p.iter().any(|x| x
            .argv
            .iter()
            .any(|a| a.starts_with("src/resources/deploy/") && a.ends_with(".py"))));
    }
    for bad in [
        "",
        "feature/codex",
        "branch/Bad",
        "branch/a..b",
        "branch/a;id",
        "main:extra",
    ] {
        assert!(native_phases_for_scope(bad).is_err());
    }
    assert!(native_protects("src/rust/forge-ci-verifier/src/host.rs"));
    assert!(native_protects(
        "src/rust/control-plane/forge-ci/src/verifier/host/lifecycle.rs"
    ));
    for path in [
        "src/rust/forge-ci-common/src/native_policy.rs",
        "src/rust/runtime/forge-ci-common/src/native_policy.rs",
        "src/rust/ci/forge-ci-common/src/native_policy.rs",
        "src/rust/ci/forge-ci/src/verifier/host/lifecycle.rs",
        "src/rust/forge-postgres/src/lib.rs",
        "src/rust/runtime/forge-postgres/src/lib.rs",
    ] {
        assert!(native_protects(path), "unprotected {path}");
    }
}
#[test]
fn stage_evidence_cannot_substitute_legacy_backend_or_skip_checks() {
    let phases = native_phases_for_scope("main").unwrap();
    let checks: Vec<Value> = phases
        .iter()
        .enumerate()
        .map(|(index, p)| json!({"index":index,"argv":p.argv,"returncode":0}))
        .collect();
    let evidence = native_stage_evidence("main", &json!(checks), None).unwrap();
    assert!(evidence["failure_kind"].is_null());
    let mut altered = checks.clone();
    altered.last_mut().unwrap()["argv"] = json!([
        "/usr/bin/python3",
        "-B",
        "src/resources/deploy/mission-control/backend-suites.py",
        "--scope",
        "main"
    ]);
    assert!(native_stage_evidence("main", &json!(altered), None).is_err());
    assert!(native_stage_evidence("main", &json!(&checks[..45]), None).is_err());
}

fn executed_checks(phases: &[NativeCiPhase]) -> Vec<Value> {
    phases
        .iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect()
}

#[test]
fn stage_failure_preserves_the_execution_prefix_and_only_completed_gate_kinds() {
    let scope = "branch/feature-codex";
    let phases = native_phases_for_scope(scope).unwrap();
    let failed = phases
        .iter()
        .position(|phase| phase.kind == "compilation")
        .unwrap();
    let mut checks = executed_checks(&phases[..=failed]);
    checks[failed]["returncode"] = json!(71);

    let evidence = native_stage_evidence(scope, &json!(checks), Some("phase_failed")).unwrap();
    assert_eq!(evidence["failure_kind"], "compilation");
    assert_eq!(evidence["passed_kinds"], json!(["formatting"]));
    let records = evidence["phase_results"].as_array().unwrap();
    assert_eq!(records.len(), failed + 1);
    assert_eq!(
        records[failed],
        json!({
            "index": failed,
            "phase_id": phases[failed].phase_id,
            "kind": "compilation",
            "argv": phases[failed].argv,
            "returncode": 71,
        })
    );
    assert!(native_stage_evidence(scope, &json!(checks), None).is_err());
}

#[test]
fn stage_retry_classifies_timeouts_and_infrastructure_failures_without_test_credit() {
    let phases = native_phases_for_scope("detached").unwrap();
    let mut checks = executed_checks(&phases[..1]);
    for (returncode, reason) in [
        (124, "phase_failed"),
        (-15, "phase_failed"),
        (1, "gate_manifest_mismatch"),
        (1, "verification_unavailable"),
        (1, "deadline_exceeded"),
        (1, "cancelled_or_timed_out"),
    ] {
        checks[0]["returncode"] = json!(returncode);
        let evidence = native_stage_evidence("detached", &json!(checks), Some(reason)).unwrap();
        assert_eq!(evidence["failure_kind"], "infrastructure", "{reason}");
        assert_eq!(evidence["passed_kinds"], json!([]));
        assert_eq!(evidence["phase_results"][0]["returncode"], returncode);
    }
}

#[test]
fn source_drift_revokes_all_pass_credit_and_preserves_audit_records() {
    let phases = native_phases_for_scope("main").unwrap();
    let checks = json!(executed_checks(&phases));
    let passed = native_stage_evidence("main", &checks, None).unwrap();
    let invalid =
        native_stage_evidence("main", &checks, Some("source_changed_during_checks")).unwrap();
    assert!(!passed["passed_kinds"].as_array().unwrap().is_empty());
    assert_eq!(invalid["failure_kind"], "verification");
    assert_eq!(invalid["passed_kinds"], json!([]));
    assert_eq!(invalid["phase_results"], passed["phase_results"]);
    assert!(native_stage_evidence("main", &checks, Some("")).is_err());
}

#[test]
fn stage_evidence_rejects_rows_after_failure_and_cross_scope_receipts() {
    let phases = native_phases_for_scope("detached").unwrap();
    let checks = json!(executed_checks(&phases));
    assert!(native_stage_evidence("main", &checks, Some("phase_failed")).is_err());
    for (field, value) in [
        ("index", json!(false)),
        ("returncode", json!(-256)),
        ("returncode", json!(1)),
    ] {
        let mut changed = checks.clone();
        changed[0][field] = value;
        assert!(
            native_stage_evidence("detached", &changed, Some("phase_failed")).is_err(),
            "{field} accepted before later execution"
        );
    }
    assert!(native_stage_evidence("detached", &json!({"checks": checks}), None).is_err());
}
#[test]
fn all_common_build_and_ci_protection_conventions_are_retained() {
    for path in [
        ".github/workflows/ci.yml",
        "app/.cargo/config.toml",
        "app/tests/check.rs",
        "nested/.config/config.json",
        "src/example/Cargo.toml",
        "src/example/build.rs",
        "src/example/test_security.rs",
        "src/rust/forge-portal-release-actor/src/actor/mod.rs",
        "src/rust/control-plane/forge-host/src/portal_release_actor/actor/mod.rs",
        "src/rust/control-plane/forge-host/src/lib.rs",
        "src/rust/infrastructure/forge-host/src/lib.rs",
        "src/rust/infrastructure/forge-host/src/portal_release_actor/actor/mod.rs",
        "src/rust/workspaces.yaml",
        "src/resources/deploy/mission-control/jenkins/unit.service",
    ] {
        assert!(native_protects(path), "unprotected {path}");
    }
    assert!(!native_protects("src/rust/forge-ide-ui/src/page.rs"));
}

#[test]
fn native_v4_phases_have_zero_python_and_align_script_tests_to_rust() {
    for scope in ["main", "detached", "branch/feature-agy"] {
        let phases = native_phases_for_scope(scope).unwrap();
        assert_eq!(phases[1].phase_id, "script-tests");
        assert_eq!(
            phases[1].argv,
            vec![
                "/usr/bin/make",
                "test",
                "PACKAGE=forge-repo-tools",
                "FEATURES=",
                "ALL_FEATURES=0",
                "NO_DEFAULT_FEATURES=0",
            ]
        );
        for phase in &phases {
            for arg in &phase.argv {
                let lower = arg.to_ascii_lowercase();
                assert!(
                    !lower.contains("python")
                        && !lower.contains("unittest")
                        && !lower.ends_with(".py"),
                    "stale python test reference `{arg}` in phase `{}` for `{scope}`",
                    phase.phase_id
                );
            }
        }
    }
    let main_hash = native_manifest_sha256("main").unwrap();
    let branch_hash = native_manifest_sha256("branch/feature-agy").unwrap();
    assert_eq!(main_hash.len(), 64);
    assert_eq!(branch_hash.len(), 64);
    assert_ne!(main_hash, branch_hash);
    assert_eq!(main_hash, native_manifest_sha256("main").unwrap());
}
