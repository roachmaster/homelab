use forge_work::boot::{
    WorkExternalRequest, WorkExternalResponse, WorkStoreRequest, WorkStoreResponse,
};
use forge_work::branch_scope::{derive_branch_scope, validate_branch_name, validate_branch_scope};
use forge_work::canonical::{canonical_json, sha256_hex};
use forge_work::native_ci_completion::{NativePostfixPassEvidence, PostfixCompletionScope};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_requests::{AcceptRequest, DeliveryAdmission, PlanDecision, SubmitRequest};
use serde_json::json;
use uuid::Uuid;

#[test]
fn postfix_completion_scope_and_evidence_validate_strictly() {
    let wf = Uuid::from_u128(0x1111);
    let ev = Uuid::from_u128(0x2222);
    let rev = Uuid::from_u128(0x3333);
    let tid = Uuid::from_u128(0x4444);
    let aid = Uuid::from_u128(0x5555);

    assert!(PostfixCompletionScope::new("owner-1".into(), "homelab".into(), wf, ev).is_ok());
    assert!(PostfixCompletionScope::new("".into(), "homelab".into(), wf, ev).is_err());
    assert!(PostfixCompletionScope::new("bad owner!".into(), "homelab".into(), wf, ev).is_err());
    assert!(PostfixCompletionScope::new("owner-1".into(), "a".repeat(65), wf, ev).is_err());

    let commit = "a".repeat(40);
    let sha = "b".repeat(64);
    assert!(NativePostfixPassEvidence::new(
        rev,
        tid,
        aid,
        commit.clone(),
        sha.clone(),
        sha.clone(),
        json!({"checks_passed": true, "cleanup_confirmed": true}),
    )
    .is_ok());
    assert!(NativePostfixPassEvidence::new(
        rev,
        tid,
        aid,
        "short".into(),
        sha.clone(),
        sha.clone(),
        json!({"checks_passed": true, "cleanup_confirmed": true}),
    )
    .is_err());
    assert!(NativePostfixPassEvidence::new(
        rev,
        tid,
        aid,
        commit.clone(),
        "UPPER".repeat(16),
        sha.clone(),
        json!({"checks_passed": true, "cleanup_confirmed": true}),
    )
    .is_err());
    assert!(NativePostfixPassEvidence::new(
        rev,
        tid,
        aid,
        commit,
        sha.clone(),
        sha,
        json!({"checks_passed": true, "cleanup_confirmed": false}),
    )
    .is_err());
}

#[test]
fn branch_scope_canonical_delivery_admission_and_work_requests_validate() {
    let base = "a".repeat(40);
    let head = "b".repeat(40);
    assert_eq!(derive_branch_scope(&head, &base, None).unwrap(), "detached");
    assert_eq!(
        derive_branch_scope(&base, &base, Some("main")).unwrap(),
        "main"
    );
    let feat = derive_branch_scope(&head, &base, Some("feature/agy")).unwrap();
    assert!(feat.starts_with("branch/"));
    assert_eq!(validate_branch_scope(&feat, &head, &base).unwrap(), feat);
    assert!(validate_branch_name("feature/agy").is_ok());
    assert!(validate_branch_name("../bad").is_err());
    assert!(validate_branch_name("a//b").is_err());

    let op = Uuid::from_u128(0x1234).to_string();
    let tok = Uuid::from_u128(0x5678).to_string();
    assert!(DeliveryAdmission::from_value(&json!({
        "operation_id": op,
        "generation": 1,
        "lease_token": tok,
    }))
    .is_ok());
    assert!(DeliveryAdmission::from_value(&json!(42)).is_err());
    assert!(DeliveryAdmission::from_value(&json!({"operation_id": op})).is_err());
    assert!(DeliveryAdmission::from_value(&json!({
        "operation_id": op,
        "generation": 0,
        "lease_token": tok,
    }))
    .is_err());
    assert!(DeliveryAdmission::from_value(&json!({
        "operation_id": "BAD-UUID",
        "generation": 1,
        "lease_token": tok,
    }))
    .is_err());

    let canon = canonical_json(&json!({"b": 1, "a": {"d": 2, "c": 3}}));
    assert_eq!(canon, r#"{"a":{"c":3,"d":2},"b":1}"#);
    assert_eq!(sha256_hex(canon.as_bytes()).len(), 64);

    let actor = Actor::new(ActorKind::Operator, "leonardo");
    assert_eq!(actor.kind, ActorKind::Operator);
    let _submit = SubmitRequest {
        workflow_policy_id: None,
        delivery_admission: None,
        project_alias: "homelab".into(),
        base_revision: base,
        mode: "plan".into(),
        agent_profile: "codex".into(),
        recipe_digest: "c".repeat(64),
        prompt: "p".into(),
        acceptance_criteria: "c".into(),
        idempotency_key: "k1".into(),
        auto_repair: false,
        workflow_policy_digest: None,
        workflow_snapshot: None,
        actor: actor.clone(),
        task_kind: "feature".into(),
        defect: None,
    };
    let _accept = AcceptRequest {
        project_alias: "homelab".into(),
        task_id: Uuid::new_v4(),
        expected_revision: 1,
        idempotency_key: "k2".into(),
        review_note: "ok".into(),
        actor,
    };
    let _ = PlanDecision::Resume;
    let _ = std::any::type_name::<WorkStoreRequest>();
    let _ = std::any::type_name::<WorkStoreResponse>();
    let _ = std::any::type_name::<WorkExternalRequest>();
    let _ = std::any::type_name::<WorkExternalResponse>();
}
