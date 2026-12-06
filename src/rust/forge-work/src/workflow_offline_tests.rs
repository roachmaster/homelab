//! Offline tests driving `PlanLineageRecovery::resume`,
//! `NativePostfixCompletion::resolve_verified`, and `WorkflowStore` recovery
//! over scripted `WorkflowTx` doubles.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::native_ci_completion::{
    NativePostfixCompletion, NativePostfixPassEvidence, PostfixCompletionScope,
    PostfixPassProofPort,
};
use crate::native_ci_postfix::POSTFIX_POLICY;
use crate::plan_lineage::{
    PlanLineageEvidencePort, PlanLineageRecovery, PlanLineageResume, POLICY as LINEAGE_POLICY,
    SUMMARY as LINEAGE_SUMMARY,
};
use crate::work_error::WorkError;
use crate::workflow_continuation::OWNED_FEATURE_BRANCHES;
use crate::workflow_policy::ProjectWorkflowPolicy;
use crate::workflow_tx_double::{
    build_recipe, build_store, repair_policy_json, SampleCatalog, ScriptedTx,
};

struct StubEvidence(Value);
impl PlanLineageEvidencePort for StubEvidence {
    fn evidence(&self, _: &Value, _: &Value, _: &Value) -> Result<Value, WorkError> {
        Ok(self.0.clone())
    }
}

struct StubPostfixProof(NativePostfixPassEvidence);
impl PostfixPassProofPort for StubPostfixProof {
    fn acquire(
        &self,
        _: &Value,
        _: &Value,
        _: &Value,
        _: &str,
    ) -> Result<NativePostfixPassEvidence, WorkError> {
        Ok(self.0.clone())
    }
}

fn readiness_entry(alias: &str, mode: &str) -> Value {
    json!({
        "projects": ["homelab"],
        "profiles": [{
            "alias": alias,
            "backend": "codex",
            "model": "gpt-5",
            "modes": [mode],
        }],
    })
}

fn make_feedback_json(
    feedback_id: Uuid,
    task_id: Uuid,
    parent_attempt_id: Uuid,
    plan_decision_id: Uuid,
    review: &Value,
    author: &str,
    disposition: &str,
) -> (String, String) {
    let val = json!({
        "version": 1,
        "feedback_id": feedback_id.to_string(),
        "task_id": task_id.to_string(),
        "parent_attempt_id": parent_attempt_id.to_string(),
        "plan_decision_id": plan_decision_id.to_string(),
        "source_revision": review["source_revision"],
        "parent_result_sha256": review["parent_result_sha256"],
        "reconciliation_receipt_id": review["reconciliation_receipt_id"],
        "workspace_digest": "3".repeat(64),
        "workspace_digest_kind": "candidate_tree",
        "candidate_commit": review["candidate_commit"],
        "integration_base": "4".repeat(40),
        "gate_manifest_sha256": review["gate_manifest_sha256"],
        "round": 1,
        "disposition": disposition,
        "agent_profile": author,
        "summary": "repair required",
        "findings": [],
    });
    let raw = canonical_json(&val);
    let sha = sha256_hex(raw.as_bytes());
    (raw, sha)
}

#[test]
fn plan_lineage_recovery_resume_verifies_full_chain_and_replays_offline() {
    let (author, owned_branch) = OWNED_FEATURE_BRANCHES[0];
    let reviewer = "codex-reviewer";
    let wf_id = Uuid::from_u128(0x101);
    let root_id = Uuid::from_u128(0x102);
    let parent_attempt_id = Uuid::from_u128(0x103);
    let plan_attempt_id = Uuid::from_u128(0x104);
    let plan_decision_id = Uuid::from_u128(0x105);
    let review_id = Uuid::from_u128(0x106);
    let task_id = Uuid::from_u128(0x107);
    let attempt_id = Uuid::from_u128(0x108);
    let rec_receipt_id = Uuid::from_u128(0x109);
    let feedback_id = Uuid::from_u128(0x10a);
    let idem_key = Uuid::from_u128(0x10b);
    let plan_sha = "1".repeat(64);
    let cand_commit = "a".repeat(40);
    let ws_digest = "3".repeat(64);
    let outcome_digest = "5".repeat(64);
    let result_sha = "6".repeat(64);
    let gate_sha = "7".repeat(64);

    let policy = ProjectWorkflowPolicy::new(author, reviewer, 20, false).unwrap();
    let n = |_: Option<&str>, _: Option<&str>, _: Option<&str>| true;
    let snapshot = policy
        .snapshot(
            &SampleCatalog {
                author: author.into(),
                reviewer: reviewer.into(),
            },
            &repair_policy_json(),
            &n,
        )
        .unwrap();
    let impl_recipe = build_recipe("implement");

    let workflow = json!({
        "workflow_id": wf_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "root_task_id": root_id.to_string(),
        "enabled": false,
        "phase": "escalated",
        "escalation_reason": "Agent stopped: needs_reconcile",
        "policy_digest": snapshot["policy_digest"],
        "snapshot": snapshot,
    });
    let review = json!({
        "review_id": review_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "task_id": root_id.to_string(),
        "attempt_id": parent_attempt_id.to_string(),
        "repair_task_id": task_id.to_string(),
        "status": "repair",
        "candidate_commit": cand_commit,
        "plan_decision_id": plan_decision_id.to_string(),
        "reconciliation_receipt_id": Uuid::from_u128(0x10c).to_string(),
        "source_revision": 2,
        "parent_result_sha256": result_sha,
        "gate_manifest_sha256": gate_sha,
        "verification": {"checks_passed": true, "cleanup_confirmed": true},
    });
    let (fb_raw, fb_sha) = make_feedback_json(
        feedback_id,
        task_id,
        parent_attempt_id,
        plan_decision_id,
        &review,
        author,
        "repair",
    );
    let parent_task = json!({
        "id": root_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "plan_decision_id": plan_decision_id.to_string(),
    });
    let repair_task = json!({
        "id": task_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "parent_task_id": root_id.to_string(),
        "revision": 2,
        "status": "needs_reconcile",
        "mode": "implement",
        "workflow_required": true,
        "latest_attempt_id": attempt_id.to_string(),
        "repair_source_review_id": review_id.to_string(),
        "repair_candidate_commit": cand_commit,
        "base_revision": cand_commit,
        "scope_plan_decision_id": plan_decision_id.to_string(),
        "agent_profile": author,
        "pinned_recipe": impl_recipe.to_dict(),
        "recipe_digest": impl_recipe.digest,
        "feedback_id": feedback_id.to_string(),
        "feedback_sha256": fb_sha,
        "workflow_feedback_review_id": review_id.to_string(),
        "workflow_feedback_sha256": fb_sha,
    });
    let attempt = json!({
        "attempt_id": attempt_id.to_string(),
        "phase": "stopped",
        "reservation_active": false,
        "lease_expires_at": null,
        "summary": LINEAGE_SUMMARY,
        "outcome": "needs_reconcile",
        "published_at": "2026-12-05T00:00:00Z",
        "finished_at": "2026-12-05T00:00:00Z",
        "unit_name": "forge-unit-1",
        "outcome_digest": outcome_digest,
        "pinned_recipe": impl_recipe.to_dict(),
        "recipe_digest": impl_recipe.digest,
        "scope_plan_decision_id": plan_decision_id.to_string(),
        "feedback_id": feedback_id.to_string(),
        "feedback_sha256": fb_sha,
        "repair_source_review_id": review_id.to_string(),
        "repair_candidate_commit": cand_commit,
        "workflow_feedback_review_id": review_id.to_string(),
        "workflow_feedback_sha256": fb_sha,
        "publish_receipt": {
            "result": null,
            "status": "needs_reconcile",
            "outcome": "needs_reconcile",
            "task_id": task_id.to_string(),
            "revision": 2,
            "attempt_id": attempt_id.to_string(),
            "project_alias": "homelab",
            "outcome_digest": outcome_digest,
        },
    });
    let receipt = json!({
        "attempt_id": attempt_id.to_string(),
        "task_revision": 2,
        "created_at": "2026-12-05T00:00:01Z",
        "workspace_digest": ws_digest,
        "stop_proof": {
            "source": "systemd",
            "scope_stopped": true,
            "unit_name": "forge-unit-1",
        },
    });

    let mut tx = ScriptedTx {
        owner: "forge-owner".into(),
        scope: 1,
        workflow: Some(workflow),
        attempt: Some(attempt),
        receipt: Some(receipt),
        plan_source_ok: true,
        readiness_rows: vec![
            readiness_entry(author, "implement"),
            readiness_entry(reviewer, "review"),
        ],
        ..Default::default()
    };
    tx.tasks.insert(root_id, parent_task);
    tx.tasks.insert(task_id, repair_task);
    tx.reviews.insert(review_id, review);
    tx.plan_decisions.insert(
        plan_decision_id,
        json!({
            "decision_id": plan_decision_id.to_string(),
            "decision": "resume",
            "task_id": root_id.to_string(),
            "plan_attempt_id": plan_attempt_id.to_string(),
            "plan_sha256": plan_sha,
        }),
    );
    tx.artifacts.insert(
        (root_id, plan_attempt_id),
        json!({"result_sha256": plan_sha}),
    );
    tx.feedbacks.insert(
        feedback_id,
        json!({
            "feedback_id": feedback_id.to_string(),
            "task_id": task_id.to_string(),
            "review_id": review_id.to_string(),
            "parent_attempt_id": parent_attempt_id.to_string(),
            "feedback_json": fb_raw,
            "feedback_sha256": fb_sha,
        }),
    );

    let evidence = json!({
        "qualified_commit": "e".repeat(40),
        "workspace_digest": ws_digest,
        "source_digest": ws_digest,
        "candidate_commit": cand_commit,
        "scope_stopped": true,
    });
    let store = build_store(tx.clone(), author, reviewer, true);
    let recovery = PlanLineageRecovery::new(
        Box::new(StubEvidence(evidence.clone())),
        vec![(author.into(), owned_branch.into())],
    );
    let cmd = PlanLineageResume {
        project_alias: "homelab".into(),
        task_id,
        attempt_id,
        expected_revision: 2,
        reconciliation_receipt_id: rec_receipt_id,
        idempotency_key: idem_key,
    };
    let receipt_out = recovery.resume(&store, &cmd).unwrap();
    assert_eq!(receipt_out["status"], "queued");
    assert_eq!(tx.log.borrow().actions.len(), 1);
    assert_eq!(tx.log.borrow().workflow_updates.len(), 1);
    assert_eq!(tx.log.borrow().events.len(), 1);

    let mut tx_exh = tx.clone();
    tx_exh.event_reserved_status = "exhausted".into();
    assert!(matches!(
        recovery.resume(&build_store(tx_exh, author, reviewer, true), &cmd),
        Err(WorkError::Rejected { status: 409, .. })
    ));

    let mut tx_replay = tx;
    let key = format!("plan-lineage-fix:{attempt_id}");
    tx_replay.actions.insert(
        key,
        json!({
            "status": "completed",
            "intent": {
                "policy": LINEAGE_POLICY,
                "request": {
                    "project_alias": "homelab",
                    "task_id": task_id.to_string(),
                    "attempt_id": attempt_id.to_string(),
                    "expected_revision": 2,
                    "reconciliation_receipt_id": rec_receipt_id.to_string(),
                    "idempotency_key": idem_key.to_string(),
                }
            },
            "finish_receipt": {"receipt": receipt_out},
        }),
    );
    let replayed = recovery
        .resume(&build_store(tx_replay, author, reviewer, true), &cmd)
        .unwrap();
    assert_eq!(replayed["status"], "queued");
}

#[test]
fn postfix_completion_and_store_recovery_run_over_scripted_tx_offline() {
    let wf_id = Uuid::from_u128(0x201);
    let root_id = Uuid::from_u128(0x202);
    let event_id = Uuid::from_u128(0x203);
    let anchor_review_id = Uuid::from_u128(0x204);
    let prev_review_id = Uuid::from_u128(0x205);
    let plan_decision_id = Uuid::from_u128(0x206);
    let plan_attempt_id = Uuid::from_u128(0x207);
    let src_attempt_id = Uuid::from_u128(0x208);
    let plan_sha = "1".repeat(64);
    let result_sha = "6".repeat(64);
    let helper_sha = "8".repeat(64);
    let cand_commit = "a".repeat(40);
    let author = "agy-author";
    let reviewer = "codex-reviewer";
    let policy = ProjectWorkflowPolicy::new(author, reviewer, 20, false).unwrap();
    let n = |_: Option<&str>, _: Option<&str>, _: Option<&str>| true;
    let snapshot = policy
        .snapshot(
            &SampleCatalog {
                author: author.into(),
                reviewer: reviewer.into(),
            },
            &repair_policy_json(),
            &n,
        )
        .unwrap();
    let impl_recipe = build_recipe("implement");

    let workflow = json!({
        "workflow_id": wf_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "root_task_id": root_id.to_string(),
        "policy_digest": snapshot["policy_digest"],
        "snapshot": snapshot,
    });
    let anchor_review = json!({
        "review_id": anchor_review_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "task_id": root_id.to_string(),
        "attempt_id": src_attempt_id.to_string(),
        "previous_review_id": prev_review_id.to_string(),
        "source_revision": 2,
        "infrastructure_retries": 21,
        "plan_decision_id": plan_decision_id.to_string(),
        "parent_result_sha256": result_sha,
        "candidate_commit": cand_commit,
    });
    let src_task = json!({
        "id": root_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "mode": "implement",
        "workflow_required": true,
        "agent_profile": author,
        "plan_decision_id": plan_decision_id.to_string(),
    });
    let src_attempt = json!({
        "attempt_id": src_attempt_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "agent_profile": author,
        "plan_decision_id": plan_decision_id.to_string(),
        "phase": "stopped",
        "reservation_active": false,
        "lease_expires_at": null,
        "published_at": "2026-12-05T00:00:00Z",
        "result_sha256": result_sha,
        "recipe_digest": impl_recipe.digest,
        "pinned_recipe": impl_recipe.to_dict(),
    });

    let mut tx = ScriptedTx {
        owner: "forge-owner".into(),
        scope: 2,
        workflow: Some(workflow),
        attempt: Some(src_attempt),
        postfix_event: Some(json!({
            "event_id": event_id.to_string(),
            "used": 20,
            "limit": 20,
            "status": "exhausted",
            "admissions": 20,
        })),
        siblings: vec![src_task.clone()],
        verified_reviews: vec![anchor_review_id],
        amend_available: true,
        allowance_workflows: vec![json!({
            "workflow_id": wf_id.to_string(),
            "owner_id": "forge-owner",
            "project_alias": "homelab",
            "created_at": "2026-12-05T00:00:00Z",
        })],
        manual_allowance_tasks: vec![json!({
            "id": root_id.to_string(),
            "project_alias": "homelab",
            "created_at": "2026-12-05T00:00:00Z",
        })],
        ..Default::default()
    };
    tx.actions.insert(
        POSTFIX_POLICY.into(),
        json!({
            "action_id": Uuid::from_u128(0x209).to_string(),
            "status": "completed",
            "intent": {
                "policy": POSTFIX_POLICY,
                "approved_plan_id": plan_decision_id.to_string(),
                "source_attempt_id": src_attempt_id.to_string(),
                "source_result_sha256": result_sha,
                "request": {
                    "event_id": event_id.to_string(),
                    "review_id": prev_review_id.to_string(),
                    "task_id": root_id.to_string(),
                    "expected_revision": 1,
                    "new_helper_sha256": helper_sha,
                },
            },
            "finish_receipt": {
                "status": "postfix_verification_queued",
                "receipt": {
                    "review_id": anchor_review_id.to_string(),
                    "automatic_attempts_used": 20,
                    "manual_verification_exception": true,
                    "automatic_allowance_renewed": false,
                    "approval_granted": false,
                },
            },
        }),
    );
    tx.tasks.insert(root_id, src_task);
    tx.reviews.insert(anchor_review_id, anchor_review);
    tx.plan_decisions.insert(
        plan_decision_id,
        json!({
            "decision_id": plan_decision_id.to_string(),
            "decision": "resume",
            "task_id": root_id.to_string(),
            "plan_attempt_id": plan_attempt_id.to_string(),
            "plan_sha256": plan_sha,
        }),
    );
    tx.artifacts.insert(
        (root_id, plan_attempt_id),
        json!({"result_sha256": plan_sha}),
    );
    tx.artifacts.insert(
        (root_id, src_attempt_id),
        json!({"result_sha256": result_sha}),
    );

    let ev = NativePostfixPassEvidence::new(
        anchor_review_id,
        root_id,
        src_attempt_id,
        cand_commit,
        "9".repeat(64),
        helper_sha,
        json!({"checks_passed": true, "cleanup_confirmed": true}),
    )
    .unwrap();
    let scope =
        PostfixCompletionScope::new("forge-owner".into(), "homelab".into(), wf_id, event_id)
            .unwrap();
    let store = build_store(tx.clone(), author, reviewer, true);
    let completion =
        NativePostfixCompletion::create(&store, scope, Box::new(StubPostfixProof(ev))).unwrap();
    let out = completion.resolve_verified(&store).unwrap();
    assert_eq!(out["status"], "postfix_infrastructure_resolved");
    assert_eq!(tx.log.borrow().actions.len(), 1);

    let mut tx_wait = tx.clone();
    tx_wait.verified_reviews.clear();
    let wait_out = completion
        .resolve_verified(&build_store(tx_wait, author, reviewer, true))
        .unwrap();
    assert_eq!(wait_out["status"], "waiting_for_verified_ci");

    let legacy_store = build_store(tx, author, reviewer, false);
    legacy_store.apply_retry_allowances().unwrap();
}
