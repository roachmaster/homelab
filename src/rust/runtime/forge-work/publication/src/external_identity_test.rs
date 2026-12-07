use super::*;
use crate::publication::ci_contract::CiGateContractFactory;
use crate::publication::ci_phases::EVENT_PROFILE;

#[test]
fn policy_body_carries_the_frozen_plan() {
    let contract = CiGateContractFactory::new(EVENT_PROFILE).unwrap().create();
    let plan = contract.plan("branch/portal").unwrap();
    let body = ci_policy_body(&plan, &"a".repeat(64)).unwrap();
    assert_eq!(body["profile"], json!(EVENT_PROFILE));
    assert_eq!(body["scope"], json!("branch"));
    assert_eq!(body["verifier_sha256"], json!("a".repeat(64)));
    assert!(body["phase_plan"].as_array().unwrap().len() > 40);
}

#[test]
fn content_identity_rejects_shape_and_binding_drift() {
    assert!(validate_content_identity(&json!({"version": 1})).is_err());
    assert!(validate_content_identity(&json!({
        "version": 1,
        "artifact_id": "a".repeat(64),
        "base_artifact_id": "b".repeat(64),
        "policy": {},
        "verification": {},
        "verification_id": "x",
        "manifest_sha256": "c".repeat(64),
    }))
    .is_err());
}
