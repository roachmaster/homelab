use super::*;
use crate::retry_events::{RetryEvents, RetryScope};

#[test]
fn prepare_title_collapses_and_bounds() {
    assert_eq!(
        prepare_title("  hello   world  \nsecond").unwrap(),
        "hello world"
    );
    assert!(prepare_title("  \n  ").is_err());
    let long = "x".repeat(200);
    assert_eq!(prepare_title(&long).unwrap().chars().count(), 128);
}

/// A WorkflowTx stub: only the scope and the two authority
/// probes are live; everything else is unimplemented, so a
/// guard that unexpectedly reaches the database fails loudly.
struct StubTx {
    scope: u64,
    lease: Option<(String, Option<String>, bool)>,
    state: Option<(bool, String)>,
}

macro_rules! unused {
    ($name:ident, $($t:ty),* => $r:ty) => {
        fn $name(&mut self, $(_: $t),*) -> $r { unimplemented!() }
    };
}

impl RetryEvents for StubTx {
    unused!(observe_failure, &RetryScope, &str, &str, &str, &[String], &str, &[String] => Result<Value, WorkError>);
    unused!(reserve, Uuid, &str => Result<Value, WorkError>);
    unused!(resolve_verified, &RetryScope, &str, &str, &str, Option<&str> => Result<Value, WorkError>);
    unused!(resolve_open_scope, &RetryScope => Result<i64, WorkError>);
    unused!(adopt_legacy, Uuid, i64, &str, &str => Result<Value, WorkError>);
    unused!(bind_review, Uuid, Uuid, &str => Result<(), WorkError>);
    unused!(get, Uuid => Result<Value, WorkError>);
    unused!(project, &RetryScope => Result<Option<Value>, WorkError>);
}

impl WorkflowTx for StubTx {
    fn scope_id(&self) -> u64 {
        self.scope
    }
    fn owner(&self) -> &str {
        "owner"
    }
    fn action_lease_state(
        &mut self,
        _action_id: Uuid,
    ) -> Result<Option<(String, Option<String>, bool)>, WorkError> {
        Ok(self.lease.clone())
    }
    fn workflow_state(&mut self, _workflow_id: Uuid) -> Result<Option<(bool, String)>, WorkError> {
        Ok(self.state.clone())
    }
    unused!(project_lock, &str => Result<(), WorkError>);
    unused!(savepoint, &str => Result<(), WorkError>);
    unused!(rollback_to_savepoint, &str => Result<(), WorkError>);
    unused!(release_savepoint, &str => Result<(), WorkError>);
    unused!(notify_jobs, => Result<(), WorkError>);
    unused!(insert_event, &str, Uuid, &str, Value, &Actor, Option<&str>, Option<&str>, bool => Result<(), WorkError>);
    unused!(workflow, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(task, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(task_in_project, &str, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(tasks_of_workflow, Uuid => Result<Vec<Value>, WorkError>);
    unused!(lock_workflow_tasks, Uuid => Result<(), WorkError>);
    unused!(workflow_review, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(action, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(action_by_source, Uuid, &str, &str => Result<Option<Value>, WorkError>);
    unused!(actions_by_source_prefix, Uuid, Option<&str>, &str => Result<Vec<Value>, WorkError>);
    unused!(count_actions_by_source_prefix, Uuid, Option<&str>, &str => Result<i64, WorkError>);
    unused!(attempt, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(attempts_of_task, Uuid => Result<Vec<Value>, WorkError>);
    unused!(receipt_by_id, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(receipt_for_attempt, Uuid, Uuid, i64 => Result<Option<Value>, WorkError>);
    unused!(review_row, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(latest_local_review, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(plan_decision, Uuid => Result<Option<Value>, WorkError>);
    unused!(budget, &str, Uuid => Result<Option<Value>, WorkError>);
    unused!(readiness, Option<&[String]> => Result<Vec<Value>, WorkError>);
    unused!(role_granted, Uuid, &str, &str => Result<bool, WorkError>);
    unused!(policy_drifted, Uuid, &Value => Result<Option<bool>, WorkError>);
    unused!(artifact, Uuid, Uuid => Result<Value, WorkError>);
    unused!(owner_continuation_used, Uuid => Result<bool, WorkError>);
    unused!(revival_floor, Uuid => Result<Option<String>, WorkError>);
    unused!(retained_sources, Uuid => Result<Vec<Value>, WorkError>);
    unused!(queue_count, &str => Result<i64, WorkError>);
    unused!(max_review_no, &str, Uuid => Result<Option<i64>, WorkError>);
    unused!(review_identity, Uuid => Result<Option<(Uuid, Uuid)>, WorkError>);
    unused!(lock_task, Uuid => Result<(), WorkError>);
    unused!(lease_valid, Uuid => Result<bool, WorkError>);
    unused!(revival_live, Uuid => Result<bool, WorkError>);
    unused!(operator_cancelled, Uuid => Result<bool, WorkError>);
    unused!(insert_task, &Value => Result<(), WorkError>);
    unused!(queue_workflow_review, &Value => Result<Option<Uuid>, WorkError>);
    unused!(insert_action, &Value => Result<Uuid, WorkError>);
    unused!(insert_action_if_absent, &Value => Result<(), WorkError>);
    unused!(update_workflow, Uuid, &Value => Result<u64, WorkError>);
    unused!(update_task, Uuid, &Value => Result<u64, WorkError>);
    unused!(update_workflow_review, Uuid, &Value => Result<u64, WorkError>);
    unused!(update_action, Uuid, &Value => Result<u64, WorkError>);
    unused!(update_review_row, Uuid, &Value => Result<u64, WorkError>);
    unused!(set_workflow_phase, Uuid, &str => Result<Option<Uuid>, WorkError>);
    unused!(cancel_workflow_tasks, Uuid => Result<Vec<Value>, WorkError>);
    unused!(escalate_workflow_tasks, Uuid => Result<Vec<Value>, WorkError>);
    unused!(cancel_pending_actions, Uuid => Result<(), WorkError>);
    unused!(handoff_pending_actions, Uuid => Result<(), WorkError>);
    unused!(claim_action, &str => Result<Option<Value>, WorkError>);
    unused!(recover_workflows, => Result<Vec<Value>, WorkError>);
    unused!(recover_tasks, Uuid, &str => Result<Vec<Value>, WorkError>);
    unused!(peer_review_state, Uuid => Result<Option<Value>, WorkError>);
    unused!(reconciliation_exists, &str, Uuid, Uuid => Result<bool, WorkError>);
    unused!(latest_publication, Uuid => Result<Option<Value>, WorkError>);
    unused!(merge_action_active, Uuid => Result<bool, WorkError>);
    unused!(ensure_decide_action, Uuid, &str => Result<(), WorkError>);
    unused!(hosted_merge_candidates, Uuid => Result<Vec<Value>, WorkError>);
    unused!(insert_merge_action, Uuid, &str, Uuid, &str => Result<(), WorkError>);
    unused!(workflow_busy, Uuid, crate::workflow_tx::BusyCheck => Result<bool, WorkError>);
    unused!(writer_active, Uuid => Result<bool, WorkError>);
    unused!(amend_policy_available, => Result<bool, WorkError>);
    unused!(allowance_workflows, Option<(&str, Uuid)> => Result<Vec<Value>, WorkError>);
    unused!(allowance_manual_tasks, &Value, Option<(&str, Uuid)> => Result<Vec<Value>, WorkError>);
    unused!(amend_retry_allowance, &str, Uuid, &Value => Result<(), WorkError>);
    unused!(control_receipt, &str, Uuid, &str => Result<Option<Value>, WorkError>);
    unused!(deadline_witnessed, Uuid, Uuid, &str => Result<bool, WorkError>);
    unused!(blocked_event, Uuid, &str => Result<bool, WorkError>);
    unused!(sibling_failure, Uuid, Uuid => Result<bool, WorkError>);
    unused!(legacy_deadline_actions, Uuid, &str, Uuid, &str => Result<Vec<Value>, WorkError>);
    unused!(retained_resume_receipt, Uuid, Uuid, &str => Result<Option<Value>, WorkError>);
    unused!(action_by_source_review, Uuid, Uuid, &str, &str, bool => Result<Option<Value>, WorkError>);
    unused!(insert_workflow_review, &Value => Result<Uuid, WorkError>);
    unused!(insert_readiness_successor, Uuid, Uuid, &str => Result<Uuid, WorkError>);
    unused!(model_route_actions, &str, Uuid => Result<Vec<Value>, WorkError>);
    unused!(newer_plan_task_exists, &str, Uuid, Uuid, &str, bool => Result<bool, WorkError>);
    unused!(workflow_task_blocked, &str, Uuid => Result<bool, WorkError>);
    unused!(operator_cancel_event_exists, Uuid => Result<bool, WorkError>);
    unused!(successful_route_attempt, &str, Uuid, &str, &str => Result<Option<Uuid>, WorkError>);
    unused!(quota_resume_used, Uuid, &str => Result<i64, WorkError>);
    unused!(workflow_review_open, Uuid => Result<bool, WorkError>);
    unused!(plan_resume_exists, &str, Uuid, Uuid => Result<bool, WorkError>);
    unused!(readiness_for_worker, &str, Uuid, &str, &str => Result<Vec<Value>, WorkError>);
    unused!(binary_pin_busy, &str, Uuid, Uuid, &str => Result<bool, WorkError>);
    unused!(insert_action_returning, &Value => Result<Option<Uuid>, WorkError>);
    unused!(handoff_actions, &str, Uuid => Result<Vec<Value>, WorkError>);
    unused!(quota_source_attempt, &str, &str, &str => Result<Option<Value>, WorkError>);
    unused!(handoff_busy, Uuid, Uuid => Result<bool, WorkError>);
    unused!(latest_receipt, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(correction_receipt, &str, Uuid, Uuid, i64, Option<Uuid> => Result<Option<Value>, WorkError>);
    unused!(any_live_attempt, Uuid => Result<bool, WorkError>);
    unused!(correction_busy, Uuid, Option<Uuid> => Result<bool, WorkError>);
    unused!(correction_replay_actions, Uuid, Uuid, &str => Result<Vec<Value>, WorkError>);
    unused!(superseding_available, => Result<bool, WorkError>);
    unused!(superseding_busy, Uuid => Result<bool, WorkError>);
    unused!(deciding_action, Uuid, Uuid, &str => Result<Option<Value>, WorkError>);
    unused!(other_actions_busy, Uuid, Uuid => Result<bool, WorkError>);
    unused!(feedback_packet, Uuid, &str, Uuid => Result<Option<Value>, WorkError>);
    unused!(feedback_review, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(recovery_busy, Uuid, Uuid => Result<bool, WorkError>);
    unused!(recovery_budget, Uuid => Result<Value, WorkError>);
    unused!(recovery_attempt_ready, &str => Result<bool, WorkError>);
    unused!(feedback_resume_used, Uuid, &str => Result<i64, WorkError>);
    unused!(needs_reconcile_witness, &str, Uuid, &str, &str => Result<Option<Uuid>, WorkError>);
    unused!(previous_attempt_id, &str, Uuid, i64 => Result<Option<Uuid>, WorkError>);
    unused!(author_feedback_proof, Uuid, &str => Result<Option<Value>, WorkError>);
    unused!(owner_source_history, Uuid, &str, &str, &[String], i64 => Result<Vec<Value>, WorkError>);
    unused!(owner_followup_actions, &str, Uuid, &str, &str, &str, &str => Result<Vec<Value>, WorkError>);
    unused!(owner_followup_orphaned, Uuid, &str, &str => Result<bool, WorkError>);
    unused!(owner_workflow_busy, Uuid => Result<bool, WorkError>);
    unused!(deadline_retry_count, Uuid => Result<i64, WorkError>);
    unused!(verification_retries_sum, Uuid, Uuid => Result<i64, WorkError>);
    unused!(receipt_review_actions, &str, Uuid, &str, &[String] => Result<Vec<Value>, WorkError>);
    unused!(latest_review, &str, Uuid => Result<Option<Value>, WorkError>);
    unused!(peer_for_source_review, Uuid, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(decided_action_for_review, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(critic_attempt_binding, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(owner_capability, => Result<Option<Value>, WorkError>);
    unused!(insert_control_receipt, &str, Uuid, &str, &str, &str, i64, i64, &Value => Result<(), WorkError>);
    unused!(owner_queue_task, &str, Uuid, &str, Uuid, &str, &str => Result<Option<i64>, WorkError>);
    unused!(make_feedback, Uuid, Uuid, &str, &Value => Result<Option<Uuid>, WorkError>);
    unused!(feedback_by_id, Uuid => Result<Option<Value>, WorkError>);
    unused!(clear_pending_review, Uuid, Uuid => Result<u64, WorkError>);
    unused!(workflow_root, &str, Uuid => Result<Option<Uuid>, WorkError>);
    unused!(task_workflow, &str, Uuid => Result<Option<Uuid>, WorkError>);
    unused!(continuation_source, &str, Uuid, Uuid => Result<Value, WorkError>);
    unused!(delivery_head, &str => Result<Option<String>, WorkError>);
    unused!(continuation_receipt_action, Uuid, Uuid, Option<&str> => Result<Option<Uuid>, WorkError>);
    unused!(startup_action_intent, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(reviews_of_attempt, Uuid, Uuid => Result<Vec<Value>, WorkError>);
    unused!(result_chunk_count, Uuid => Result<i64, WorkError>);
    unused!(workflow_review_decided_plan, Uuid, Uuid, Uuid => Result<Vec<Value>, WorkError>);
    unused!(plan_receipt_digest, Uuid, Uuid, i64 => Result<Option<String>, WorkError>);
    unused!(materialization_markers, Uuid, Uuid => Result<Vec<Value>, WorkError>);
    unused!(plan_direction_busy, Uuid => Result<bool, WorkError>);
    unused!(unstarted_busy, Uuid, Uuid, Uuid => Result<bool, WorkError>);
    unused!(continuation_busy, Uuid => Result<bool, WorkError>);
    unused!(plan_source_present, => Result<bool, WorkError>);
    unused!(plan_lineage_busy, Uuid, Uuid, Uuid => Result<bool, WorkError>);
    unused!(cancel_receipt_exists, &str, &[Uuid] => Result<bool, WorkError>);
    unused!(verified_local_reviews, &str, Uuid => Result<Vec<Uuid>, WorkError>);
    unused!(postfix_event_state, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
}

fn rows() -> (Value, Value, Value, Value, Value) {
    let workflow_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let workflow = json!({
        "workflow_id": workflow_id.to_string(), "policy_digest": "p".repeat(64),
    });
    let action = json!({
        "action_id": Uuid::new_v4().to_string(), "lease_token": "tok",
    });
    let review = json!({
        "workflow_review_id": Uuid::new_v4().to_string(),
        "source_task_id": task_id.to_string(), "target_kind": "code",
        "source_revision": 3, "source_attempt_id": Uuid::new_v4().to_string(),
        "source_result_sha256": "a".repeat(64),
        "reviewer_task_id": Uuid::new_v4().to_string(),
        "reviewer_attempt_id": Uuid::new_v4().to_string(),
        "reviewer_result_sha256": "b".repeat(64),
    });
    let verdict = json!({"source_result_sha256": "a".repeat(64)});
    let task = json!({
        "id": task_id.to_string(), "workflow_id": workflow_id.to_string(),
        "status": "awaiting_review", "revision": 3,
        "latest_attempt_id": review["source_attempt_id"],
    });
    (workflow, action, review, verdict, task)
}

#[test]
fn delegated_authority_guards() {
    let (workflow, action, review, verdict, task) = rows();
    let mut tx = StubTx {
        scope: 7,
        lease: Some(("leased".to_string(), Some("tok".to_string()), true)),
        state: Some((true, "code_review".to_string())),
    };
    let authority = BoundDelegatedAuthority::new(&tx, &workflow, &action, &review, &verdict);
    assert!(authority.validate(&mut tx, &task, "code").is_ok());
    // Wrong kind, wrong task binding, stale scope all deny.
    assert_eq!(
        authority.validate(&mut tx, &task, "plan"),
        Err(WorkError::rejected(403, "denied"))
    );
    let mut other = task.clone();
    other["workflow_id"] = json!(Uuid::new_v4().to_string());
    assert_eq!(
        authority.validate(&mut tx, &other, "code"),
        Err(WorkError::rejected(403, "denied"))
    );
    let attestation = authority.attestation();
    assert_eq!(attestation["workflow_id"], workflow["workflow_id"]);
    assert_eq!(attestation["policy_digest"], workflow["policy_digest"]);
}

#[test]
fn delegated_authority_rejects_dead_lease_and_moved_task() {
    let (workflow, action, review, verdict, task) = rows();
    let mut tx = StubTx {
        scope: 7,
        lease: Some(("leased".to_string(), Some("tok".to_string()), false)),
        state: Some((true, "code_review".to_string())),
    };
    let authority = BoundDelegatedAuthority::new(&tx, &workflow, &action, &review, &verdict);
    assert_eq!(
        authority.validate(&mut tx, &task, "code"),
        Err(WorkError::rejected(409, "reconcile_required"))
    );
    tx.lease = Some(("leased".to_string(), Some("tok".to_string()), true));
    let mut moved = task.clone();
    moved["revision"] = json!(4);
    assert_eq!(
        authority.validate(&mut tx, &moved, "code"),
        Err(WorkError::rejected(409, "result_mismatch"))
    );
}

#[test]
fn apply_verdict_covers_plan_and_code_decisions_retry_events_and_handoffs() {
    use crate::canonical::sha256_hex;
    use crate::peer_review::{parse_review_target, validate_live_review_verdict};
    use crate::pinned_recipe::PinnedRecipe;
    use crate::workflow_tx_double::{build_store, ScriptedTx};

    fn make_ids(n: u128) -> String {
        Uuid::from_u128(n).to_string()
    }

    let wf_id = Uuid::from_u128(0x1001);
    let rev_id = Uuid::from_u128(0x1002);
    let critic_id = Uuid::from_u128(0x1003);
    let critic_att = Uuid::from_u128(0x1004);
    let src_task_id = Uuid::from_u128(0x1005);
    let src_att_id = Uuid::from_u128(0x1006);
    let src_rev_id = Uuid::from_u128(0x1007);
    let src_text = "the plan text";
    let src_sha = sha256_hex(src_text.as_bytes());

    let setup_tx = |kind: &str,
                    verdict_json: String|
     -> (WorkflowStore, ScriptedTx, Value, Value, Value, Value, Value) {
        let mut target = json!({
            "version": 1,
            "workflow_id": wf_id.to_string(),
            "workflow_review_id": rev_id.to_string(),
            "policy_digest": "a".repeat(64),
            "target_kind": kind,
            "reviewer_task_id": critic_id.to_string(),
            "author_profile": "codex-author",
            "reviewer_profile": "codex-reviewer",
            "source_task_id": src_task_id.to_string(),
            "source_attempt_id": src_att_id.to_string(),
            "source_result_sha256": src_sha,
            "source_revision": 1,
            "base_revision": if kind == "code" { "c".repeat(40) } else { "b".repeat(40) },
            "plan_revision": 0,
            "plan_decision_id": if kind == "code" { json!(make_ids(0x1008)) } else { Value::Null },
            "review_id": if kind == "code" { json!(src_rev_id.to_string()) } else { Value::Null },
            "candidate_commit": if kind == "code" { json!("c".repeat(40)) } else { Value::Null },
            "gate_manifest_sha256": if kind == "code" { json!("d".repeat(64)) } else { Value::Null },
            "workspace_digest": if kind == "code" { json!("e".repeat(64)) } else { Value::Null },
            "integration_base": if kind == "code" { json!("f".repeat(40)) } else { Value::Null },
            "source_text": src_text,
            "request_prompt": "review it",
            "acceptance_criteria": "",
            "findings": [],
            "verification": if kind == "code" {
                json!({
                    "checks_passed": true,
                    "toolchain": "stable",
                    "checks": [{"check_id": "make-ci", "status": "passed", "head_sha": "c".repeat(40)}],
                })
            } else {
                Value::Null
            },
            "approved_plan": if kind == "code" {
                json!({"attempt_id": make_ids(0x1009), "sha256": sha256_hex(b"plan"), "content": "plan"})
            } else {
                Value::Null
            },
        });
        let target_raw = serde_json::to_vec(&target).unwrap();
        let target_sha = sha256_hex(&target_raw);
        let parsed_target = parse_review_target(&target_raw, &target_sha).unwrap();
        let _ = (&mut target, &parsed_target);

        let recipe_entry = |mode: &str| {
            let r = crate::workflow_tx_double::build_recipe(mode);
            json!({"recipe": r.to_dict(), "digest": r.digest})
        };
        let workflow = json!({
            "workflow_id": wf_id.to_string(),
            "project_alias": "homelab",
            "policy_digest": "a".repeat(64),
            "root_task_id": src_task_id.to_string(),
            "plan_revisions": 0,
            "enabled": true,
            "phase": if kind == "plan" { "plan_review" } else { "code_review" },
            "snapshot": {
                "author_profile": "codex-author",
                "reviewer_profile": "codex-reviewer",
                "max_plan_revisions": 2,
                "max_code_revisions": 2,
                "recipes": {
                    "reviewer_review": recipe_entry("review"),
                    "author_plan": recipe_entry("plan"),
                    "author_implement": recipe_entry("implement"),
                }
            }
        });
        let mut tx = ScriptedTx {
            owner: "forge-owner".into(),
            scope: 11,
            workflow: Some(workflow.clone()),
            lease_state: Some(("leased".into(), Some("tok".into()), true)),
            lease_valid: true,
            ..Default::default()
        };
        let store = build_store(tx.clone(), "codex-author", "codex-reviewer", true);
        let snapshot = store.snapshot_of(&workflow).unwrap();
        let rev_recipe =
            PinnedRecipe::from_snapshot(&snapshot, "reviewer_review", store.native()).unwrap();
        let critic = json!({
            "id": critic_id.to_string(),
            "mode": "review",
            "agent_profile": "codex-reviewer",
            "recipe_digest": rev_recipe.digest,
            "workflow_review_id": rev_id.to_string(),
            "status": "awaiting_review",
            "latest_attempt_id": critic_att.to_string(),
        });
        let task = json!({
            "id": src_task_id.to_string(),
            "workflow_id": wf_id.to_string(),
            "project_alias": "homelab",
            "status": "awaiting_review",
            "revision": 1,
            "latest_attempt_id": src_att_id.to_string(),
            "latest_review_id": src_rev_id.to_string(),
            "latest_review": {
                "review_id": src_rev_id.to_string(),
                "candidate_commit": "c".repeat(40),
                "verification": {"integration_base": "f".repeat(40)},
            }
        });
        let review = json!({
            "workflow_review_id": rev_id.to_string(),
            "target_kind": kind,
            "reviewer_task_id": critic_id.to_string(),
            "source_task_id": src_task_id.to_string(),
            "source_revision": 1,
            "source_attempt_id": src_att_id.to_string(),
            "source_result_sha256": src_sha,
            "source_review_id": src_rev_id.to_string(),
            "candidate_commit": if kind == "code" { json!("c".repeat(40)) } else { Value::Null },
            "gate_manifest_sha256": if kind == "code" { json!("d".repeat(64)) } else { Value::Null },
        });
        let action = json!({
            "action_id": make_ids(0x100a),
            "lease_token": "tok",
        });
        tx.tasks.insert(critic_id, critic);
        tx.tasks.insert(src_task_id, task.clone());
        tx.artifacts.insert(
            (critic_id, critic_att),
            json!({"content": verdict_json, "result_sha256": "a".repeat(64)}),
        );
        (store, tx, workflow, review, task, action, parsed_target)
    };

    let build_verdict = |kind: &str, target: &Value, decision: &str| -> String {
        let findings = if decision == "approve" {
            json!([])
        } else {
            json!([{
                "finding_id": "f2",
                "category": "source",
                "summary": "wrong",
                "check_id": "plan",
                "actual": "bad",
                "expected": "good"
            }])
        };
        let doc = json!({
            "version": 1,
            "workflow_id": wf_id.to_string(),
            "workflow_review_id": rev_id.to_string(),
            "target_kind": kind,
            "source_task_id": src_task_id.to_string(),
            "source_attempt_id": src_att_id.to_string(),
            "source_result_sha256": src_sha,
            "source_revision": 1,
            "context_sha256": target["_context_sha256"],
            "decision": decision,
            "summary": "verdict summary",
            "findings": findings,
            "attested_finding_ids": [],
        });
        let raw = serde_json::to_string(&doc).unwrap();
        validate_live_review_verdict(raw.as_bytes(), target).unwrap();
        raw
    };

    // 1. Plan approve, plan revise (with retry events), plan escalate.
    for (decision, exhausted) in [
        ("approve", false),
        ("revise", false),
        ("revise", true),
        ("escalate", false),
    ] {
        let (store, mut tx, wf, rev, task, act, target) = setup_tx("plan", String::new());
        let vjson = build_verdict("plan", &target, decision);
        tx.artifacts.insert(
            (critic_id, critic_att),
            json!({"content": vjson, "result_sha256": "a".repeat(64)}),
        );
        if exhausted {
            tx.event_reserved_status = "exhausted".into();
        }
        let r = store
            .apply_verdict(&mut tx, &wf, &rev, &task, &act, &target)
            .unwrap();
        if decision == "escalate" || exhausted {
            assert_eq!(r["status"], "escalated");
        }
    }

    // 2. Code approve, code revise, code revise with owner_continuation_used.
    for (decision, owner_used) in [("approve", false), ("revise", false), ("revise", true)] {
        let (store, mut tx, wf, rev, task, act, target) = setup_tx("code", String::new());
        let vjson = build_verdict("code", &target, decision);
        tx.artifacts.insert(
            (critic_id, critic_att),
            json!({"content": vjson, "result_sha256": "a".repeat(64)}),
        );
        tx.owner_continuation_used = owner_used;
        tx.reviews.insert(
            src_rev_id,
            json!({
                "review_id": src_rev_id.to_string(),
                "status": "awaiting_review",
                "attempt_id": src_att_id.to_string(),
                "candidate_commit": "c".repeat(40),
                "gate_manifest_sha256": "d".repeat(64),
                "verification": {
                    "checks_passed": true,
                    "cleanup_confirmed": true,
                    "integration_base": "f".repeat(40),
                },
                "source_task_id": src_task_id.to_string(),
            }),
        );
        let r = store
            .apply_verdict(&mut tx, &wf, &rev, &task, &act, &target)
            .unwrap();
        if owner_used {
            assert_eq!(r["status"], "escalated");
        }
    }
}
