use super::*;

fn config() -> ReviewValidationConfig {
    ReviewValidationConfig {
        repositories: ["homelab".to_string()].into_iter().collect(),
        required_hosted_checks: vec![json!([".github/workflows/rust.yml", "Rust CI", "check"])],
    }
}

fn job() -> Value {
    json!({
        "review_id": "11111111-1111-1111-1111-111111111111",
        "task_id": "22222222-2222-2222-2222-222222222222",
        "attempt_id": "33333333-3333-3333-3333-333333333333",
        "lease_token": "44444444-4444-4444-4444-444444444444",
        "plan_decision_id": "55555555-5555-5555-5555-555555555555",
        "project_alias": "homelab",
        "base_revision": "a".repeat(40),
        "workspace_digest": "b".repeat(64),
        "parent_result_sha256": "c".repeat(64),
        "policy": {
            "version": "forge-repair-v1",
            "max_rounds": 3,
            "max_stagnant_rounds": 2,
            "max_infrastructure_retries": 1,
        },
    })
}

#[test]
fn validate_review_accepts_a_bound_plan_job() {
    assert_eq!(validate_review(&config(), &job()), Ok(()));
}

#[test]
fn validate_review_scope_and_identity_codes() {
    let mut unscoped = job();
    unscoped.as_object_mut().unwrap().remove("plan_decision_id");
    assert_eq!(
        validate_review(&config(), &unscoped),
        Err("review_scope_not_authorized".to_string())
    );
    let mut bad_uuid = job();
    bad_uuid["review_id"] = json!("not-a-uuid");
    assert_eq!(
        validate_review(&config(), &bad_uuid),
        Err("invalid_publication_identity".to_string())
    );
    let mut missing = job();
    missing.as_object_mut().unwrap().remove("task_id");
    assert_eq!(
        validate_review(&config(), &missing),
        Err("invalid_review_lease".to_string())
    );
}

#[test]
fn validate_review_gate_policy_change() {
    let mut changed = job();
    changed["policy"]["required_hosted_checks"] = json!(["other-check"]);
    assert_eq!(
        validate_review(&config(), &changed),
        Err("review_gate_policy_changed".to_string())
    );
}

#[test]
fn hosted_deadline_requires_utc() {
    let mut hosted = job();
    hosted["hosted_deadline_at"] = json!("2026-11-27T12:00:00Z");
    assert!(hosted_deadline(&hosted).is_ok());
    hosted["hosted_deadline_at"] = json!("2026-11-27T12:00:00+01:00");
    assert_eq!(
        hosted_deadline(&hosted),
        Err("invalid_hosted_deadline".to_string())
    );
    hosted["hosted_deadline_at"] = json!("2026-02-30T12:00:00Z");
    assert_eq!(
        hosted_deadline(&hosted),
        Err("invalid_hosted_deadline".to_string())
    );
}

#[test]
fn protected_gate_paths() {
    assert!(protected_gate_path("src/lib/Makefile", LEGACY_PROFILE));
    assert!(protected_gate_path("tests/test_app.py", LEGACY_PROFILE));
    assert!(protected_gate_path(
        "src/resources/deploy/mission-control/agent-runner/work_ci_contract.py",
        LEGACY_PROFILE
    ));
    assert!(!protected_gate_path(
        "src/resources/deploy/mission-control/agent-runner/work_store.py",
        LEGACY_PROFILE
    ));
    assert!(protected_gate_path(
        "src/resources/deploy/mission-control/agent-runner/work_store.py",
        SCOPED_PROFILE
    ));
    assert!(protected_gate_path(
        "src/resources/deploy/mission-control/agent-runner/work_worker.py",
        EVENT_PROFILE
    ));
    for path in [
        "src/rust/forge-work/src/lib.rs",
        "src/rust/runtime/forge-work/src/lib.rs",
    ] {
        assert!(!protected_gate_path(path, EVENT_PROFILE), "{path}");
    }
}

#[test]
fn event_observation_and_used() {
    let mut event_job = job();
    event_job["retry_policy"] = json!("event-v1");
    event_job["round"] = json!(2);
    event_job["retry_events"] = json!([
        {"kind": "verification", "phase_id": "verification", "used": 5}
    ]);
    let observation =
        event_observation(&event_job, None, Some(&json!({})), true).expect("event-v1 jobs observe");
    assert_eq!(observation["failure_kind"], json!("verification"));
    assert_eq!(event_used(&event_job, Some(&observation)), Ok(5));
    assert_eq!(event_used(&event_job, None), Ok(2));
    let legacy = job();
    assert!(event_observation(&legacy, None, Some(&json!({})), true).is_none());
}
