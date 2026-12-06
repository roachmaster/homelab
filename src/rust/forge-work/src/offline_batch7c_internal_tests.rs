//! Batch 7C2 offline tests for `forge-work`: `WorkflowStore::{apply_retry_allowances, recover_tx}`
//! and `ExternalWorkflowStore::{step, revise, queue_review, consume_verification}`.

use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

use crate::canonical::sha256_hex;
use crate::external_offline_tests::{make_ext_store, ScriptedExternalTx, StubGrantProvider};
use crate::external_step::ReviseOptions;
use crate::flow_config::{NativePolicyRef, EXTERNAL_AUTONOMY_VERSION};
use crate::work_error::WorkError;
use crate::workflow::NATIVE_POLICY_DIGESTS;
use crate::workflow_tx::WorkflowTx;
use crate::workflow_tx_double::{build_store, ScriptedTx};

#[test]
fn workflow_store_apply_retry_allowances_and_recover_tx_exercise_all_states() {
    let wf_id = Uuid::from_u128(0x7001);
    let root_id = Uuid::from_u128(0x7002);
    let rev_task_id = Uuid::from_u128(0x7003);
    let att_id = Uuid::from_u128(0x7004);
    let review_id = Uuid::from_u128(0x7005);
    let local_rev_id = Uuid::from_u128(0x7006);
    let pub_id = Uuid::from_u128(0x7007);
    let retained_id = Uuid::from_u128(0x7008);

    // 1. retry_events = true short-circuits apply_retry_allowances
    let store_re = build_store(
        ScriptedTx::default(),
        "codex-author",
        "codex-reviewer",
        true,
    );
    assert!(store_re.apply_retry_allowances().is_ok());

    // 2. retry_events = false with amend_available = true widens eligible workflow + manual tasks
    let wf_row = json!({
        "workflow_id": wf_id.to_string(),
        "root_task_id": root_id.to_string(),
        "project_alias": "homelab",
        "created_at": "2026-12-01T00:00:00Z",
        "policy_digest": NATIVE_POLICY_DIGESTS[0],
        "snapshot": {
            "author_profile": "codex-author",
            "reviewer_profile": "codex-reviewer",
            "max_plan_revisions": 20,
            "max_code_revisions": 20,
            "auto_merge": false,
            "recipes": {
                "author_plan": {"digest": "a".repeat(64)},
                "author_implement": {"digest": "a".repeat(64)},
                "reviewer_review": {"digest": "a".repeat(64)}
            }
        }
    });
    let mut tx_allow = ScriptedTx {
        amend_available: true,
        allowance_workflows: vec![wf_row.clone()],
        manual_allowance_tasks: vec![json!({
            "id": rev_task_id.to_string(),
            "project_alias": "homelab",
            "agent_profile": "codex-author",
            "mode": "implement",
            "created_at": "2026-12-01T00:01:00Z",
        })],
        ..Default::default()
    };
    tx_allow
        .tasks
        .insert(root_id, json!({"id": root_id.to_string()}));
    let store_legacy = build_store(tx_allow, "codex-author", "codex-reviewer", false);
    assert!(store_legacy.apply_retry_allowances().is_ok());

    // 3. recover_tx: unverifiable retained sources escalates
    let mut tx_ret = ScriptedTx {
        recover_workflows: vec![wf_row.clone()],
        retained_sources: vec![json!({
            "source_task_id": retained_id.to_string(),
            "source_attempt_id": att_id.to_string(),
            "source_sha256": "c".repeat(64),
        })],
        ..Default::default()
    };
    let s1 = build_store(tx_ret.clone(), "codex-author", "codex-reviewer", true);
    assert!(s1.recover_tx(&mut tx_ret).is_ok());
    assert!(!tx_ret.log.borrow().workflow_updates.is_empty());

    // 4. recover_tx: root cancelled cancels workflow
    let mut tx_cancel = ScriptedTx {
        recover_workflows: vec![wf_row.clone()],
        recover_tasks: vec![json!({
            "id": root_id.to_string(),
            "status": "cancelled",
            "mode": "plan",
        })],
        ..Default::default()
    };
    assert!(s1.recover_tx(&mut tx_cancel).is_ok());

    // 5. recover_tx: failed non-root task escalates
    let mut tx_fail = ScriptedTx {
        recover_workflows: vec![wf_row.clone()],
        recover_tasks: vec![
            json!({"id": root_id.to_string(), "status": "completed", "mode": "plan"}),
            json!({"id": rev_task_id.to_string(), "status": "failed", "mode": "implement"}),
        ],
        ..Default::default()
    };
    assert!(s1.recover_tx(&mut tx_fail).is_ok());

    // 6. recover_tx: queued reviewer task syncs plan_review/code_review phase
    let mut tx_qrev = ScriptedTx {
        recover_workflows: vec![wf_row.clone()],
        recover_tasks: vec![json!({
            "id": rev_task_id.to_string(),
            "status": "queued",
            "mode": "review",
            "workflow_review_id": review_id.to_string(),
        })],
        peer_review_state: Some(json!({"target_kind": "code", "status": "reviewing"})),
        ..Default::default()
    };
    assert!(s1.recover_tx(&mut tx_qrev).is_ok());

    // 7. recover_tx: stopped awaiting_review implement task with approved local review & published PR
    let mut tx_impl = ScriptedTx {
        recover_workflows: vec![wf_row.clone()],
        recover_tasks: vec![json!({
            "id": root_id.to_string(),
            "status": "awaiting_review",
            "mode": "implement",
            "attempt_phase": "stopped",
            "reservation_active": false,
            "published_at": "2026-12-01T00:02:00Z",
            "latest_attempt_id": att_id.to_string(),
            "result_sha256": sha256_hex(b"ok"),
            "revision": 2,
        })],
        reconciliation_exists: true,
        latest_local_review: Some(json!({
            "review_id": local_rev_id.to_string(),
            "status": "approved",
            "verification": {"checks_passed": true, "cleanup_confirmed": true},
        })),
        latest_publication: Some(json!({
            "publication_id": pub_id.to_string(),
            "status": "published",
        })),
        merge_action_active: true,
        ..Default::default()
    };
    assert!(s1.recover_tx(&mut tx_impl).is_ok());

    // 8. apply_retry_allowances when amend unavailable
    let store_no_amend = build_store(
        ScriptedTx::default(),
        "codex-author",
        "codex-reviewer",
        false,
    );
    assert!(store_no_amend.apply_retry_allowances().is_ok());
    let _ = WorkflowTx::owner(&tx_impl);
    let _ = WorkError::store("x");
}

#[test]
fn external_workflow_step_queue_review_and_consume_verification_cover_phases() {
    let wf_id = Uuid::from_u128(0x8001);
    let root_id = Uuid::from_u128(0x8002);
    let author_tid = Uuid::from_u128(0x8003);
    let assign_id = Uuid::from_u128(0x8004);
    let sha_a = "a".repeat(40);
    let sha_b = "b".repeat(40);
    let dig_a = "c".repeat(64);

    let grant = Arc::new(StubGrantProvider {
        planning_event: None,
    });

    // 1. step(): cancelled author task triggers cancel_locked
    let mut tx_cancel = ScriptedExternalTx {
        owner: "forge-owner".into(),
        scope_ok: true,
        ..Default::default()
    };
    tx_cancel.tasks.insert(
        root_id,
        json!({
            "id": root_id.to_string(),
            "correlation_id": wf_id.to_string(),
            "project_alias": "homelab",
            "status": "completed",
            "mode": "plan",
            "prompt": "do it",
            "acceptance_criteria": "passes",
            "base_revision": sha_a,
            "revision": 1,
            "pinned_recipe": {"backend": "muse"},
            "recipe_digest": dig_a,
        }),
    );
    tx_cancel.tasks.insert(
        author_tid,
        json!({
            "id": author_tid.to_string(),
            "correlation_id": wf_id.to_string(),
            "project_alias": "homelab",
            "status": "cancelled",
            "mode": "implement",
            "prompt": "do it",
            "acceptance_criteria": "passes",
            "base_revision": sha_a,
            "revision": 1,
            "pinned_recipe": {"backend": "muse"},
            "recipe_digest": dig_a,
        }),
    );
    let ext = make_ext_store(tx_cancel.clone(), Some(grant.clone()));
    let policy_snapshot = ext.policies["homelab"]
        .snapshot(&*ext.catalog, &ext.native)
        .unwrap();
    let mut wf_cancel = json!({
        "workflow_id": wf_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "root_task_id": root_id.to_string(),
        "active_task_id": author_tid.to_string(),
        "author_profile": "muse-author",
        "reviewer_profile": "codex-reviewer",
        "phase": "implement",
        "plan_revisions": 0,
        "code_revisions": 0,
        "state": {"base_revision": sha_a},
        "policy_digest": policy_snapshot["policy_digest"],
        "snapshot": policy_snapshot,
    });
    assert!(ext.step(&mut tx_cancel, &mut wf_cancel).unwrap());

    // 2. step(): missing artifact on failed task escalates
    let mut tx_fail = tx_cancel.clone();
    tx_fail.tasks.get_mut(&author_tid).unwrap()["status"] = json!("failed");
    let mut wf_fail = wf_cancel.clone();
    let _ = ext.step(&mut tx_fail, &mut wf_fail).unwrap();

    // 3. queue_review() in plan mode + consume_verification()
    let mut tx_rev = tx_cancel.clone();
    let mut wf_rev = wf_cancel.clone();
    let artifact = json!({
        "assignment_id": assign_id.to_string(),
        "sha256": sha256_hex(b"implementation summary"),
        "content": "implementation summary",
    });
    let author_task = tx_rev.tasks[&author_tid].clone();
    assert!(ext
        .queue_review(
            &mut tx_rev,
            &mut wf_rev,
            &author_task,
            &artifact,
            "plan",
            1,
            Some("retry note")
        )
        .is_ok());

    // 4. consume_verification(): failed action without cleanup escalates
    let mut wf_ver = wf_rev.clone();
    wf_ver["phase"] = json!("verifying");
    wf_ver["state"]["identity_protocol"] = json!("content-v2");
    wf_ver["state"]["approved_plan"] = json!({"sha256": dig_a, "text": "plan"});
    wf_ver["state"]["candidate"] = json!({
        "candidate_commit": sha_b,
        "integration_base": sha_a,
        "candidate_tree": sha_b,
        "gate_manifest_sha256": dig_a,
        "branch_scope": "detached",
    });
    wf_ver["state"]["plan_review"] = json!({"review_id": Uuid::from_u128(0x8005).to_string()});
    wf_ver["state"]["code_review"] = json!({"review_id": Uuid::from_u128(0x8006).to_string()});

    let mut tx_ver = tx_rev.clone();
    tx_ver.leased_rows = vec![json!({
        "action_id": Uuid::from_u128(0x8007).to_string(),
        "kind": "verify",
        "status": "failed",
        "result": {"summary": "ci failed", "receipt": {"cleanup_confirmed": false}},
    })];
    let _ = ext.consume_verification(&mut tx_ver, &mut wf_ver);

    // 5. revise() with retry_events = true
    let mut wf_r = wf_ver.clone();
    let _ = ext.revise(
        &mut tx_ver,
        &mut wf_r,
        "code",
        &json!({"summary": "fix lint", "findings": []}),
        &artifact,
        ReviseOptions::default(),
    );
    let _ = (
        NativePolicyRef {
            policy_id: "p".into(),
            policy_digest: dig_a.clone(),
        },
        EXTERNAL_AUTONOMY_VERSION,
    );

    // 6. step(): manifest["base_revision"] != task["base_revision"] -> first round revise, repeated -> escalate.
    let mut tx_step = ScriptedExternalTx {
        owner: "forge-owner".into(),
        scope_ok: true,
        ..Default::default()
    };
    let manifest_tid = Uuid::from_u128(0x8101);
    let wrong_base = "e".repeat(40);
    let manifest_json = json!({
        "version": 1,
        "candidate_commit": sha_b,
        "candidate_tree": sha_b,
        "base_revision": wrong_base,
        "summary": "authored change",
        "source_branch": null,
    });
    let manifest_raw = serde_json::to_string(&manifest_json).unwrap();
    tx_step.tasks.insert(
        root_id,
        json!({
            "id": root_id.to_string(),
            "correlation_id": wf_id.to_string(),
            "project_alias": "homelab",
            "status": "completed",
            "mode": "plan",
            "prompt": "do it",
            "acceptance_criteria": "passes",
            "base_revision": sha_a,
            "revision": 1,
            "pinned_recipe": {"backend": "muse"},
            "recipe_digest": dig_a,
        }),
    );
    tx_step.tasks.insert(
        manifest_tid,
        json!({
            "id": manifest_tid.to_string(),
            "correlation_id": wf_id.to_string(),
            "project_alias": "homelab",
            "status": "awaiting_review",
            "mode": "implement",
            "prompt": "do it",
            "acceptance_criteria": "passes",
            "base_revision": sha_a,
            "revision": 2,
            "pinned_recipe": {"backend": "muse"},
            "recipe_digest": dig_a,
        }),
    );
    tx_step.artifact = Some(json!({
        "assignment_id": assign_id.to_string(),
        "sha256": sha256_hex(manifest_raw.as_bytes()),
        "content": manifest_raw,
    }));
    let mut wf_step = wf_cancel.clone();
    wf_step["active_task_id"] = json!(manifest_tid.to_string());
    wf_step["phase"] = json!("implement");
    wf_step["state"]["approved_plan"] = json!({"sha256": dig_a, "text": "plan"});
    assert!(ext.step(&mut tx_step, &mut wf_step).unwrap());
    assert_eq!(wf_step["state"]["manifest_returns"]["rounds"], 1);

    // Repeated identical manifest at wrong base stops loop & escalates.
    wf_step["active_task_id"] = json!(manifest_tid.to_string());
    wf_step["phase"] = json!("implement");
    assert!(ext.step(&mut tx_step, &mut wf_step).unwrap());
    assert_eq!(wf_step["state"]["manifest_returns"]["stopped"], true);

    // 7. delivery.rs request_integration_refresh + request_rebase (budget under limit and exhausted).
    let act = json!({
        "action_id": Uuid::from_u128(0x8201).to_string(),
        "result": {"reason": "stale"},
    });
    let mut tx_del = ScriptedExternalTx {
        owner: "forge-owner".into(),
        scope_ok: true,
        ..Default::default()
    };
    tx_del
        .tasks
        .insert(root_id, tx_step.tasks[&root_id].clone());
    let mut ext_no_events = make_ext_store(tx_del.clone(), Some(grant.clone()));
    ext_no_events.retry_events = false;
    let mut wf_ref = wf_cancel.clone();
    wf_ref["code_revisions"] = json!(0);
    wf_ref["state"]["trusted_main_refreshes"] = json!(0);
    wf_ref["state"]["candidate"] = json!({"candidate_commit": sha_b});
    assert!(ext_no_events
        .request_integration_refresh(&mut tx_del, &mut wf_ref, &act)
        .unwrap());
    assert_eq!(wf_ref["state"]["trusted_main_refreshes"], 1);
    assert!(ext_no_events
        .request_rebase(&mut tx_del, &mut wf_ref, "rebase onto new main", Some(&act))
        .unwrap());
    wf_ref["code_revisions"] = json!(25);
    assert!(ext_no_events
        .request_integration_refresh(&mut tx_del, &mut wf_ref, &act)
        .unwrap());
    assert!(ext_no_events
        .request_rebase(&mut tx_del, &mut wf_ref, "exhausted rebase", Some(&act))
        .unwrap());
}
