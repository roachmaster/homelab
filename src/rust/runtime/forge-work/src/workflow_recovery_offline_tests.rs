//! Offline tests driving `WorkflowStore::recover_tx`,
//! `WorkflowStore::process` (`apply_verdict`), and `WorkApiConfig` catalog
//! resolution without database or network I/O.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::pinned_recipe::AGY_POLICY_ID;
use crate::work_config::{parse_work_config, NATIVE_POLICY_ID};
use crate::workflow_tx_double::{build_recipe, build_store, ScriptedTx};

fn make_snapshot(author: &str, reviewer: &str, auto_merge: bool) -> Value {
    json!({
        "version": 1,
        "author_profile": author,
        "reviewer_profile": reviewer,
        "policy_digest": "d".repeat(64),
        "auto_merge": auto_merge,
        "budget": {"max_plan_revisions": 5, "max_code_revisions": 5},
        "recipes": {
            "author_plan": {"recipe": json!({"mode": "plan"}), "digest": build_recipe("plan").digest},
            "author_implement": {"recipe": json!({"mode": "implement"}), "digest": build_recipe("implement").digest},
            "reviewer_review": {"recipe": json!({"mode": "review"}), "digest": build_recipe("review").digest},
        }
    })
}

#[test]
fn recover_tx_drives_cancelled_plan_local_review_and_merge_candidates() {
    let wf_id = Uuid::from_u128(0x7101);
    let root_id = Uuid::from_u128(0x7102);
    let imp_id = Uuid::from_u128(0x7103);
    let imp_attempt_id = Uuid::from_u128(0x7104);
    let review_id = Uuid::from_u128(0x7105);
    let pub_id = Uuid::from_u128(0x7106);

    let wf = json!({
        "workflow_id": wf_id.to_string(),
        "project_alias": "homelab",
        "root_task_id": root_id.to_string(),
        "enabled": true,
        "phase": "implement",
        "plan_revisions": 0,
        "policy_digest": "d".repeat(64),
        "snapshot": make_snapshot("codex-author", "codex-reviewer", true),
    });

    // Case 1: awaiting_review implement task with approved local review & failed publication -> escalate
    let imp_task = json!({
        "id": imp_id.to_string(),
        "mode": "implement",
        "status": "awaiting_review",
        "attempt_phase": "stopped",
        "reservation_active": false,
        "lease_expires_at": Value::Null,
        "published_at": "2026-12-01T00:00:00Z",
        "result_sha256": "e".repeat(64),
        "latest_attempt_id": imp_attempt_id.to_string(),
        "workflow_review_id": Value::Null,
        "revision": 2,
    });
    let mut tx = ScriptedTx {
        owner: "forge-owner".into(),
        recover_workflows: vec![wf.clone()],
        recover_tasks: vec![imp_task.clone()],
        reconciliation_exists: true,
        latest_local_review: Some(json!({
            "review_id": review_id.to_string(),
            "status": "approved",
            "candidate_commit": "f".repeat(40),
            "gate_manifest_sha256": "e".repeat(64),
        })),
        latest_publication: Some(json!({
            "publication_id": pub_id.to_string(),
            "status": "failed",
        })),
        hosted_merge_candidates: vec![json!({
            "publication_id": pub_id.to_string(),
            "task_id": imp_id.to_string(),
            "commit_sha": "f".repeat(40),
        })],
        workflow: Some(wf.clone()),
        ..Default::default()
    };
    let log = tx.log.clone();
    let store = build_store(tx.clone(), "codex-author", "codex-reviewer", true);
    assert!(store.claim("worker-1").unwrap().is_none());
    assert!(!log.borrow().actions.is_empty());

    // Case 2: published + merge_action_active = false -> phase hosted, plus queued plan queueing review
    tx.latest_publication = Some(json!({
        "publication_id": pub_id.to_string(),
        "status": "published",
    }));
    tx.latest_local_review = Some(json!({
        "review_id": review_id.to_string(),
        "status": "awaiting_review",
        "candidate_commit": "f".repeat(40),
        "gate_manifest_sha256": "e".repeat(64),
        "verification": {"checks_passed": true, "cleanup_confirmed": true},
    }));
    tx.queue_review_id = Some(review_id);
    let store2 = build_store(tx.clone(), "codex-author", "codex-reviewer", true);
    assert!(store2.claim("worker-1").unwrap().is_none());

    // Case 3: cancelled root task triggers cancel_workflow
    tx.recover_tasks = vec![json!({
        "id": root_id.to_string(),
        "mode": "plan",
        "status": "cancelled",
    })];
    let store3 = build_store(tx.clone(), "codex-author", "codex-reviewer", true);
    assert!(store3.claim("worker-1").unwrap().is_none());

    // Case 4: failed task triggers escalate
    tx.recover_tasks = vec![json!({
        "id": imp_id.to_string(),
        "mode": "implement",
        "status": "failed",
    })];
    let store4 = build_store(tx, "codex-author", "codex-reviewer", true);
    assert!(store4.claim("worker-1").unwrap().is_none());
}

#[test]
fn process_drives_apply_verdict_plan_approve_and_revise_offline() {
    let wf_id = Uuid::from_u128(0x7201);
    let root_id = Uuid::from_u128(0x7202);
    let source_attempt_id = Uuid::from_u128(0x7203);
    let review_id = Uuid::from_u128(0x7204);
    let critic_id = Uuid::from_u128(0x7205);
    let critic_attempt_id = Uuid::from_u128(0x7206);
    let action_id = Uuid::from_u128(0x7207);
    let lease_token = Uuid::from_u128(0x7208);

    let wf = json!({
        "workflow_id": wf_id.to_string(),
        "project_alias": "homelab",
        "root_task_id": root_id.to_string(),
        "enabled": true,
        "phase": "plan_review",
        "plan_revisions": 0,
        "policy_digest": "d".repeat(64),
        "snapshot": make_snapshot("codex-author", "codex-reviewer", false),
    });

    let plan_src_sha = "a".repeat(64);
    let critic_res_sha = "b".repeat(64);
    let target = json!({
        "version": 1,
        "workflow_id": wf_id.to_string(),
        "workflow_review_id": review_id.to_string(),
        "policy_digest": "d".repeat(64),
        "target_kind": "plan",
        "reviewer_task_id": critic_id.to_string(),
        "author_profile": "codex-author",
        "reviewer_profile": "codex-reviewer",
        "source_task_id": root_id.to_string(),
        "source_attempt_id": source_attempt_id.to_string(),
        "source_result_sha256": plan_src_sha,
        "source_revision": 2,
        "base_revision": "c".repeat(40),
        "plan_revision": 0,
        "plan_decision_id": Value::Null,
        "review_id": Value::Null,
        "candidate_commit": Value::Null,
        "gate_manifest_sha256": Value::Null,
        "integration_base": Value::Null,
        "workspace_digest": Value::Null,
        "source_text": "# plan",
        "request_prompt": "do it",
        "acceptance_criteria": "passes",
        "findings": [],
        "verification": Value::Null,
        "approved_plan": Value::Null,
    });
    let target_raw = canonical_json(&target);
    let target_sha = sha256_hex(target_raw.as_bytes());

    let make_verdict_content = |decision: &str| {
        canonical_json(&json!({
            "version": 1,
            "decision": decision,
            "summary": "reviewed carefully",
            "context_sha256": target_sha,
            "source_result_sha256": plan_src_sha,
            "findings": [],
        }))
    };

    let source_task = json!({
        "id": root_id.to_string(),
        "mode": "plan",
        "status": "awaiting_review",
        "revision": 2,
        "latest_attempt_id": source_attempt_id.to_string(),
    });
    let critic_task = json!({
        "id": critic_id.to_string(),
        "mode": "review",
        "agent_profile": "codex-reviewer",
        "recipe_digest": build_recipe("review").digest,
        "workflow_review_id": review_id.to_string(),
        "status": "awaiting_review",
        "latest_attempt_id": critic_attempt_id.to_string(),
    });
    let review_row = json!({
        "workflow_review_id": review_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "target_kind": "plan",
        "source_revision": 2,
        "source_attempt_id": source_attempt_id.to_string(),
        "source_result_sha256": plan_src_sha,
        "reviewer_task_id": critic_id.to_string(),
        "target_json": target_raw,
        "target_sha256": target_sha,
        "status": "reviewing",
    });
    let action_row = json!({
        "action_id": action_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "kind": "decide",
        "status": "leased",
        "lease_token": lease_token.to_string(),
    });

    for decision in ["approve", "revise", "escalate"] {
        let mut tx = ScriptedTx {
            owner: "forge-owner".into(),
            workflow: Some(wf.clone()),
            review_identity: Some((root_id, root_id)),
            lease_valid: true,
            ..Default::default()
        };
        tx.tasks.insert(root_id, source_task.clone());
        tx.tasks.insert(critic_id, critic_task.clone());
        tx.review_rows_map.insert(review_id, review_row.clone());
        tx.actions_by_id.insert(action_id, action_row.clone());
        tx.artifacts.insert(
            (critic_id, critic_attempt_id),
            json!({
                "content": make_verdict_content(decision),
                "result_sha256": critic_res_sha,
            }),
        );
        let log = tx.log.clone();
        let store = build_store(tx, "codex-author", "codex-reviewer", true);
        store
            .process(&json!({
                "project_alias": "homelab",
                "workflow_review_id": review_id.to_string(),
                "action_id": action_id.to_string(),
                "lease_token": lease_token.to_string(),
            }))
            .unwrap();
        assert!(!log.borrow().workflow_updates.is_empty());
    }
}

#[test]
fn work_api_config_catalog_resolves_recipes_backups_handoffs_and_snapshots() {
    let raw_cfg = json!({
        "owner": "forge-owner",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "implement", "review"],
        "max_pending": 8,
        "project_labels": {"homelab": "Homelab"},
        "repair_policy": {
            "max_rounds": 3,
            "max_stagnant_rounds": 3,
            "max_infrastructure_retries": 20,
        },
        "profiles": {
            "agy-author": {
                "backend": "antigravity",
                "model": "gpt-5",
                "resource_profile": AGY_POLICY_ID,
                "execution_enabled": true,
                "backup_models": ["gpt-5-mini"],
                "quota_handoff_profile": "codex-author",
            },
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": NATIVE_POLICY_ID,
                "execution_enabled": true,
            },
            "codex-reviewer": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": NATIVE_POLICY_ID,
                "execution_enabled": true,
            }
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "agy-author",
                "reviewer_profile": "codex-reviewer",
                "auto_merge": true,
                "max_plan_revisions": 5,
            }
        },
        "delivery_enabled": true,
    });
    let cfg = parse_work_config(&raw_cfg).unwrap();
    assert_eq!(cfg.project_label("homelab"), "Homelab");
    assert!(cfg.resolve_recipe("agy-author", "plan").is_some());
    assert!(cfg.resolve_recipe("agy-author", "bad-mode").is_none());
    assert!(cfg
        .resolve_backup_recipe("agy-author", "implement", "gpt-5-mini")
        .is_some());
    assert!(cfg
        .resolve_backup_recipe("agy-author", "implement", "unknown")
        .is_none());
    let (handoff_alias, _) = cfg
        .resolve_handoff_recipe("agy-author", "implement")
        .unwrap();
    assert_eq!(handoff_alias, "codex-author");
    assert!(cfg.resolve_handoff_recipe("agy-author", "review").is_none());

    let sub = cfg.policy_identity_subject(
        "homelab",
        "workflow_policy",
        &json!({"author_profile": "agy-author"}),
    );
    assert_eq!(sub, "policy");
    let _repair = cfg.delivery_repair_workflow("homelab").unwrap();
    assert!(cfg
        .delivery_submission_config("other", "codex-author", None)
        .is_err());
    assert!(cfg
        .workflow_snapshot("homelab", "plan", "agy-author", None, None, &|_, _, _| None)
        .is_err());
    let pid = uuid::Uuid::from_u128(0x99);
    let snap = cfg
        .workflow_snapshot(
            "homelab",
            "plan",
            "agy-author",
            None,
            Some(pid),
            &|_, _, s| {
                Some(json!({
                    "policy_id": pid.to_string(),
                    "policy_digest": s["policy_digest"],
                }))
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(snap["author_profile"], "agy-author");
}
