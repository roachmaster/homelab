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
