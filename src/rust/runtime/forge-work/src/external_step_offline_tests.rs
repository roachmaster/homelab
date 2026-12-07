//! Offline tests driving `ExternalWorkflowStore` step transitions,
//! `continue_external_plan`, and `approve_plan_override` over scripted
//! `ExternalTx` and `ExternalGrantProvider` doubles.

use std::sync::Arc;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::external_offline_tests::{
    make_ext_store, ExtCatalog, ScriptedExternalTx, StubGrantProvider,
};
use crate::flow_config::{ExternalWorkflowPolicy, NativePolicyRef, EXTERNAL_AUTONOMY_VERSION};
use crate::operator_dtos::{ExternalPlanApproveOverride, ExternalRetryPolicyContinuation};
use crate::workflow::NATIVE_POLICY_DIGESTS;

fn ext_snapshot() -> Value {
    let policy = ExternalWorkflowPolicy::new(
        "muse-author",
        "codex-reviewer",
        5,
        20,
        true,
        "merge",
        EXTERNAL_AUTONOMY_VERSION,
    )
    .unwrap();
    policy
        .snapshot(
            &ExtCatalog,
            &NativePolicyRef {
                policy_id: "forge-coding-v10".into(),
                policy_digest: NATIVE_POLICY_DIGESTS[0].into(),
            },
        )
        .unwrap()
}

#[test]
fn external_admit_and_step_drive_plan_to_review_and_implement_to_prepare() {
    let wf_id = Uuid::from_u128(0x5001);
    let root_id = Uuid::from_u128(0x7001);
    let corr_id = Uuid::from_u128(0x7002);
    let assign_id = Uuid::from_u128(0x7003);
    let snap = ext_snapshot();

    let plan_content = "# External Plan\nImplement safely.\n";
    let plan_sha = sha256_hex(plan_content.as_bytes());
    let base_hex = "b".repeat(40);

    let root_task = json!({
        "id": root_id.to_string(),
        "correlation_id": corr_id.to_string(),
        "project_alias": "homelab",
        "agent_profile": "muse-author",
        "mode": "plan",
        "status": "awaiting_review",
        "latest_attempt_id": Value::Null,
        "revision": 1,
        "base_revision": base_hex,
        "prompt": "build feature",
        "acceptance_criteria": "all green",
        "pinned_recipe": snap["recipes"]["author_plan"]["recipe"],
        "recipe_digest": snap["recipes"]["author_plan"]["digest"],
    });

    let mut tx = ScriptedExternalTx {
        owner: "forge-owner".into(),
        scope_ok: true,
        artifact: Some(json!({
            "assignment_id": assign_id.to_string(),
            "content": plan_content,
            "sha256": plan_sha,
            "created_at": "2026-12-01T00:00:00Z",
        })),
        ..Default::default()
    };
    tx.tasks.insert(root_id, root_task.clone());

    let store = make_ext_store(tx.clone(), None);
    let assignment = store.admit(&mut tx, "homelab", root_id).unwrap();
    assert_eq!(assignment, Uuid::from_u128(0x4101));
    assert!(!tx.log.borrow().contexts.is_empty());

    // Step in `plan` phase queues a review task and updates phase to plan_review
    tx.workflows.insert(
        wf_id,
        json!({
            "workflow_id": wf_id.to_string(),
            "owner_id": "forge-owner",
            "project_alias": "homelab",
            "root_task_id": root_id.to_string(),
            "active_task_id": root_id.to_string(),
            "author_profile": "muse-author",
            "reviewer_profile": "codex-reviewer",
            "policy_digest": snap["policy_digest"],
            "snapshot": snap,
            "phase": "plan",
            "revision": 1,
            "plan_revisions": 0,
            "code_revisions": 0,
            "state": {"base_revision": base_hex},
        }),
    );
    let store2 = make_ext_store(tx.clone(), None);
    let mut w = tx.workflows[&wf_id].clone();
    assert!(store2.step(&mut tx, &mut w).unwrap());
    assert_eq!(w["phase"], "plan_review");

    // Step in `implement` phase with valid candidate manifest queues `prepare`
    let imp_id = Uuid::from_u128(0x7004);
    let cand_hex = "a".repeat(40);
    let tree_hex = "c".repeat(40);
    let manifest_raw = canonical_json(&json!({
        "version": 1,
        "candidate_commit": cand_hex,
        "candidate_tree": tree_hex,
        "base_revision": base_hex,
        "summary": "implemented changes",
        "source_branch": "feature/muse",
    }));
    let manifest_sha = sha256_hex(manifest_raw.as_bytes());
    tx.tasks.insert(
        imp_id,
        json!({
            "id": imp_id.to_string(),
            "correlation_id": corr_id.to_string(),
            "project_alias": "homelab",
            "agent_profile": "muse-author",
            "mode": "implement",
            "status": "awaiting_review",
            "latest_attempt_id": Value::Null,
            "revision": 2,
            "base_revision": base_hex,
            "prompt": "build feature",
            "acceptance_criteria": "all green",
        }),
    );
    tx.artifact = Some(json!({
        "assignment_id": Uuid::from_u128(0x7005).to_string(),
        "content": manifest_raw,
        "sha256": manifest_sha,
        "created_at": "2026-12-01T00:01:00Z",
    }));
    w["phase"] = json!("implement");
    w["active_task_id"] = json!(imp_id.to_string());
    assert!(!store2.step(&mut tx, &mut w).unwrap());
    assert!(tx
        .log
        .borrow()
        .actions_inserted
        .iter()
        .any(|row| row["kind"] == "prepare"));
}

#[test]
fn external_continue_plan_and_approve_plan_override_succeed_offline() {
    let wf_id = Uuid::from_u128(0x8001);
    let root_id = Uuid::from_u128(0x8002);
    let critic_id = Uuid::from_u128(0x8003);
    let critic_attempt_id = Uuid::from_u128(0x8004);
    let receipt_id = Uuid::from_u128(0x8005);
    let assign_id = Uuid::from_u128(0x8006);
    let review_id = Uuid::from_u128(0x8007);
    let corr_id = Uuid::from_u128(0x8008);
    let snap = ext_snapshot();

    let plan_content = "# Plan v1\nStep 1\n";
    let plan_sha = sha256_hex(plan_content.as_bytes());
    let base_hex = "b".repeat(40);
    let unit_name = "forge-unit-critic.service";

    let root_task = json!({
        "id": root_id.to_string(),
        "correlation_id": corr_id.to_string(),
        "project_alias": "homelab",
        "agent_profile": "muse-author",
        "mode": "plan",
        "status": "cancelled",
        "latest_attempt_id": Value::Null,
        "revision": 3,
        "cancelled_at": "2026-12-01T00:05:00Z",
        "base_revision": base_hex,
        "prompt": "build feature",
        "acceptance_criteria": "all green",
        "pinned_recipe": snap["recipes"]["author_plan"]["recipe"],
        "recipe_digest": snap["recipes"]["author_plan"]["digest"],
    });
    let critic_task = json!({
        "id": critic_id.to_string(),
        "correlation_id": corr_id.to_string(),
        "project_alias": "homelab",
        "agent_profile": "codex-reviewer",
        "mode": "review",
        "status": "completed",
        "latest_attempt_id": critic_attempt_id.to_string(),
        "revision": 3,
        "pinned_recipe": snap["recipes"]["reviewer_review"]["recipe"],
        "recipe_digest": snap["recipes"]["reviewer_review"]["digest"],
    });

    let target = json!({
        "version": 1,
        "kind": "external_database_review",
        "workflow_id": wf_id.to_string(),
        "review_id": review_id.to_string(),
        "reviewer_task_id": critic_id.to_string(),
        "reviewer_profile": "codex-reviewer",
        "target_kind": "plan",
        "source_task_id": root_id.to_string(),
        "source_assignment_id": assign_id.to_string(),
        "source_sha256": plan_sha,
        "source_revision": 2,
        "source_base_revision": base_hex,
        "review_base_revision": base_hex,
        "request_prompt": "build feature",
        "acceptance_criteria": "all green",
        "source_content": plan_content,
        "approved_plan": Value::Null,
        "candidate": Value::Null,
        "required_attestations": [],
    });
    let target_raw = canonical_json(&target);
    let target_sha = sha256_hex(target_raw.as_bytes());

    let verdict_input = json!({
        "version": 1,
        "workflow_id": wf_id.to_string(),
        "review_id": review_id.to_string(),
        "reviewer_task_id": critic_id.to_string(),
        "source_assignment_id": assign_id.to_string(),
        "source_sha256": plan_sha,
        "context_sha256": target_sha,
        "target_kind": "plan",
        "decision": "revise",
        "summary": "Need clearer test steps",
        "findings": [{
            "finding_id": "finding-1",
            "category": "source",
            "summary": "Add concrete acceptance assertions",
        }],
        "attested_finding_ids": [],
    });
    let verdict_raw = canonical_json(&verdict_input);
    let verdict_sha = sha256_hex(verdict_raw.as_bytes());
    let verdict =
        crate::external_review::parse_verdict(&verdict_raw, &target, &target_sha).unwrap();

    let review_receipt = json!({
        "review_id": review_id.to_string(),
        "reviewer_task_id": critic_id.to_string(),
        "reviewer_attempt_id": critic_attempt_id.to_string(),
        "reviewer_result_sha256": verdict_sha,
        "reconciliation_receipt_id": receipt_id.to_string(),
        "context_sha256": target_sha,
        "source_sha256": plan_sha,
        "decision": "revise",
    });

    let review_row = json!({
        "review_id": review_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "target_kind": "plan",
        "status": "revise",
        "source_task_id": root_id.to_string(),
        "source_assignment_id": assign_id.to_string(),
        "source_sha256": plan_sha,
        "reviewer_task_id": critic_id.to_string(),
        "reviewer_attempt_id": critic_attempt_id.to_string(),
        "reviewer_result_sha256": verdict_sha,
        "target_json": target_raw,
        "target_sha256": target_sha,
        "verdict": verdict,
        "receipt": review_receipt,
        "updated_at": "2026-12-01T00:04:00Z",
    });

    let mut tx = ScriptedExternalTx {
        owner: "forge-owner".into(),
        scope_ok: true,
        attempt_unit: Some(unit_name.into()),
        artifact: Some(json!({
            "assignment_id": assign_id.to_string(),
            "sha256": plan_sha,
            "content": plan_content,
            "created_at": "2026-12-01T00:02:00Z",
        })),
        native_attempt: Some(json!({
            "attempt_id": critic_attempt_id.to_string(),
            "phase": "stopped",
            "reservation_active": false,
            "lease_expires_at": Value::Null,
            "published_at": "2026-12-01T00:03:00Z",
            "result_sha256": verdict_sha,
            "result_byte_count": verdict_raw.len(),
            "result_chunk_count": 1,
            "reconciliation_receipt_id": receipt_id.to_string(),
            "receipt_id": receipt_id.to_string(),
        })),
        result_chunks: vec![verdict_raw],
        reconciliation: Some(json!({
            "task_revision": 2,
            "stop_proof": {
                "scope_stopped": true,
                "source": "systemd",
                "unit_name": unit_name,
            },
        })),
        ..Default::default()
    };
    tx.tasks.insert(root_id, root_task);
    tx.tasks.insert(critic_id, critic_task);
    tx.reviews.insert(review_id, review_row);
    tx.workflows.insert(
        wf_id,
        json!({
            "workflow_id": wf_id.to_string(),
            "owner_id": "forge-owner",
            "project_alias": "homelab",
            "root_task_id": root_id.to_string(),
            "active_task_id": root_id.to_string(),
            "author_profile": "muse-author",
            "reviewer_profile": "codex-reviewer",
            "policy_digest": snap["policy_digest"],
            "snapshot": snap,
            "phase": "escalated",
            "enabled": false,
            "revision": 5,
            "plan_revisions": 5,
            "code_revisions": 0,
            "lease_token": Value::Null,
            "lease_until": Value::Null,
            "state": {
                "base_revision": base_hex,
                "active_review_id": review_id.to_string(),
                "retry_event_continuations": [],
                "escalation_reason": "The plan revision budget is exhausted. Need clearer test steps",
            },
        }),
    );

    let grant = Arc::new(StubGrantProvider {
        planning_event: None,
    });
    let store_cont = make_ext_store(tx.clone(), Some(grant.clone()));
    let cont_out = store_cont
        .continue_external_plan(&ExternalRetryPolicyContinuation {
            project_alias: "homelab".into(),
            workflow_id: wf_id,
            root_task_id: root_id,
            source_review_id: review_id,
            expected_root_revision: 3,
            expected_workflow_revision: 5,
            idempotency_key: Uuid::from_u128(0x8090),
            reason: "continue with extra retry budget".into(),
        })
        .unwrap();
    assert_eq!(cont_out["status"], "plan_revision_queued");

    let store_override = make_ext_store(tx, Some(grant));
    let ov_out = store_override
        .approve_plan_override(&ExternalPlanApproveOverride {
            project_alias: "homelab".into(),
            workflow_id: wf_id,
            root_task_id: root_id,
            source_review_id: review_id,
            plan_assignment_id: assign_id,
            plan_sha256: plan_sha,
            expected_root_revision: 3,
            expected_workflow_revision: 5,
            idempotency_key: Uuid::from_u128(0x8091).to_string(),
            reason: "Operator approves stranded plan directly".into(),
            acceptance_ref: "ops-ticket-1".into(),
            confirm_accept_as_is: true,
        })
        .unwrap();
    assert_eq!(ov_out["status"], "implement_queued");
}
