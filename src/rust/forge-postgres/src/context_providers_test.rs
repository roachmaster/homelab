use super::*;

fn u(n: u32) -> String {
    format!("00000000-0000-0000-0000-{n:012}")
}

fn lease() -> Lease {
    Lease {
        task_id: u(4),
        project_alias: "homelab".to_string(),
        base_revision: "b".repeat(40),
        mode: "plan".to_string(),
        agent_profile: "codex-author".to_string(),
        prompt: "do it".to_string(),
        acceptance_criteria: "done".to_string(),
        recipe: json!({}),
        attempt_id: u(9),
        attempt_token: "token".to_string(),
        worker_id: "worker-1".to_string(),
        incarnation: u(10),
        lease_expires_at: "2026-11-27T17:00:00Z".to_string(),
        deadline_at: "2026-11-27T18:00:00Z".to_string(),
        unit_name: "forge-coding-x".to_string(),
        task_kind: "feature".to_string(),
        defect: None,
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: None,
        feedback_id: None,
        feedback_sha256: None,
        repair_source_review_id: None,
        repair_candidate_commit: None,
        scope_plan_decision_id: None,
        parent_task_id: None,
        workflow_id: Some(u(1)),
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: Some(u(2)),
        workflow_feedback_sha256: None,
    }
}

fn plan_target() -> Value {
    let source = "the plan text";
    json!({
        "version": 1,
        "workflow_id": u(1),
        "workflow_review_id": u(2),
        "policy_digest": "a".repeat(64),
        "target_kind": "plan",
        "reviewer_task_id": u(3),
        "author_profile": "codex-author",
        "reviewer_profile": "codex-reviewer",
        "source_task_id": u(4),
        "source_attempt_id": u(5),
        "source_result_sha256": forge_work::canonical::sha256_hex(source.as_bytes()),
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
        "request_prompt": "review it",
        "acceptance_criteria": "",
        "findings": [],
        "verification": null,
        "approved_plan": null,
    })
}

fn feedback_fixture() -> (Lease, Value, Value) {
    let target = plan_target();
    let target_raw = serde_json::to_string(&target).unwrap();
    let target_sha = forge_work::canonical::sha256_hex(target_raw.as_bytes());
    let parsed = parse_review_target(target_raw.as_bytes(), &target_sha).unwrap();
    let verdict = json!({
        "version": 1,
        "workflow_id": target["workflow_id"],
        "workflow_review_id": target["workflow_review_id"],
        "target_kind": target["target_kind"],
        "source_task_id": target["source_task_id"],
        "source_attempt_id": target["source_attempt_id"],
        "source_result_sha256": target["source_result_sha256"],
        "source_revision": target["source_revision"],
        "context_sha256": parsed["_context_sha256"],
        "decision": "revise",
        "summary": "needs work",
        "findings": [{
            "finding_id": u(21),
            "category": "correctness",
            "summary": "the plan misses the migration step",
            "status": "open",
        }],
        "attested_finding_ids": [],
    });
    let verdict_raw = serde_json::to_string(&verdict).unwrap();
    let verdict_sha = forge_work::canonical::sha256_hex(verdict_raw.as_bytes());
    let mut lease = lease();
    lease.workflow_feedback_sha256 = Some(verdict_sha.clone());
    let envelope = json!({
        "target_json": target_raw,
        "target_sha256": target_sha,
        "verdict_json": verdict_raw,
        "verdict_sha256": verdict_sha,
    });
    let plan_context = json!({
        "plan_attempt_id": u(5),
        "plan_sha256": target["source_result_sha256"],
    });
    (lease, envelope, plan_context)
}

#[test]
fn workflow_feedback_plan_binding_accepts() {
    let (lease, envelope, plan_context) = feedback_fixture();
    let context =
        validate_workflow_feedback(&lease, Some(envelope), Some(&plan_context), None).unwrap();
    assert_eq!(context.target_kind, "plan");
    assert_eq!(context.workflow_review_id, u(2));
    assert_eq!(
        context.sha256,
        lease.workflow_feedback_sha256.as_deref().unwrap()
    );
}

#[test]
fn workflow_feedback_verdict_digest_mismatch_is_named() {
    let (lease, mut envelope, plan_context) = feedback_fixture();
    envelope["verdict_json"] = json!("tampered");
    let error =
        validate_workflow_feedback(&lease, Some(envelope), Some(&plan_context), None).unwrap_err();
    assert_eq!(error, peer_check("feedback.verdict_sha256"));
}

#[test]
fn workflow_feedback_wrong_mode_is_a_plan_binding_failure() {
    let (mut lease, envelope, plan_context) = feedback_fixture();
    lease.mode = "implement".to_string();
    let error =
        validate_workflow_feedback(&lease, Some(envelope), Some(&plan_context), None).unwrap_err();
    assert_eq!(error, peer_check("feedback.plan_binding"));
}

struct NullGit;
impl GitRunner for NullGit {
    fn git(&mut self, _repo: &Path, _args: &[&str]) -> Result<String, WorkerError> {
        Ok(String::new())
    }
}

fn workspace() -> WorkspaceLease {
    WorkspaceLease {
        path: PathBuf::from("/nonexistent"),
        repository: PathBuf::from("/nonexistent"),
        git_directory: PathBuf::from("/nonexistent/.git"),
        task_id: u(4),
        base_revision: "b".repeat(40),
        source_repository: None,
        execution_branch: None,
    }
}

#[test]
fn review_context_legacy_note_becomes_the_context() {
    let mut lease = lease();
    lease.mode = "implement".to_string();
    lease.workflow_feedback_review_id = None;
    let envelope = json!({
        "feedback": null,
        "feedback_json": null,
        "legacy_resume_note": "resume from the checkpoint",
    });
    let context = validate_review_context(&lease, &workspace(), Some(envelope), &mut NullGit)
        .unwrap()
        .unwrap();
    assert!(context.feedback_id.is_none());
    assert_eq!(context.legacy_resume_note, "resume from the checkpoint");
    assert_eq!(
        context.sha256,
        forge_work::canonical::sha256_hex(&context.content)
    );
}

#[test]
fn review_context_missing_envelope_with_feedback_binding_fails() {
    let mut lease = lease();
    lease.feedback_id = Some(u(7));
    let error = validate_review_context(&lease, &workspace(), None, &mut NullGit).unwrap_err();
    assert_eq!(error, WorkerError::protocol(REVIEW_MESSAGE));
}
#[test]
fn jenkins_counters_keep_positive_i64_bounds() {
    for value in [serde_json::json!(1), serde_json::json!(i64::MAX)] {
        assert!(valid_jenkins_counter(&value));
    }
    for value in [
        serde_json::json!(-1),
        serde_json::json!(0),
        serde_json::json!(1_u64 << 63),
        serde_json::json!(u64::MAX),
        serde_json::json!(1.0),
        serde_json::json!(true),
        Value::Null,
    ] {
        assert!(!valid_jenkins_counter(&value));
    }
}
