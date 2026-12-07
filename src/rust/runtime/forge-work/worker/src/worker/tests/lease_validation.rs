use super::super::*;
use super::fixture::lease;

#[test]
fn valid_lease_passes() {
    assert!(validate_lease(&lease()).is_ok());
}

#[test]
fn noncanonical_identity_fails() {
    let mut value = lease();
    value.task_id = "11111111-1111-1111-1111-11111111111A".to_string();
    assert!(validate_lease(&value).is_err());
}

#[test]
fn unbound_feedback_digest_fails() {
    let mut value = lease();
    value.feedback_sha256 = Some("b".repeat(64));
    assert!(validate_lease(&value).is_err());
}

#[test]
fn peer_review_authority_requires_review_mode_and_digest() {
    let mut value = lease();
    value.workflow_id = Some("55555555-5555-5555-5555-555555555555".to_string());
    value.workflow_review_id = Some("66666666-6666-6666-6666-666666666666".to_string());
    assert!(validate_lease(&value).is_err());
    value.mode = "review".to_string();
    value.review_target_sha256 = Some("c".repeat(64));
    assert!(validate_lease(&value).is_ok());
}

#[test]
fn linked_repair_requires_candidate_at_base() {
    let mut value = lease();
    value.parent_task_id = Some("77777777-7777-7777-7777-777777777777".to_string());
    assert!(validate_lease(&value).is_err());
    value.repair_source_review_id = Some("88888888-8888-8888-8888-888888888888".to_string());
    value.feedback_id = Some("99999999-9999-9999-9999-999999999999".to_string());
    value.feedback_sha256 = Some("d".repeat(64));
    value.repair_candidate_commit = Some(value.base_revision.clone());
    assert!(validate_lease(&value).is_ok());
}

#[test]
fn workflow_lineage_requires_its_own_approved_implementation_authority() {
    let mut value = lease();
    value.parent_task_id = Some("77777777-7777-7777-7777-777777777777".into());
    value.workflow_id = Some("55555555-5555-5555-5555-555555555555".into());
    value.mode = "plan".into();
    assert!(validate_lease(&value).is_ok());
    value.mode = "implement".into();
    assert!(validate_lease(&value).is_err());
    value.plan_decision_id = Some("66666666-6666-6666-6666-666666666666".into());
    assert!(validate_lease(&value).is_ok());
    value.plan_decision_id = None;
    value.scope_plan_decision_id = Some("66666666-6666-6666-6666-666666666666".into());
    assert!(validate_lease(&value).is_ok());
    value.parent_task_id = Some(value.task_id.clone());
    assert!(validate_lease(&value).is_err());
    value.parent_task_id = Some("77777777-7777-7777-7777-777777777777".into());
    value.workflow_id = None;
    assert!(validate_lease(&value).is_err());
    value.workflow_id = Some("55555555-5555-5555-5555-555555555555".into());
    value.mode = "review".into();
    assert!(validate_lease(&value).is_err());
    value.mode = "plan".into();
    value.feedback_id = Some("99999999-9999-9999-9999-999999999999".into());
    value.feedback_sha256 = Some("d".repeat(64));
    assert!(validate_lease(&value).is_err());
    value.mode = "implement".into();
    assert!(validate_lease(&value).is_ok());
    value.repair_candidate_commit = Some(value.base_revision.clone());
    assert!(validate_lease(&value).is_err());
}

#[test]
fn approved_plan_drops_only_its_own_legacy_direction() {
    let mut lease = lease();
    lease.plan_decision_id = Some("66666666-6666-6666-6666-666666666666".into());
    lease.resume_attempt_id = Some("77777777-7777-7777-7777-777777777777".into());
    let mut context = crate::worker::contexts::ReviewContext {
        content: vec![],
        sha256: String::new(),
        feedback_id: None,
        finding_ids: vec![],
        legacy_resume_note: "Plan only".into(),
        build: None,
        author_handoff: None,
    };
    let plan = serde_json::json!({"decision_id":lease.plan_decision_id,"decision":"resume","plan_attempt_id":lease.resume_attempt_id});
    assert!(
        crate::worker::contexts::current_phase_context(&lease, Some(&context), Some(&plan))
            .is_none()
    );
    assert!(crate::worker::contexts::current_phase_context(&lease, Some(&context), None).is_some());
    for key in ["decision_id", "decision", "plan_attempt_id"] {
        let mut changed = plan.clone();
        changed[key] = serde_json::json!("other");
        assert!(crate::worker::contexts::current_phase_context(
            &lease,
            Some(&context),
            Some(&changed)
        )
        .is_some());
    }
    lease.mode = "plan".into();
    assert!(
        crate::worker::contexts::current_phase_context(&lease, Some(&context), Some(&plan))
            .is_some()
    );
    lease.mode = "implement".into();
    context.feedback_id = Some("88888888-8888-8888-8888-888888888888".into());
    assert!(
        crate::worker::contexts::current_phase_context(&lease, Some(&context), Some(&plan))
            .is_some()
    );
    context.feedback_id = None;
    lease.resume_attempt_id = Some("99999999-9999-9999-9999-999999999999".into());
    assert!(
        crate::worker::contexts::current_phase_context(&lease, Some(&context), Some(&plan))
            .is_some()
    );
}

#[test]
fn wrong_unit_name_fails() {
    let mut value = lease();
    value.unit_name = "forge-coding-00000000000000000000000000000000".to_string();
    assert!(validate_lease(&value).is_err());
}

#[test]
fn iso_epoch_parses_postgres_shapes() {
    assert_eq!(parse_iso_epoch("1970-01-01T00:00:00Z"), Some(0.0));
    assert_eq!(parse_iso_epoch("1970-01-01T01:00:00+01:00"), Some(0.0));
    assert_eq!(parse_iso_epoch("1970-01-02 00:00:00.5"), Some(86400.5));
    assert_eq!(parse_iso_epoch("not a date"), None);
}

#[test]
fn stop_cause_downgrades_unproven_scope_stop() {
    let proof = StopProof {
        unit_name: "forge-coding-x".to_string(),
        scope_stopped: false,
        source: "test".to_string(),
        checked_at: String::new(),
    };
    assert_eq!(stop_cause("scope_stopped", &proof), "interrupted");
    assert_eq!(stop_cause("deadline_exceeded", &proof), "deadline_exceeded");
}
