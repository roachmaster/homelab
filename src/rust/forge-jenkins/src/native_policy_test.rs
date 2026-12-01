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
            .any(|a| a.starts_with("deploy/") && a.ends_with(".py"))));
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
        "src/rust/forge-jenkins/src/native_policy.rs"
    ));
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
        "deploy/mission-control/backend-suites.py",
        "--scope",
        "main"
    ]);
    assert!(native_stage_evidence("main", &json!(altered), None).is_err());
    assert!(native_stage_evidence("main", &json!(&checks[..45]), None).is_err());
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
        "deploy/mission-control/jenkins/unit.service",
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
