//! Batch 7D offline tests for `forge-work`: `WorkflowStore::revive_workflow`,
//! `WorkflowStore::{retry_native_timeout, recover_native_timeouts}`, and
//! `OwnerControlProvider::review_decide`.

use std::rc::Rc;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::decision_requests::{ReviewDecideRequest, ReviewDecision};
use crate::execution_policy::sha256_canonical;
use crate::owner_control::{
    owner_source_key, verification_source_key, OwnerControlProvider, OWNER_CODE_RESUME,
    OWNER_VERIFY_RETRY,
};
use crate::reviewer_correction::resume_intent_digest;
use crate::revival::{REVIVAL_POLICY, REVIVAL_SOURCE_PREFIX};
use crate::work_error::WorkError;
use crate::workflow::{
    actor_json, native_deadline_phase, operator_actor, CoordinatorConfig, WorkflowStore,
    NATIVE_DEADLINE_EVENT_POLICY, NATIVE_DEADLINE_POLICY, NATIVE_DEADLINE_RETRIES,
    NATIVE_POLICY_DIGESTS,
};
use crate::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy};
use crate::workflow_tx_double::{
    build_recipe, build_store, repair_policy_json, SampleCatalog, ScriptedTx, ScriptedTxFactory,
};

fn v1_repair_policy() -> Value {
    json!({
        "version": "forge-repair-v1",
        "max_rounds": 20,
        "max_stagnant_rounds": 20,
        "max_infrastructure_retries": 20,
        "required_hosted_checks": ["make-ci"],
    })
}

fn build_owner_store(tx: ScriptedTx, retry_events: bool) -> WorkflowStore {
    let policy = ProjectWorkflowPolicy::new("codex-author", "codex-reviewer", 20, false).unwrap();
    let prof = |alias: &str| {
        (
            alias.to_string(),
            CatalogProfile {
                execution_enabled: true,
                backend: "codex".into(),
                model: "gpt-5".into(),
                backup_models: vec![],
                quota_handoff_profile: None,
            },
        )
    };
    let cfg = CoordinatorConfig {
        owner: "forge-owner".into(),
        allowed_projects: vec!["homelab".into()],
        allowed_modes: vec!["plan".into(), "review".into(), "implement".into()],
        max_pending: 8,
        profiles: vec![prof("codex-author"), prof("codex-reviewer")],
        project_workflows: vec![("homelab".into(), policy)],
        repair_policy: v1_repair_policy(),
        workflow_policy_compatibility: "forge-autonomy-v1".into(),
    };
    WorkflowStore::new(
        cfg,
        Box::new(SampleCatalog {
            author: "codex-author".into(),
            reviewer: "codex-reviewer".into(),
        }),
        Box::new(ScriptedTxFactory(tx)),
        Box::new(|_: Option<&str>, _: Option<&str>, _: Option<&str>| true),
        retry_events,
    )
}

fn base_snapshot() -> Value {
    let plan = build_recipe("plan");
    let implement = build_recipe("implement");
    let review = build_recipe("review");
    json!({
        "author_profile": "codex-author",
        "reviewer_profile": "codex-reviewer",
        "max_plan_revisions": 20,
        "max_code_revisions": 20,
        "auto_merge": false,
        "repair_policy": repair_policy_json(),
        "recipes": {
            "author_plan": {"digest": plan.digest, "recipe": plan.to_dict()},
            "author_implement": {"digest": implement.digest, "recipe": implement.to_dict()},
            "reviewer_review": {"digest": review.digest, "recipe": review.to_dict()},
        }
    })
}

fn ready_rows() -> Vec<Value> {
    vec![json!({
        "projects": ["homelab"],
        "profiles": [
            {
                "alias": "codex-author",
                "backend": "codex",
                "model": "gpt-5",
                "modes": ["plan", "implement"],
            },
            {
                "alias": "codex-reviewer",
                "backend": "codex",
                "model": "gpt-5",
                "modes": ["review"],
            },
        ],
    })]
}

#[test]
fn revive_workflow_covers_validation_replay_refusals_and_revival() {
    let wf_id = Uuid::from_u128(0x9101);
    let root_id = Uuid::from_u128(0x9102);
    let plan_dec_id = Uuid::from_u128(0x9103);
    let base_sha = "a".repeat(40);
    let mut snapshot = base_snapshot();
    snapshot["repair_policy"] = v1_repair_policy();

    let wf_escalated = json!({
        "workflow_id": wf_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "root_task_id": root_id.to_string(),
        "phase": "escalated",
        "enabled": false,
        "escalation_reason": "stopped",
        "policy_digest": NATIVE_POLICY_DIGESTS[0],
        "snapshot": snapshot,
    });
    let root_task = json!({
        "id": root_id.to_string(),
        "base_revision": base_sha,
        "title": "implement parser",
        "prompt": "do parser",
        "acceptance_criteria": "tests pass",
        "auto_repair": true,
        "review_required": true,
        "plan_decision_id": plan_dec_id.to_string(),
    });
    let plan_decision = json!({
        "decision_id": plan_dec_id.to_string(),
        "task_id": root_id.to_string(),
        "decision": "resume",
    });

    // 1. Unknown project -> 404.
    let s_empty = build_store(
        ScriptedTx::default(),
        "codex-author",
        "codex-reviewer",
        false,
    );
    assert!(s_empty
        .revive_workflow("unknown", wf_id, "rev-1", "resume now", None)
        .is_err());

    // 2. Idempotent replay & conflict & incomplete previous action.
    let actor = operator_actor("forge-owner");
    let source_key = format!("{REVIVAL_SOURCE_PREFIX}rev-replay");
    let replay_intent = json!({
        "policy": REVIVAL_POLICY,
        "workflow_id": wf_id.to_string(),
        "project_alias": "homelab",
        "idempotency_key": "rev-replay",
        "note": "resume now",
        "actor": actor_json(&actor),
    });
    let mut tx_rep = ScriptedTx {
        owner: "forge-owner".into(),
        workflow: Some(wf_escalated.clone()),
        ..Default::default()
    };
    tx_rep.actions.insert(
        source_key.clone(),
        json!({
            "intent": replay_intent,
            "status": "completed",
            "finish_receipt": {"receipt": {"status": "revived", "idempotency": true}},
        }),
    );
    let store_rep = build_store(tx_rep.clone(), "codex-author", "codex-reviewer", false);
    let rep_out = store_rep
        .revive_workflow("homelab", wf_id, "rev-replay", "resume now", None)
        .unwrap();
    assert_eq!(rep_out["idempotency"], true);
    assert!(store_rep
        .revive_workflow("homelab", wf_id, "rev-replay", "different note", None)
        .is_err());
    tx_rep.actions.get_mut(&source_key).unwrap()["status"] = json!("running");
    let store_incomp = build_store(tx_rep, "codex-author", "codex-reviewer", false);
    assert!(store_incomp
        .revive_workflow("homelab", wf_id, "rev-replay", "resume now", None)
        .is_err());

    // 3. Refusals: not_escalated, attempt_live, operator_cancelled, plan_not_approved, revival_limit.
    let mut wf_enabled = wf_escalated.clone();
    wf_enabled["enabled"] = json!(true);
    let s_not_esc = build_store(
        ScriptedTx {
            workflow: Some(wf_enabled),
            ..Default::default()
        },
        "codex-author",
        "codex-reviewer",
        false,
    );
    assert_eq!(
        s_not_esc
            .revive_workflow("homelab", wf_id, "k1", "note", None)
            .unwrap()["reason"],
        "not_escalated"
    );

    let s_live = build_store(
        ScriptedTx {
            workflow: Some(wf_escalated.clone()),
            revival_live: true,
            ..Default::default()
        },
        "codex-author",
        "codex-reviewer",
        false,
    );
    assert_eq!(
        s_live
            .revive_workflow("homelab", wf_id, "k2", "note", None)
            .unwrap()["reason"],
        "attempt_live"
    );

    let s_canc = build_store(
        ScriptedTx {
            workflow: Some(wf_escalated.clone()),
            operator_cancelled: true,
            ..Default::default()
        },
        "codex-author",
        "codex-reviewer",
        false,
    );
    assert_eq!(
        s_canc
            .revive_workflow("homelab", wf_id, "k3", "note", None)
            .unwrap()["reason"],
        "operator_cancelled"
    );

    let s_no_plan = build_store(
        ScriptedTx {
            workflow: Some(wf_escalated.clone()),
            ..Default::default()
        },
        "codex-author",
        "codex-reviewer",
        false,
    );
    assert_eq!(
        s_no_plan
            .revive_workflow("homelab", wf_id, "k4", "note", None)
            .unwrap()["reason"],
        "plan_not_approved"
    );

    let mut tx_lim = ScriptedTx {
        workflow: Some(wf_escalated.clone()),
        action_prefix_count: 10,
        ..Default::default()
    };
    tx_lim.tasks.insert(root_id, root_task.clone());
    tx_lim
        .plan_decisions
        .insert(plan_dec_id, plan_decision.clone());
    let s_lim = build_store(tx_lim.clone(), "codex-author", "codex-reviewer", false);
    assert_eq!(
        s_lim
            .revive_workflow("homelab", wf_id, "k5", "note", None)
            .unwrap()["reason"],
        "revival_limit"
    );

    // 4. Happy path revival inserts queued task, decide action, and events.
    tx_lim.action_prefix_count = 0;
    let s_ok = build_store(tx_lim.clone(), "codex-author", "codex-reviewer", false);
    let revived = s_ok
        .revive_workflow("homelab", wf_id, "k6", "restart safely", None)
        .unwrap();
    assert_eq!(revived["status"], "revived");
    assert_eq!(tx_lim.inserted_tasks.borrow().len(), 1);
}

#[test]
fn retry_native_timeout_and_recover_native_timeouts_cover_legacy_and_event_paths() {
    let wf_id = Uuid::from_u128(0x9201);
    let task_id = Uuid::from_u128(0x9202);
    let att_id = Uuid::from_u128(0x9203);
    let rec_id = Uuid::from_u128(0x9204);
    let plan_dec_id = Uuid::from_u128(0x9205);
    let legacy_act_id = Uuid::from_u128(0x9206);
    let legacy_rec_id = Uuid::from_u128(0x9207);
    let implement = build_recipe("implement");
    let mut snapshot = base_snapshot();
    snapshot["repair_policy"] = v1_repair_policy();

    let workflow = json!({
        "workflow_id": wf_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "root_task_id": task_id.to_string(),
        "phase": "escalated",
        "enabled": false,
        "escalation_reason": "Agent stopped: needs_reconcile",
        "policy_digest": NATIVE_POLICY_DIGESTS[0],
        "snapshot": snapshot,
        "plan_revisions": 0,
        "code_revisions": 0,
    });
    let task = json!({
        "id": task_id.to_string(),
        "workflow_id": wf_id.to_string(),
        "project_alias": "homelab",
        "mode": "implement",
        "status": "needs_reconcile",
        "revision": 2,
        "workflow_required": true,
        "latest_attempt_id": att_id.to_string(),
        "plan_decision_id": plan_dec_id.to_string(),
        "agent_profile": "codex-author",
        "recipe_digest": implement.digest,
        "pinned_recipe": implement.to_dict(),
    });
    let attempt = json!({
        "attempt_id": att_id.to_string(),
        "phase": "stopped",
        "reservation_active": false,
        "unit_name": "forge-unit-1",
        "started_at": "2026-12-01T00:00:00Z",
        "deadline_at": "2026-12-01T00:10:00Z",
        "finished_at": "2026-12-01T00:10:05Z",
        "recipe_digest": implement.digest,
        "pinned_recipe": implement.to_dict(),
    });
    let receipt_row = json!({
        "receipt_id": rec_id.to_string(),
        "attempt_id": att_id.to_string(),
        "task_revision": 2,
        "workspace_digest": "w".repeat(64),
        "created_at": "2026-12-01T00:10:06Z",
        "stop_proof": {
            "source": "systemd",
            "scope_stopped": true,
            "unit_name": "forge-unit-1",
            "checked_at": "2026-12-01T00:10:04Z",
        },
    });
    let legacy_att_id = Uuid::from_u128(0x9208);
    let legacy_finish_receipt = json!({
        "task_id": task_id.to_string(),
        "status": "queued",
        "revision": 2,
    });
    let legacy_action = json!({
        "action_id": legacy_act_id.to_string(),
        "source_key": format!("native-deadline-retry:{legacy_att_id}"),
        "intent": {
            "source_attempt_id": legacy_att_id.to_string(),
            "reconciliation_receipt_id": legacy_rec_id.to_string(),
            "source_revision": 1,
            "max_native_deadline_retries": NATIVE_DEADLINE_RETRIES,
            "workspace_digest": "e".repeat(64),
            "idempotency_key": "legacy-k",
        },
        "finish_receipt": {
            "status": "native_deadline_retried",
            "receipt": legacy_finish_receipt,
        },
    });
    let retained_receipt = json!({
        "attempt_id": legacy_att_id.to_string(),
        "task_revision": 1,
        "workspace_digest": "e".repeat(64),
        "receipt_json": legacy_finish_receipt,
    });

    // 1. Validation & not_reviewable / reconcile_required branches.
    let mut tx_ok = ScriptedTx {
        owner: "forge-owner".into(),
        workflow: Some(workflow.clone()),
        attempt: Some(attempt.clone()),
        receipt: Some(receipt_row.clone()),
        deadline_witnessed: true,
        readiness_rows: ready_rows(),
        legacy_deadline_actions: vec![legacy_action],
        retained_resume_receipt: Some(retained_receipt),
        ..Default::default()
    };
    tx_ok.tasks.insert(task_id, task.clone());

    let s_no_ev = build_store(tx_ok.clone(), "codex-author", "codex-reviewer", false);
    assert!(s_no_ev
        .retry_native_timeout("homelab", task_id, 0, rec_id, "bad rev", "")
        .is_err());
    assert!(s_no_ev
        .retry_native_timeout("homelab", task_id, 99, rec_id, "nt-k", "")
        .is_err());

    // Legacy retry_events = false success path.
    let out1 = s_no_ev
        .retry_native_timeout("homelab", task_id, 2, rec_id, "nt-k1", "timed out")
        .unwrap();
    assert_eq!(out1["status"], "queued");

    // 2. retry_events = true with legacy action adoption -> ResumeNativeRetry.
    let s_ev = build_store(tx_ok.clone(), "codex-author", "codex-reviewer", true);
    let out2 = s_ev
        .retry_native_timeout("homelab", task_id, 2, rec_id, "nt-k2", "")
        .unwrap();
    assert_eq!(out2["status"], "queued");

    // 3. Exhausted native deadline event escalates and returns needs_attention.
    let mut tx_exh = tx_ok.clone();
    tx_exh.event_get = Some(json!({
        "event_id": Uuid::from_u128(0x7001).to_string(),
        "used": 20,
        "limit": 20,
        "status": "open",
    }));
    let s_exh = build_store(tx_exh, "codex-author", "codex-reviewer", true);
    let out_exh = s_exh
        .retry_native_timeout("homelab", task_id, 2, rec_id, "nt-k3", "")
        .unwrap();
    assert_eq!(out_exh["reason"], "native_deadline_event_exhausted");

    // 4. Idempotent replay hit and conflict on action_by_source.
    let replay_intent = json!({
        "policy": NATIVE_DEADLINE_EVENT_POLICY,
        "max_native_deadline_retries": crate::retry_policy::AGENT_RETRY_LIMIT,
        "phase_id": native_deadline_phase(task_id),
        "task_id": task_id.to_string(),
        "source_attempt_id": att_id.to_string(),
        "source_revision": 2,
        "reconciliation_receipt_id": rec_id.to_string(),
        "workspace_digest": "w".repeat(64),
        "idempotency_key": "nt-replay",
        "note": "",
    });
    let mut tx_rep = tx_ok.clone();
    tx_rep.actions.insert(
        format!("native-deadline-retry:{att_id}"),
        json!({
            "intent": replay_intent,
            "status": "completed",
            "finish_receipt": {"receipt": {"status": "queued", "replayed": true}},
        }),
    );
    let s_rep = build_store(tx_rep, "codex-author", "codex-reviewer", true);
    assert_eq!(
        s_rep
            .retry_native_timeout("homelab", task_id, 2, rec_id, "nt-replay", "")
            .unwrap()["replayed"],
        true
    );
    assert!(s_rep
        .retry_native_timeout("homelab", task_id, 2, rec_id, "other-k", "")
        .is_err());

    // 5. recover_native_timeouts handles candidate (Rejected ignored cleanly).
    let mut tx_cand = tx_ok;
    tx_cand.native_timeout_candidates = vec![json!({
        "project_alias": "homelab",
        "id": task_id.to_string(),
        "revision": 99,
        "receipt_id": rec_id.to_string(),
        "attempt_id": att_id.to_string(),
    })];
    let s_cand = build_store(tx_cand, "codex-author", "codex-reviewer", true);
    assert!(s_cand.recover_native_timeouts().is_ok());
    let _ = WorkError::not_found("x");
    let _ = NATIVE_DEADLINE_POLICY;
}

#[test]
fn owner_control_review_decide_covers_replay_and_preparation_transition() {
    let wf_id = Uuid::from_u128(0x9301);
    let task_id = Uuid::from_u128(0x9302);
    let root_id = Uuid::from_u128(0x9303);
    let old_att_id = Uuid::from_u128(0x9304);
    let cur_att_id = Uuid::from_u128(0x9305);
    let prev_rev_id = Uuid::from_u128(0x9306);
    let cur_rev_id = Uuid::from_u128(0x9307);
    let rec_id = Uuid::from_u128(0x9308);
    let owner_act_id = Uuid::from_u128(0x9309);
    let build_act_id = Uuid::from_u128(0x930a);
    let plan_dec_id = Uuid::from_u128(0x930b);
    let implement = build_recipe("implement");
    let mut snapshot = base_snapshot();
    snapshot["repair_policy"] = v1_repair_policy();
    let base_sha = "a".repeat(40);
    let cand_sha = "b".repeat(40);
    let main_sha = "c".repeat(40);
    let res_sha = "d".repeat(64);
    let gate_sha = "e".repeat(64);

    let owner_req = json!({
        "project_alias": "homelab",
        "task_id": task_id.to_string(),
        "expected_revision": 2,
        "agent_profile": "codex-author",
        "reconciliation_receipt_id": rec_id.to_string(),
        "note": "owner resume",
        "idempotency_key": "owner-idem-1",
    });
    let owner_receipt = json!({
        "project_alias": "homelab",
        "task_id": task_id.to_string(),
        "revision": 3,
        "status": "queued",
    });
    let owner_digest = resume_intent_digest(
        "homelab",
        &task_id.to_string(),
        2,
        "codex-author",
        &rec_id.to_string(),
        "owner resume",
    );
    let owner_action = json!({
        "action_id": owner_act_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "status": "completed",
        "created_at": "2026-12-01T00:01:00Z",
        "intent": {
            "policy": OWNER_CODE_RESUME,
            "workflow_id": wf_id.to_string(),
            "policy_digest": NATIVE_POLICY_DIGESTS[0],
            "recipe_digest": implement.digest,
            "plan_revisions": 0,
            "source_attempt_id": old_att_id.to_string(),
            "review_id": prev_rev_id.to_string(),
            "repair_rounds": 1,
            "stagnant_rounds": 0,
            "request": owner_req,
        },
        "finish_receipt": {
            "status": "owner_continued",
            "receipt": owner_receipt,
        },
    });
    let delivery_failure = json!({
        "version": 1,
        "tested_candidate": cand_sha,
        "current_main": main_sha,
        "build": {
            "provider": "jenkins",
            "job": "forge-native-candidate",
            "action_id": build_act_id.to_string(),
            "queue_id": 12,
            "build_number": 7,
        },
        "conflict_paths": [],
    });
    let verification = json!({
        "delivery_failure": delivery_failure,
        "checks_passed": false,
        "cleanup_confirmed": true,
        "repair_requires_new_workspace": true,
        "integration_base": main_sha,
        "checks": [
            {"check_id": "make-ci", "status": "not_run", "head_sha": cand_sha},
            {"check_id": "browser-acceptance", "status": "not_run", "head_sha": cand_sha},
            {"check_id": "agent-runner-tests", "status": "not_run", "head_sha": cand_sha},
        ],
    });
    let latest_rev = json!({
        "review_id": cur_rev_id.to_string(),
        "phase": "local",
        "status": "handoff",
        "reason": "no_progress",
        "attempt_id": cur_att_id.to_string(),
        "previous_review_id": prev_rev_id.to_string(),
        "source_revision": 5,
        "base_revision": base_sha,
        "plan_decision_id": plan_dec_id.to_string(),
        "scope_plan_decision_id": plan_dec_id.to_string(),
        "candidate_commit": cand_sha,
        "gate_manifest_sha256": gate_sha,
        "reconciliation_receipt_id": rec_id.to_string(),
        "infrastructure_retries": 0,
        "parent_result_sha256": res_sha,
        "workspace_digest": "w".repeat(64),
        "round": 1,
        "stagnant_rounds": 0,
        "verification": verification,
        "finish_token": "tok-1",
        "finish_receipt": {
            "status": "handoff",
            "review_id": cur_rev_id.to_string(),
            "outcome": {
                "disposition": "handoff",
                "reason": "no_progress",
                "candidate_commit": cand_sha,
                "gate_manifest_sha256": gate_sha,
                "verification": verification,
                "findings": [{
                    "diagnostic_code": "main_ancestor_required",
                    "check_id": "main-integration",
                    "evidence_digest": "f".repeat(64),
                    "actual": serde_json::to_string(&delivery_failure).unwrap(),
                }],
            },
        },
    });
    let mut tx = ScriptedTx {
        owner: "forge-owner".into(),
        workflow: Some(json!({
            "workflow_id": wf_id.to_string(),
            "owner_id": "forge-owner",
            "project_alias": "homelab",
            "root_task_id": root_id.to_string(),
            "phase": "escalated",
            "enabled": false,
            "escalation_reason": "no_progress",
            "policy_digest": NATIVE_POLICY_DIGESTS[0],
            "snapshot": snapshot,
            "plan_revisions": 0,
        })),
        latest_review: Some(latest_rev),
        attempt: Some(json!({
            "attempt_id": cur_att_id.to_string(),
            "phase": "stopped",
            "reservation_active": false,
            "started_at": "2026-12-01T00:02:00Z",
            "published_at": "2026-12-01T00:03:00Z",
            "result_sha256": res_sha,
            "unit_name": "unit-owner",
            "pinned_recipe": implement.to_dict(),
            "recipe_digest": implement.digest,
        })),
        receipt: Some(json!({
            "receipt_id": rec_id.to_string(),
            "attempt_id": cur_att_id.to_string(),
            "task_revision": 5,
            "workspace_digest": "w".repeat(64),
            "created_at": "2026-12-01T00:04:00Z",
            "stop_proof": {
                "source": "systemd",
                "scope_stopped": true,
                "unit_name": "unit-owner",
                "checked_at": "2026-12-01T00:03:30Z",
            },
        })),
        budget: Some(json!({
            "policy": v1_repair_policy(),
            "repair_rounds": 1,
            "stagnant_rounds": 0,
        })),
        owner_capability: Some(json!({
            "policy": OWNER_CODE_RESUME,
            "schema_version": 26,
            "migration": "coding_owner_continuation",
            "same_task": true,
            "repair_fenced": true,
        })),
        readiness_rows: ready_rows(),
        ..Default::default()
    };
    tx.tasks.insert(
        task_id,
        json!({
            "id": task_id.to_string(),
            "workflow_id": wf_id.to_string(),
            "repair_root_task_id": root_id.to_string(),
            "project_alias": "homelab",
            "workflow_required": true,
            "revision": 5,
            "status": "awaiting_review",
            "mode": "implement",
            "auto_repair": false,
            "agent_profile": "codex-author",
            "latest_attempt_id": cur_att_id.to_string(),
            "base_revision": base_sha,
            "plan_decision_id": plan_dec_id.to_string(),
            "scope_plan_decision_id": plan_dec_id.to_string(),
            "pinned_recipe": implement.to_dict(),
            "recipe_digest": implement.digest,
        }),
    );
    tx.artifacts
        .insert((task_id, cur_att_id), json!({"result_sha256": res_sha}));
    tx.actions.insert(owner_source_key(wf_id), owner_action);
    tx.control_receipts.insert(
        "owner-idem-1".into(),
        json!({
            "action": "resume",
            "receipt_json": owner_receipt,
            "intent_digest": owner_digest,
        }),
    );

    let cmd = ReviewDecideRequest {
        project_alias: "homelab".into(),
        task_id,
        expected_revision: 5,
        review_id: cur_rev_id,
        decision: ReviewDecision::RetryInfrastructure,
        agent_profile: Some("codex-author".into()),
        note: "retry ci".into(),
        idempotency_key: "rev-decide-1".into(),
        findings: json!([]),
        verified_finding_ids: vec![],
        recipe_digest: None,
        actor: operator_actor("forge-owner"),
    };

    // 1. Non-RetryInfrastructure returns Ok(None).
    let mut non_infra = cmd.clone();
    non_infra.decision = ReviewDecision::Approve;
    let provider = OwnerControlProvider::new(Rc::new(build_owner_store(tx.clone(), true)), None);
    assert!(provider.review_decide(&non_infra).unwrap().is_none());

    // 2. Happy path ReviewPreparation succeeds.
    let res = provider.review_decide(&cmd).unwrap().unwrap();
    assert_eq!(res["status"], "queued");

    // 3. Prior verification action replay path returns saved receipt cleanly.
    let req_doc = json!({
        "project_alias": "homelab",
        "task_id": task_id.to_string(),
        "expected_revision": 5,
        "review_id": cur_rev_id.to_string(),
        "decision": "retry_infrastructure",
        "agent_profile": "codex-author",
        "note": "retry ci",
        "idempotency_key": "rev-decide-1",
        "findings": [],
        "verified_finding_ids": [],
    });
    let req_dig = crate::owner_reverification::request_digest(&req_doc);
    let saved = json!({"status": "queued", "replayed": true});
    let mut tx_rep = tx;
    tx_rep.actions.insert(
        verification_source_key(wf_id),
        json!({
            "owner_id": "forge-owner",
            "project_alias": "homelab",
            "status": "completed",
            "intent": {"policy": OWNER_VERIFY_RETRY, "request": req_doc},
            "finish_receipt": {"status": "owner_verification_queued", "receipt": saved},
        }),
    );
    tx_rep.control_receipts.insert(
        "rev-decide-1".into(),
        json!({
            "action": "review_decide",
            "intent_digest": req_dig,
            "receipt_json": saved,
            "base_revision": 5,
            "result_revision": 6,
        }),
    );
    let rep_provider = OwnerControlProvider::new(Rc::new(build_owner_store(tx_rep, true)), None);
    assert_eq!(
        rep_provider.review_decide(&cmd).unwrap().unwrap()["replayed"],
        true
    );
    let _ = sha256_canonical(&json!({}));
}
