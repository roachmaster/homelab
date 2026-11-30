use crate::workflow_transition::WorkflowTransition;
use serde_json::{json, Value};

use super::*;
use crate::execution_policy::sha256_canonical;
use crate::peer_review::{parse_review_target, parse_review_verdict};
use crate::work_error::WorkError;
use crate::work_requests::ResumeRequest;
use crate::workflow::{
    actor_json, coordinator_actor, int_of, operator_actor, present, ready_for_recipe, text,
    uuid_of, WorkflowStore, NATIVE_POLICY_DIGESTS,
};

impl WorkflowContinuation {
    /// resume_unstarted_plan: resume the same initial Plan
    /// after audited post-failure materialization. The
    /// operator supplies genuine systemd stop and actual Git
    /// workspace evidence through the ordinary reconciler
    /// first; this port cannot invent workspace evidence or
    /// resume an attempt that produced output.
    pub fn resume_unstarted_plan(
        &self,
        flow: &WorkflowStore,
        command: &UnstartedPlanResume,
    ) -> Result<Value, WorkError> {
        let intent = json!({
            "policy": "forge-unstarted-plan-resume-v1",
            "project_alias": command.project_alias,
            "task_id": command.task_id.to_string(),
            "attempt_id": command.attempt_id.to_string(),
            "expected_revision": command.expected_revision,
            "reconciliation_receipt_id": command.reconciliation_receipt_id.to_string(),
            "idempotency_key": command.idempotency_key.to_string(),
            "deployed_fix_revision": command.deployed_fix_revision,
        });
        let key = format!("unstarted-plan-resume:{}", command.attempt_id);
        flow.tx_factory().run(false, &mut |tx| {
            flow.require_project(&command.project_alias)?;
            tx.project_lock(&command.project_alias)?;
            let workflow_id = tx
                .task_workflow(&command.project_alias, command.task_id)?
                .ok_or_else(|| rejected(404, "not_found"))?;
            let (root, workflow) =
                self.lock(flow, tx, &command.project_alias, workflow_id)?;
            if let Some(previous) = tx.action_by_source(workflow_id, "decide", &key)? {
                if previous["intent"] != intent {
                    return Err(rejected(409, "idempotency_conflict"));
                }
                return Ok(previous["finish_receipt"]["receipt"].clone());
            }
            let task = tx
                .task(command.task_id, true)?
                .ok_or_else(|| rejected(404, "not_found"))?;
            let root_id = uuid_of(&root, "id");
            if workflow["enabled"].as_bool() == Some(true)
                || text(&workflow, "phase") != "escalated"
                || text(&workflow, "escalation_reason") != "Agent stopped: needs_reconcile"
                || text(&task, "mode") != "plan"
                || text(&task, "status") != "needs_reconcile"
                || present(&task, "cancelled_at")
                || int_of(&task, "revision") != command.expected_revision
                || uuid_of(&task, "latest_attempt_id") != command.attempt_id
                || uuid_of(&task, "parent_task_id") != root_id
                || uuid_of(&task, "repair_root_task_id") != root_id
                || present(&task, "plan_decision_id")
                || present(&task, "scope_plan_decision_id")
                || present(&task, "workflow_review_id")
                || present(&task, "feedback_id")
            {
                return Err(rejected(409, "not_unstarted_plan"));
            }
            let source_action = tx
                .continuation_receipt_action(workflow_id, command.task_id, None)?
                .ok_or_else(|| rejected(409, "source_changed"))?;
            let attempts = tx.attempts_of_task(command.task_id)?;
            if attempts.len() != 1
                || uuid_of(&attempts[0], "attempt_id") != command.attempt_id
                || text(&attempts[0], "phase") != "stopped"
                || attempts[0]["reservation_active"].as_bool() == Some(true)
                || present(&attempts[0], "lease_expires_at")
                || present(&attempts[0], "result_sha256")
                || present(&attempts[0], "published_at")
            {
                return Err(reconcile_required());
            }
            let attempt = attempts[0].clone();
            let receipt = tx
                .receipt_by_id(command.task_id, command.reconciliation_receipt_id)?
                .filter(|row| uuid_of(row, "attempt_id") == command.attempt_id);
            let Some(receipt) = receipt else {
                return Err(reconcile_required());
            };
            if int_of(&receipt, "task_revision") != int_of(&task, "revision")
                || !stop_proof_ok(&receipt, &attempt)
            {
                return Err(reconcile_required());
            }
            let markers = tx.materialization_markers(command.task_id, command.attempt_id)?;
            if markers.len() != 1 {
                return Err(rejected(409, "materialization_not_attested"));
            }
            let marker = &markers[0];
            if marker["materialized_after_failure"].as_bool() != Some(true)
                || marker["workspace_digest"] != receipt["workspace_digest"]
                || marker["reconciliation_receipt_id"].as_str()
                    != Some(&command.reconciliation_receipt_id.to_string())
                || marker["source_action_id"].as_str() != Some(&source_action.to_string())
                || marker["actor"] != actor_json(&operator_actor(&flow.config().owner))
                || marker["recipe_digest"].as_str() != Some(text(&task, "recipe_digest"))
                || marker["base_revision"].as_str() != Some(text(&task, "base_revision"))
            {
                return Err(rejected(409, "materialization_not_attested"));
            }
            if tx.unstarted_busy(command.task_id, command.attempt_id, workflow_id)? {
                return Err(reconcile_required());
            }
            let snapshot = flow.snapshot_of(&workflow)?;
            let author_recipe = recipe(flow, &snapshot, "author_plan")?;
            flow.current_policy(tx, &workflow)?;
            if !self.branch_qualified(text(&snapshot, "author_profile")) {
                return Err(rejected(409, "branch_not_qualified"));
            }
            if text(&task, "agent_profile") != text(&snapshot, "author_profile")
                || task["pinned_recipe"] != author_recipe.to_dict()
                || text(&task, "recipe_digest") != author_recipe.digest
            {
                return Err(rejected(409, "source_changed"));
            }
            let events = self.evidence.read(
                &flow.config().owner,
                &command.project_alias,
                workflow_id,
            )?;
            if evidence_exhausted(&events) {
                return Err(rejected(409, "retry_exhausted"));
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "plan", "escalation_reason": ""}),
            )?;
            for (profile, mode) in [
                (text(&snapshot, "author_profile"), "plan"),
                (text(&snapshot, "reviewer_profile"), "review"),
            ] {
                flow.grant(tx, &workflow, profile, mode)?;
            }
            let digests: Vec<String> =
                NATIVE_POLICY_DIGESTS.iter().map(|d| d.to_string()).collect();
            let ready = tx.readiness(Some(&digests))?;
            for (role, mode, entry) in [
                ("author_profile", "plan", "author_plan"),
                ("reviewer_profile", "review", "reviewer_review"),
            ] {
                let entry_recipe = recipe(flow, &snapshot, entry)?;
                if !ready_for_recipe(
                    &ready,
                    &command.project_alias,
                    text(&snapshot, role),
                    mode,
                    &entry_recipe,
                ) {
                    return Err(rejected(503, "unavailable"));
                }
            }
            let authority = BoundUnstartedPlanAuthority {
                workflow_id,
                task_id: command.task_id,
                attempt_id: command.attempt_id,
                revision: int_of(&task, "revision"),
            };
            authority.validate(&task, "native_startup")?;
            let receipt = tx.transition(WorkflowTransition::ResumeUnstarted{request:&ResumeRequest {
                project_alias: command.project_alias.clone(),
                task_id: command.task_id,
                expected_revision: command.expected_revision,
                idempotency_key: format!("unstarted-plan-{}", command.idempotency_key),
                agent_profile: text(&snapshot, "author_profile").to_string(),
                reconciliation_receipt_id: command.reconciliation_receipt_id,
                note: UNSTARTED_PLAN_NOTE.to_string(),
                allowed_modes: vec!["plan".to_string()],
                recipe_digest: author_recipe.digest.clone(),
                actor: operator_actor(&flow.config().owner),
            },recipe: &author_recipe, authority:&authority})?;
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": flow.config().owner,
                "project_alias": command.project_alias,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {"receipt": receipt},
            }))?;
            tx.insert_event(
                &command.project_alias,
                root_id,
                "checkpoint",
                json!({
                    "workflow_id": workflow_id.to_string(),
                    "phase": "plan",
                    "related_task_id": command.task_id.to_string(),
                    "summary": "Native Plan startup was reconciled after a lease-contract failure before launch. The same fresh Plan is queued with its verified pristine workspace.",
                }),
                &coordinator_actor(),
                None,
                None,
                false,
            )?;
            Ok(receipt)
        })
    }
}

impl WorkflowContinuation {
    /// resume_approved_plan_direction: retry only the first
    /// implementation misdirected by an old Plan note.
    pub fn resume_approved_plan_direction(
        &self,
        flow: &WorkflowStore,
        command: &ApprovedPlanDirectionResume,
    ) -> Result<Value, WorkError> {
        let command = &command.inner;
        let intent = json!({
            "policy": "forge-approved-plan-direction-v1",
            "project_alias": command.project_alias,
            "task_id": command.task_id.to_string(),
            "attempt_id": command.attempt_id.to_string(),
            "expected_revision": command.expected_revision,
            "reconciliation_receipt_id": command.reconciliation_receipt_id.to_string(),
            "idempotency_key": command.idempotency_key.to_string(),
            "deployed_fix_revision": command.deployed_fix_revision,
        });
        let key = format!("approved-plan-direction:{}", command.attempt_id);
        flow.tx_factory().run(false, &mut |tx| {
            flow.require_project(&command.project_alias)?;
            tx.project_lock(&command.project_alias)?;
            let workflow_id = tx
                .task_workflow(&command.project_alias, command.task_id)?
                .ok_or_else(|| rejected(404, "not_found"))?;
            let (root, workflow) =
                self.lock(flow, tx, &command.project_alias, workflow_id)?;
            if let Some(prior) = tx.action_by_source(workflow_id, "decide", &key)? {
                if prior["intent"] != intent {
                    return Err(rejected(409, "idempotency_conflict"));
                }
                return Ok(prior["finish_receipt"]["receipt"].clone());
            }
            let task = tx
                .task(command.task_id, true)?
                .ok_or_else(|| rejected(404, "not_found"))?;
            let root_id = uuid_of(&root, "id");
            if workflow["enabled"].as_bool() == Some(true)
                || text(&workflow, "phase") != "escalated"
                || text(&task, "mode") != "implement"
                || !matches!(text(&task, "status"), "awaiting_review" | "needs_reconcile")
                || present(&task, "cancelled_at")
                || int_of(&task, "revision") != command.expected_revision
                || uuid_of(&task, "latest_attempt_id") != command.attempt_id
                || uuid_of(&task, "parent_task_id") != root_id
                || uuid_of(&task, "repair_root_task_id") != root_id
                || text(&task, "legacy_resume_note") != UNSTARTED_PLAN_NOTE
                || !present(&task, "plan_decision_id")
                || present(&task, "scope_plan_decision_id")
                || present(&task, "workflow_review_id")
                || present(&task, "feedback_id")
                || present(&task, "repair_source_review_id")
            {
                return Err(rejected(409, "not_plan_direction_defect"));
            }
            if tx
                .continuation_receipt_action(workflow_id, command.task_id, Some("decide"))?
                .is_none()
            {
                return Err(rejected(409, "source_changed"));
            }
            let startup = tx.startup_action_intent(workflow_id, command.task_id)?;
            let attempts = tx.attempts_of_task(command.task_id)?;
            let startup_attempt = startup
                .as_ref()
                .and_then(|intent| intent["attempt_id"].as_str())
                .unwrap_or("");
            if startup.is_none()
                || attempts.len() != 3
                || attempts[0]["attempt_id"].as_str() != Some(startup_attempt)
                || uuid_of(&attempts[2], "attempt_id") != command.attempt_id
                || attempts.iter().any(|attempt| {
                    text(attempt, "phase") != "stopped"
                        || attempt["reservation_active"].as_bool() == Some(true)
                        || present(attempt, "lease_expires_at")
                })
            {
                return Err(reconcile_required());
            }
            let attempt = attempts[2].clone();
            if text(&attempt, "legacy_resume_note") != UNSTARTED_PLAN_NOTE {
                return Err(rejected(409, "source_changed"));
            }
            let plan = tx.plan_decision(uuid_of(&task, "plan_decision_id"))?;
            let plan_valid = match &plan {
                Some(plan) => {
                    text(plan, "decision") == "resume"
                        && uuid_of(plan, "plan_attempt_id")
                            == uuid_of(&attempts[1], "attempt_id")
                        && plan["base_revision"] == task["base_revision"]
                        && plan["agent_profile"] == task["agent_profile"]
                        && plan["plan_sha256"]
                            == tx
                                .artifact(command.task_id, uuid_of(plan, "plan_attempt_id"))?
                                ["result_sha256"]
                }
                None => false,
            };
            if !plan_valid {
                return Err(rejected(409, "plan_changed"));
            }
            let plan = plan.unwrap();
            let peers = tx.workflow_review_decided_plan(
                workflow_id,
                command.task_id,
                uuid_of(&plan, "plan_attempt_id"),
            )?;
            if peers.len() != 1 {
                return Err(rejected(409, "plan_changed"));
            }
            let peer = &peers[0];
            let verdict_ok = (|| {
                let target = parse_review_target(
                    text(peer, "target_json").as_bytes(),
                    text(peer, "target_sha256"),
                )
                .ok()?;
                let verdict =
                    parse_review_verdict(text(peer, "verdict_json").as_bytes(), &target)
                        .ok()?;
                Some(
                    verdict["decision"].as_str() == Some("approve")
                        && target["source_result_sha256"] == plan["plan_sha256"],
                )
            })()
            .unwrap_or(false);
            if !verdict_ok {
                return Err(rejected(409, "plan_changed"));
            }
            let receipt = tx
                .receipt_by_id(command.task_id, command.reconciliation_receipt_id)?
                .filter(|row| uuid_of(row, "attempt_id") == command.attempt_id);
            let plan_digest = tx.plan_receipt_digest(
                command.task_id,
                uuid_of(&plan, "plan_attempt_id"),
                int_of(&plan, "source_revision"),
            )?;
            let (Some(receipt), Some(plan_digest)) = (receipt, plan_digest) else {
                return Err(reconcile_required());
            };
            if int_of(&receipt, "task_revision") != int_of(&task, "revision")
                || !stop_proof_ok(&receipt, &attempt)
            {
                return Err(reconcile_required());
            }
            let reviews = tx.reviews_of_attempt(command.task_id, command.attempt_id)?;
            let mut review: Option<Value> = None;
            if text(&task, "status") == "awaiting_review" {
                if reviews.len() != 1 {
                    return Err(rejected(409, "review_changed"));
                }
                let candidate = reviews[0].clone();
                let finish = &candidate["finish_receipt"];
                let outcome = &finish["outcome"];
                let verification = &candidate["verification"];
                if receipt["workspace_digest"].as_str() != Some(plan_digest.as_str())
                    || text(&workflow, "escalation_reason") != "no_source_changes"
                    || text(&candidate, "status") != "handoff"
                    || text(&candidate, "reason") != "no_source_changes"
                    || present(&candidate, "candidate_commit")
                    || text(&candidate, "phase") != "local"
                    || present(&candidate, "feedback_id")
                    || uuid_of(&candidate, "attempt_id") != command.attempt_id
                    || int_of(&candidate, "source_revision") != int_of(&task, "revision")
                    || uuid_of(&candidate, "plan_decision_id") != uuid_of(&plan, "decision_id")
                    || uuid_of(&candidate, "reconciliation_receipt_id")
                        != uuid_of(&receipt, "receipt_id")
                    || candidate["workspace_digest"] != receipt["workspace_digest"]
                    || !present(&candidate, "finish_token")
                    || finish["review_id"].as_str()
                        != Some(&uuid_of(&candidate, "review_id").to_string())
                    || finish["status"].as_str() != Some("handoff")
                    || outcome["reason"].as_str() != Some("no_source_changes")
                    || !outcome["candidate_commit"].is_null()
                    || outcome["verification"]["cleanup_confirmed"].as_bool() != Some(true)
                    || outcome["verification"]["checks_passed"].as_bool() != Some(false)
                    || outcome["verification"]["checks"] != json!([])
                    || verification["cleanup_confirmed"].as_bool() != Some(true)
                    || verification["checks_passed"].as_bool() != Some(false)
                    || verification["checks"] != json!([])
                {
                    return Err(rejected(409, "review_changed"));
                }
                if tx.artifact(command.task_id, command.attempt_id)?["result_sha256"]
                    != candidate["parent_result_sha256"]
                {
                    return Err(mismatch());
                }
                review = Some(candidate);
            } else if !reviews.is_empty()
                || text(&workflow, "escalation_reason") != "Agent stopped: needs_reconcile"
                || present(&attempt, "result_sha256")
                || text(&attempt, "summary")
                    != "Worker shutdown requires review before any replacement attempt."
            {
                return Err(rejected(409, "not_plan_direction_defect"));
            }
            if text(&task, "status") == "needs_reconcile" {
                let published = &attempt["publish_receipt"];
                if !present(&attempt, "published_at")
                    || text(&attempt, "outcome") != "needs_reconcile"
                    || !present(&attempt, "outcome_digest")
                    || present(&attempt, "result_byte_count")
                    || present(&attempt, "result_chunk_count")
                    || published["status"].as_str() != Some("needs_reconcile")
                    || published["outcome"].as_str() != Some("needs_reconcile")
                    || published["task_id"].as_str() != Some(&command.task_id.to_string())
                    || published["attempt_id"].as_str()
                        != Some(&command.attempt_id.to_string())
                    || published["revision"].as_i64() != Some(int_of(&task, "revision"))
                    || !published["result"].is_null()
                    || published["outcome_digest"] != attempt["outcome_digest"]
                {
                    return Err(rejected(409, "source_changed"));
                }
                if tx.result_chunk_count(command.attempt_id)? > 0 {
                    return Err(rejected(409, "source_changed"));
                }
            }
            if tx.plan_direction_busy(workflow_id)? {
                return Err(reconcile_required());
            }
            flow.current_policy(tx, &workflow)?;
            let snapshot = flow.snapshot_of(&workflow)?;
            let author_recipe = recipe(flow, &snapshot, "author_implement")?;
            if !self.branch_qualified(text(&snapshot, "author_profile"))
                || text(&task, "agent_profile") != text(&snapshot, "author_profile")
                || task["pinned_recipe"] != author_recipe.to_dict()
                || text(&task, "recipe_digest") != author_recipe.digest
                || attempt["pinned_recipe"] != author_recipe.to_dict()
                || text(&attempt, "recipe_digest") != author_recipe.digest
            {
                return Err(rejected(409, "source_changed"));
            }
            if !flow.retry_events_enabled() {
                return Err(rejected(503, "unavailable"));
            }
            let events = self.evidence.read(
                &flow.config().owner,
                &command.project_alias,
                workflow_id,
            )?;
            if evidence_exhausted(&events) {
                return Err(rejected(409, "retry_exhausted"));
            }
            let source = sha256_canonical(&json!({
                "plan": uuid_of(&plan, "decision_id").to_string(),
                "attempt": command.attempt_id.to_string(),
                "result": attempt["result_sha256"],
                "review": review
                    .as_ref()
                    .map(|review| uuid_of(review, "review_id").to_string()),
                "reconciliation": uuid_of(&receipt, "receipt_id").to_string(),
                "fix": command.deployed_fix_revision,
            }));
            let scope = flow.retry_scope(&workflow)?;
            let episode = tx.observe_failure(
                &scope,
                "feedback_delivery",
                &command.attempt_id.to_string(),
                &source,
                &[],
                "approved-plan-direction",
                &[],
            )?;
            let charged = tx.reserve(uuid_of(&episode, "event_id"), &key)?;
            if text(&charged, "status") != "open" || int_of(&charged, "used") != 1 {
                return Err(rejected(409, "retry_exhausted"));
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "implement", "escalation_reason": ""}),
            )?;
            for (profile, mode) in [
                (text(&snapshot, "author_profile"), "implement"),
                (text(&snapshot, "reviewer_profile"), "review"),
            ] {
                flow.grant(tx, &workflow, profile, mode)?;
            }
            let digests: Vec<String> =
                NATIVE_POLICY_DIGESTS.iter().map(|d| d.to_string()).collect();
            let ready = tx.readiness(Some(&digests))?;
            for (role, mode, entry) in [
                ("author_profile", "implement", "author_implement"),
                ("reviewer_profile", "review", "reviewer_review"),
            ] {
                let entry_recipe = recipe(flow, &snapshot, entry)?;
                if !ready_for_recipe(
                    &ready,
                    &command.project_alias,
                    text(&snapshot, role),
                    mode,
                    &entry_recipe,
                ) {
                    return Err(rejected(503, "unavailable"));
                }
            }
            let authority = BoundPlanDirectionAuthority {
                workflow_id,
                task_id: command.task_id,
                attempt_id: command.attempt_id,
                revision: int_of(&task, "revision"),
                review_id: review
                    .as_ref()
                    .map(|review| uuid_of(review, "review_id")),
            };
            authority.validate(&task, "plan_direction")?;
            let reconciliation_receipt_id = uuid_of(&receipt, "receipt_id");
            let receipt = tx.transition(WorkflowTransition::ResumePlanDirection{request:&ResumeRequest {
                project_alias: command.project_alias.clone(),
                task_id: command.task_id,
                expected_revision: command.expected_revision,
                idempotency_key: format!("plan-direction-{}", command.idempotency_key),
                agent_profile: text(&snapshot, "author_profile").to_string(),
                reconciliation_receipt_id,
                note: "Implement the saved independently approved Plan. The earlier startup recovery note applied only before Plan approval and is historical now. Preserve scope and report actual changes; normal independent checks and review remain required."
                    .to_string(),
                allowed_modes: vec!["implement".to_string()],
                recipe_digest: author_recipe.digest.clone(),
                actor: operator_actor(&flow.config().owner),
            },recipe: &author_recipe, authority:&authority})?;
            let mut audit = receipt.clone();
            audit["plan_decision_id"] = json!(uuid_of(&plan, "decision_id").to_string());
            audit["source_attempt_id"] = json!(command.attempt_id.to_string());
            audit["review_id"] = match &review {
                Some(review) => json!(uuid_of(review, "review_id").to_string()),
                None => Value::Null,
            };
            audit["reconciliation_receipt_id"] =
                json!(reconciliation_receipt_id.to_string());
            audit["retry_event_id"] = json!(uuid_of(&episode, "event_id").to_string());
            audit["retry_charge"] = charged;
            audit["retained_plan_revisions"] = workflow["plan_revisions"].clone();
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": flow.config().owner,
                "project_alias": command.project_alias,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {"receipt": audit},
            }))?;
            tx.insert_event(
                &command.project_alias,
                root_id,
                "checkpoint",
                json!({
                    "workflow_id": workflow_id.to_string(),
                    "phase": "implement",
                    "related_task_id": command.task_id.to_string(),
                    "summary": "The approved implementation is queued after correcting stale Plan-only retry direction. The same Plan, task, historical results and budgets are retained; independent code review is still required.",
                }),
                &coordinator_actor(),
                None,
                None,
                false,
            )?;
            Ok(audit)
        })
    }
}
