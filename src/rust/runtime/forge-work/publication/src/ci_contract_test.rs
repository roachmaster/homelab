use super::*;

#[test]
fn gate_references_and_scopes() {
    assert!(validate_gate_reference(&"a".repeat(64)).is_ok());
    assert!(validate_gate_reference("forge-sdlc-jenkins-v3:main").is_ok());
    assert!(validate_gate_reference("forge-sdlc-jenkins-v2:branch/feature-x").is_ok());
    assert!(validate_gate_reference("forge-sdlc-jenkins-v4:main").is_ok());
    assert!(validate_gate_reference("forge-sdlc-jenkins-v5:main").is_err());
    assert!(validate_gate_reference("forge-sdlc-jenkins-v3:branch/Bad").is_err());
    assert_eq!(scope_kind("main").unwrap(), "main");
    assert_eq!(scope_kind("detached").unwrap(), "branch");
    assert_eq!(scope_kind("branch/cache").unwrap(), "branch");
    assert!(scope_kind("branch/a..b").is_err());
    assert!(scope_kind("weird").is_err());
}

#[test]
fn plans_versions_and_protection() {
    let legacy = CiGateContractFactory::new(LEGACY_PROFILE)
        .unwrap()
        .create()
        .plan("detached")
        .unwrap();
    assert_eq!(legacy.result_version(), 1);
    assert!(legacy.coverage().is_none());
    assert_eq!(legacy.required_hosted_checks()[0][1], "Rust CI");
    let scoped = CiGateContractFactory::new(SCOPED_PROFILE)
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    assert_eq!(scoped.result_version(), 2);
    assert_eq!(scoped.required_hosted_checks()[0][0], "jenkins/main");
    let event = CiGateContractFactory::new(EVENT_PROFILE)
        .unwrap()
        .create()
        .plan("branch/x")
        .unwrap();
    assert_eq!(event.result_version(), 3);
    assert_eq!(event.checks.len(), 45);
    assert_eq!(event.scope, "branch");
    let contract = CiGateContractFactory::new(EVENT_PROFILE).unwrap().create();
    assert!(contract.protects(
        "src/resources/deploy/mission-control/sql/migrations/0031_anything.sql",
        |_| false
    ));
    assert!(contract.protects(
        "src/resources/deploy/mission-control/agent-runner/work_api.py",
        |_| false
    ));
    assert!(!contract.protects("src/main.rs", |_| false));
    assert!(CiGateContractFactory::new("v9").is_err());
}
