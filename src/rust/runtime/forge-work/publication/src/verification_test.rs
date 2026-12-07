use super::*;

fn commands() -> Vec<Vec<String>> {
    vec![
        vec!["/usr/bin/make".to_string(), "ci".to_string()],
        vec!["/usr/bin/make".to_string(), "ui-qa".to_string()],
    ]
}

#[test]
fn check_ids_and_manifest() {
    assert_eq!(check_id(&commands()[0], 0), "make-ci");
    assert_eq!(check_id(&commands()[1], 1), "browser-acceptance");
    assert_eq!(
        check_id(
            &["src/resources/deploy/mission-control/agent-runner".to_string()],
            4
        ),
        "agent-runner-tests"
    );
    assert_eq!(check_id(&["x".to_string()], 2), "fixed-check-3");
    let digest = gate_manifest_sha256(
        &json!([["/usr/bin/make", "ci"]]),
        &default_required_hosted_checks(),
        None,
    );
    assert_eq!(digest.len(), 64);
}

#[test]
fn metadata_feed_assembles_lines_across_chunks() {
    let mut metadata = VerificationMetadata::new(3);
    metadata.feed("stdout", b"FORGE_CHECK_START ");
    metadata.feed("stdout", b"2\nFORGE_VERIFIER_TOOLCHAIN rustc 1.89\n");
    metadata.feed("stderr", b"FORGE_CHECK_START 1\n");
    assert_eq!(metadata.active_index, Some(1));
    assert_eq!(metadata.toolchain.as_deref(), Some("rustc 1.89"));
    // An overlong line is discarded, markers inside it ignored.
    let mut metadata = VerificationMetadata::new(3);
    let mut blob = vec![b'x'; 300];
    blob.extend_from_slice(b"\nFORGE_CHECK_START 2\n");
    metadata.feed("stdout", &blob);
    assert_eq!(metadata.active_index, Some(2));
}

#[test]
fn projection_pass_and_failure_shapes() {
    let report = project_verification(&commands(), None, 0, b"", "d", true, None);
    assert!(report.checks_passed);
    assert_eq!(report.checks[0]["status"], json!("passed"));
    let output = b"FORGE_CHECK_START 1\nerror[E0308]: mismatched types\n --> src/main.rs:4:2\n";
    let report = project_verification(
        &commands(),
        Some("verification_failed"),
        1,
        output,
        "d",
        true,
        None,
    );
    assert!(!report.checks_passed);
    assert_eq!(report.category, "source");
    assert_eq!(report.checks[0]["status"], json!("failed"));
    assert_eq!(report.checks[1]["status"], json!("failed"));
    let finding = &report.findings[0];
    assert_eq!(finding["diagnostic_code"], json!("E0308"));
    assert_eq!(finding["path"], json!("src/main.rs"));
    assert!(finding["finding_id"]
        .as_str()
        .unwrap()
        .starts_with("finding-"));
    // A missing cleanup witness is infrastructure by itself.
    let report = project_verification(&commands(), None, 1, b"", "d", false, None);
    assert_eq!(report.category, "infrastructure");
}

#[test]
fn protected_observation_binds_to_stage_evidence() {
    let phases = crate::publication::ci_phases::event_phases_for_scope("feature/x");
    let checks: Vec<Value> = phases
        .iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect();
    let evidence = crate::publication::ci_phases::event_stage_evidence(
        "feature/x",
        &Value::Array(checks.clone()),
        None,
    )
    .unwrap();
    let mut receipt = json!({
        "cleanup_confirmed": true,
        "verification_profile": "forge-sdlc-jenkins-v3",
        "result_version": 3,
        "checks": checks,
        "failure": null,
    });
    for key in ["failure_kind", "passed_kinds", "phase_results"] {
        receipt[key] = evidence[key].clone();
    }
    let digest = "a".repeat(64);
    let observation = protected_retry_observation(
        "forge-sdlc-jenkins-v3",
        "feature/x",
        Some(&receipt),
        Some(&digest),
    )
    .unwrap()
    .unwrap();
    assert_eq!(observation["phase_id"], json!(""));
    assert_eq!(
        observation["passed_phase_ids"].as_array().unwrap().len(),
        phases.len()
    );
    // A non-v3 profile never observes.
    assert!(
        protected_retry_observation("legacy", "feature/x", None, None)
            .unwrap()
            .is_none()
    );
    // A tampered stage record is refused.
    let mut bad = receipt.clone();
    bad["failure_kind"] = json!("tests");
    assert!(protected_retry_observation(
        "forge-sdlc-jenkins-v3",
        "feature/x",
        Some(&bad),
        Some(&digest)
    )
    .is_err());
}

#[test]
fn native_retry_binds_the_exact_source_even_when_two_branches_have_identical_gates() {
    use forge_ci_common::native_policy;
    let scope = "branch/feature-codex";
    let checks = native_policy::native_phases_for_scope(scope)
        .unwrap()
        .iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect::<Vec<_>>();
    let mut receipt = native_policy::native_stage_evidence(scope, &json!(checks), None).unwrap();
    receipt["cleanup_confirmed"] = json!(true);
    receipt["verification_profile"] = json!(native_policy::NATIVE_PROFILE);
    receipt["version"] = json!(4);
    receipt["checks"] = json!(checks);
    receipt["branch_scope"] = json!(scope);
    let digest = "d".repeat(64);
    let observe = |wanted: &str, r: &Value| {
        protected_retry_observation(
            native_policy::NATIVE_PROFILE,
            wanted,
            Some(r),
            Some(&digest),
        )
    };
    let accepted = observe(scope, &receipt).unwrap().unwrap();
    assert_eq!(
        accepted["passed_phase_ids"].as_array().unwrap().len(),
        checks.len()
    );
    for wrong in ["branch/feature-grok", "branch", "main"] {
        assert!(observe(wrong, &receipt).is_err());
    }
    receipt.as_object_mut().unwrap().remove("branch_scope");
    assert!(observe(scope, &receipt).is_err());
}
