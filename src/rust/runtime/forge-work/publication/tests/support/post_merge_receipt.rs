//! Pure fixture data; no effect ports or production evidence.
use forge_work::publication::ci_contract::CiGateContractFactory;
use serde_json::{json, Value};
use uuid::Uuid;
pub fn job() -> Value {
    json!({
        "post_merge_id": Uuid::from_u128(1).to_string(),
        "owner_id": "fixture-owner",
        "project_alias": "homelab",
        "workflow_id": Uuid::from_u128(2).to_string(),
        "correlation_id": Uuid::from_u128(3).to_string(),
        "lease_token": Uuid::from_u128(4).to_string(),
        "merge_commit": "a".repeat(40),
        "merge_tree": "b".repeat(40),
        "request": null,
        "receipt": null,
    })
}
pub fn request(job: &Value) -> Value {
    let action = forge_work::publication::post_merge::verification_action_id(job).unwrap();
    json!({
        "action_id": action.to_string(),
        "prepare_action_id": Uuid::new_v5(&action, b"prepare-v1").to_string(),
        "workflow_id": job["workflow_id"],
        "project_alias": job["project_alias"],
        "candidate_commit": job["merge_commit"],
        "candidate_tree": job["merge_tree"],
        "integration_base": job["merge_commit"],
        "gate_manifest_sha256": "forge-sdlc-jenkins-v4:main",
        "branch_scope": "main",
        "source_branch": "main",
        "verification_profile": "forge-sdlc-jenkins-v4",
        "correlation_id": job["correlation_id"],
    })
}
pub fn passed(request: &Value) -> Value {
    let plan = CiGateContractFactory::new("forge-sdlc-jenkins-v4")
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    let mut receipt = request.clone();
    receipt["version"] = json!(plan.result_version());
    receipt["result_version"] = json!(plan.result_version());
    receipt["expected_main"] = request["integration_base"].clone();
    receipt["provider"] = json!("jenkins");
    receipt["result"] = json!("SUCCESS");
    receipt["cleanup_confirmed"] = json!(true);
    receipt["coverage"] = json!(plan.coverage());
    receipt["checks"] = json!(plan
        .checks
        .iter()
        .enumerate()
        .map(|(index, argv)| json!({"index":index,"argv":argv,"returncode":0}))
        .collect::<Vec<_>>());
    receipt["failure"] = Value::Null;
    let witness =
        forge_ci_common::native_policy::native_stage_evidence("main", &receipt["checks"], None)
            .unwrap();
    receipt
        .as_object_mut()
        .unwrap()
        .extend(witness.as_object().unwrap().clone());
    for key in ["check_receipt_sha256", "log_sha256", "bundle_sha256"] {
        receipt[key] = json!("c".repeat(64));
    }
    receipt
}
