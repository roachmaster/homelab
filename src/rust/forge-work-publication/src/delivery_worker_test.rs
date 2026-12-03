use super::*;
use serde_json::json;

fn identity() -> Value {
    json!({
        "release_id": "123e4567-e89b-42d3-a456-426614174000",
        "verification_id": "123e4567-e89b-42d3-a456-426614174001",
        "owner_id": "owner",
        "project_alias": "homelab",
        "commit_sha": "a".repeat(40),
        "tree_sha": "b".repeat(40),
        "ci_action_id": "123e4567-e89b-42d3-a456-426614174002",
        "ci_receipt_sha256": "c".repeat(64),
        "gate_manifest_sha256": "d".repeat(64),
    })
}

#[test]
fn plan_digest_round_trips() {
    let identity = identity();
    let mut plan = identity.clone();
    plan["version"] = json!(1);
    plan["policy"] = json!("forge-portal-web-only-v1");
    plan["artifact_manifest_sha256"] = json!("e".repeat(64));
    plan["plan_sha256"] = json!("0".repeat(64));
    let mut unsigned = plan.clone();
    unsigned.as_object_mut().unwrap().remove("plan_sha256");
    let digest = format!(
        "{:x}",
        Sha256::digest(forge_work::canonical::canonical_json(&unsigned).as_bytes())
    );
    plan["plan_sha256"] = json!(digest);
    assert!(validate_plan(&identity, &plan).is_ok());
    plan["commit_sha"] = json!("f".repeat(40));
    assert!(validate_plan(&identity, &plan).is_err());
}
