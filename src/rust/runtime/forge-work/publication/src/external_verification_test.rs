use super::*;

fn fixture(profile: &str) -> (Value, Value, Value) {
    let candidate = json!({
        "candidate_commit": "c1",
        "candidate_tree": "t1",
        "integration_base": "m1",
        "gate_manifest_sha256": "g1",
        "branch_scope": "branch/x",
        "verification_profile": profile,
    });
    let w = json!({
        "workflow_id": "wf1",
        "project_alias": "homelab",
        "state": {"candidate": candidate},
    });
    let action = json!({"action_id": "a1"});
    let receipt = json!({
        "provider": "jenkins",
        "action_id": "a1",
        "workflow_id": "wf1",
        "project_alias": "homelab",
        "candidate_commit": "c1",
        "candidate_tree": "t1",
        "expected_main": "m1",
        "gate_manifest_sha256": "g1",
        "branch_scope": "branch/x",
        "cleanup_confirmed": true,
        "verification_profile": profile,
        "check_receipt_sha256": "d".repeat(64),
        "version": 1,
    });
    (w, action, receipt)
}

#[test]
fn legacy_receipt_gets_the_fixed_observation() {
    let (w, action, mut receipt) = fixture(crate::publication::ci_contract::LEGACY_PROFILE);
    receipt["version"] = json!(1);
    let observation = CiGateVerification
        .verified_stage_observation(&w, &action, &receipt)
        .unwrap();
    assert_eq!(observation["failure_kind"], json!("verification"));
    assert_eq!(observation["phase_id"], json!("verification"));
    // A tampered binding is refused.
    let mut bad = receipt.clone();
    bad["candidate_commit"] = json!("other");
    assert!(CiGateVerification
        .verified_stage_observation(&w, &action, &bad)
        .is_err());
}
