use super::*;

#[test]
fn gate_contract_shapes() {
    assert!(is_gate_contract("forge-sdlc-jenkins-v2:main"));
    assert!(is_gate_contract("forge-sdlc-jenkins-v3:branch/feat-1.x"));
    assert!(is_gate_contract("forge-sdlc-jenkins-v4:main"));
    assert!(!is_gate_contract("forge-sdlc-jenkins-v5:main"));
    assert!(!is_gate_contract("forge-sdlc-jenkins-v2:branch/-bad"));
    assert!(!is_gate_contract("forge-sdlc-jenkins-v2:branch/"));
}

#[test]
fn validate_request_binds_identity() {
    let job = json!({
        "post_merge_id": "123e4567-e89b-42d3-a456-426614174000",
        "workflow_id": "123e4567-e89b-42d3-a456-426614174001",
        "project_alias": "homelab",
        "merge_commit": "a".repeat(40),
        "merge_tree": "b".repeat(40),
        "correlation_id": "123e4567-e89b-42d3-a456-426614174002",
    });
    let prepare = Uuid::new_v5(
        &Uuid::parse_str("123e4567-e89b-42d3-a456-426614174000").unwrap(),
        "prepare-v1".as_bytes(),
    );
    let request = json!({
        "action_id": "123e4567-e89b-42d3-a456-426614174000",
        "prepare_action_id": prepare.to_string(),
        "workflow_id": "123e4567-e89b-42d3-a456-426614174001",
        "project_alias": "homelab",
        "candidate_commit": "a".repeat(40),
        "candidate_tree": "b".repeat(40),
        "integration_base": "a".repeat(40),
        "gate_manifest_sha256": "c".repeat(64),
        "branch_scope": "main",
        "source_branch": "main",
        "verification_profile": SCOPED_PROFILE,
        "correlation_id": "123e4567-e89b-42d3-a456-426614174002",
    });
    assert!(validate_request(&job, &request).is_ok());
    let mut changed = request.clone();
    changed["candidate_tree"] = json!("d".repeat(40));
    assert!(validate_request(&job, &changed).is_err());
}
