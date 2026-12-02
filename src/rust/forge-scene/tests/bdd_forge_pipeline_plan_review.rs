use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::{
    canonical::sha256_hex,
    peer_review::{parse_review_target, validate_live_review_verdict, PeerReviewError},
};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/forge_pipeline_plan_review_execution.feature");

#[derive(Default)]
struct World {
    target: Value,
    verdict: Option<Result<Value, PeerReviewError>>,
}

fn admitted_plan() -> Result<Value, String> {
    let source = "Keep the gateway available while its replacement passes readiness.";
    let target = serde_json::to_vec(&json!({
        "version": 1,
        "workflow_id": Uuid::from_u128(1).to_string(),
        "workflow_review_id": Uuid::from_u128(2).to_string(),
        "policy_digest": "a".repeat(64),
        "target_kind": "plan",
        "reviewer_task_id": Uuid::from_u128(3).to_string(),
        "author_profile": "codex-author",
        "reviewer_profile": "codex-reviewer",
        "source_task_id": Uuid::from_u128(4).to_string(),
        "source_attempt_id": Uuid::from_u128(5).to_string(),
        "source_result_sha256": sha256_hex(source.as_bytes()),
        "source_revision": 1,
        "base_revision": "b".repeat(40),
        "plan_revision": 0,
        "plan_decision_id": null,
        "review_id": null,
        "candidate_commit": null,
        "gate_manifest_sha256": null,
        "workspace_digest": null,
        "integration_base": null,
        "source_text": source,
        "request_prompt": "Plan a rolling gateway release",
        "acceptance_criteria": "The existing gateway serves traffic until the replacement passes readiness.",
        "findings": [],
        "verification": null,
        "approved_plan": null,
    }))
    .map_err(|error| error.to_string())?;
    parse_review_target(&target, &sha256_hex(&target)).map_err(|error| format!("{error:?}"))
}

fn vague_revision(target: &Value) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "version": 1,
        "workflow_id": target["workflow_id"],
        "workflow_review_id": target["workflow_review_id"],
        "target_kind": target["target_kind"],
        "source_task_id": target["source_task_id"],
        "source_attempt_id": target["source_attempt_id"],
        "source_result_sha256": target["source_result_sha256"],
        "source_revision": target["source_revision"],
        "context_sha256": target["_context_sha256"],
        "decision": "revise",
        "summary": "I prefer another approach.",
        "findings": [{"finding_id": "f1", "category": "source", "summary": "Use a different approach."}],
        "attested_finding_ids": [],
    }))
    .map_err(|error| error.to_string())
}

#[test]
fn live_plan_review_requires_actionable_findings() {
    let steps = Steps::<World>::new()
        .given("independent review can evaluate a plan against the task acceptance criteria", |world, _| {
            world.target = admitted_plan()?;
            Ok(())
        })
        .when("the reviewer submits a revise verdict with a finding that supplies no requirement or resolution condition", |world, _| {
            world.verdict = Some(validate_live_review_verdict(
                &vague_revision(&world.target)?,
                &world.target,
            ));
            Ok(())
        })
        .then("the live review contract rejects the verdict before it can request another plan", |world, _| {
            ensure(
                world.verdict.as_ref().is_some_and(Result::is_err),
                "the live plan review accepted a vague objection as a valid revision request",
            )
        });
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 1);
}
