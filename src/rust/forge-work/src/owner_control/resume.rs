use serde_json::{json, Value};

use crate::canonical::sha256_hex;
use crate::execution_policy::sha256_canonical;
use crate::feedback::validate_findings;
use crate::peer_review::{parse_review_target, parse_review_verdict};
use crate::pinned_recipe::PinnedRecipe;
use crate::retry_policy::budget_compatible_repair_policy;
use crate::reviewer_correction::resume_intent_digest;
use crate::work_error::WorkError;
use crate::workflow::{
    bool_of, denied, int_of, operator_actor, ready_for_recipe, text, uuid_of, NATIVE_POLICY_DIGESTS,
};
use crate::workflow_ingress::parse_ts;

use super::helpers::*;
use super::*;

impl OwnerControlProvider {
    /// resume: the owner code-resume (v1) and its followups
    /// (v2). The reviewer-correction resume gets first
    /// refusal, exactly as Python delegates. None when the
    /// task is not a workflow task (ordinary manual Resume
    /// retains its original path).
    pub fn resume(
        &self,
        command: &crate::reviewer_correction::ReviewerCorrectionResume,
    ) -> Result<Option<Value>, WorkError> {
        if let Some(correction) = &self.correction {
            if let Some(result) = correction.resume(command)? {
                return Ok(Some(result));
            }
        }
        let flow = &self.flow;
        let project = command.project_alias.as_str();
        flow.require_project(project)?;
        let request = json!({
            "project_alias": command.project_alias,
            "task_id": command.task_id.to_string(),
            "expected_revision": command.expected_revision,
            "agent_profile": command.agent_profile,
            "reconciliation_receipt_id": command.reconciliation_receipt_id.to_string(),
            "note": command.note,
            "idempotency_key": command.idempotency_key,
        });
        let digest = resume_intent_digest(
            &command.project_alias,
            &command.task_id.to_string(),
            command.expected_revision,
            &command.agent_profile,
            &command.reconciliation_receipt_id.to_string(),
            &command.note,
        );
        let outcome = flow.tx_factory().run(false, &mut |tx| {
            tx.project_lock(project)?;
            let task = tx
                .task_in_project(project, command.task_id, true)?
                .ok_or_else(|| WorkError::not_found("task"))?;
            if !bool_of(&task, "workflow_required") || task["workflow_id"].is_null() {
                return Ok(Value::Null);
            }
            if !(1..(1i64 << 53)).contains(&command.expected_revision)
                || !valid_key(&command.idempotency_key)
                || command.note.trim().is_empty()
                || command.note.len() > 1536
            {
                return Err(invalid_request());
            }
            let workflow_id = uuid_of(&task, "workflow_id");
            let prior = tx.action_by_source(
                workflow_id,
                "decide",
                &owner_source_key(workflow_id),
            )?;
            let followup = prior.is_some();
            if let Some(prior) = &prior {
                if prior["intent"].is_object()
                    && prior["intent"]["request"] == request
                {
                    let saved = &prior["finish_receipt"];
                    if !saved.is_object() {
                        return Err(reconcile_required());
                    }
                    let receipt = &saved["receipt"];
                    let expected = json!({
                        "project_alias": command.project_alias,
                        "task_id": task["id"],
                        "base_revision": command.expected_revision,
                        "revision": command.expected_revision + 1,
                        "status": "queued",
                        "recipe_digest": prior["intent"]["recipe_digest"],
                    });
                    if text(prior, "status") != "completed"
                        || prior["owner_id"].as_str()
                            != Some(flow.config().owner.as_str())
                        || prior["project_alias"].as_str() != Some(project)
                        || prior["intent"]["policy"].as_str()
                            != Some(OWNER_CODE_RESUME)
                        || prior["intent"]["workflow_id"].as_str()
                            != Some(&workflow_id.to_string())
                        || saved["status"].as_str() != Some("owner_continued")
                        || *receipt != expected
                    {
                        return Err(reconcile_required());
                    }
                    return Ok(receipt.clone());
                }
            }
            let saved = tx.owner_followup_actions(
                project,
                workflow_id,
                &format!("owner-code-resume-v2:{workflow_id}:%"),
                OWNER_CODE_FOLLOWUP,
                &command.task_id.to_string(),
                &command.idempotency_key,
            )?;
            if saved.len() > 1 {
                return Err(reconcile_required());
            }
            if let Some(action) = saved.into_iter().next() {
                return followup_replay(tx, &task, &action, &request, &digest);
            }
            if prior.is_none()
                && tx.owner_followup_orphaned(
                    workflow_id,
                    &format!("owner-code-resume-v2:{workflow_id}:%"),
                    OWNER_CODE_FOLLOWUP,
                )?
            {
                return Err(reconcile_required());
            }
            let history = if followup {
                owner_source_history(flow, tx, &task, prior.as_ref().unwrap())?
            } else {
                Vec::new()
            };
            if tx
                .control_receipt(project, command.task_id, &command.idempotency_key)?
                .is_some()
            {
                return Err(WorkError::rejected(409, "idempotency_conflict"));
            }
            let w = tx
                .workflow(workflow_id, true)?
                .ok_or_else(not_reviewable)?;
            if bool_of(&w, "enabled")
                || text(&w, "phase") != "escalated"
                || int_of(&task, "revision") != command.expected_revision
                || text(&task, "mode") != "implement"
                || text(&task, "status") != "awaiting_review"
                || !task["workflow_review_id"].is_null()
                || !task["cancelled_at"].is_null()
            {
                return Err(not_reviewable());
            }
            // Python maps only this call's KeyError/ValueError
            // to denied.
            flow.current_policy(tx, &w).map_err(|error| match error {
                WorkError::Store { .. } => denied(),
                other => other,
            })?;
            let p = w["snapshot"].clone();
            let recipe = PinnedRecipe::from_snapshot(&p, "author_implement", flow.native())
                .map_err(WorkError::store)?;
            if command.agent_profile != text(&p, "author_profile")
                || task["agent_profile"] != p["author_profile"]
                || task["pinned_recipe"] != recipe.to_dict()
                || task["recipe_digest"].as_str() != Some(recipe.digest.as_str())
                || (task["plan_decision_id"].is_null()
                    && task["scope_plan_decision_id"].is_null())
            {
                return Err(mismatch());
            }
            let q = tx
                .latest_review(project, command.task_id)?
                .ok_or_else(mismatch)?;
            if opt_uuid(&q, "attempt_id") != opt_uuid(&task, "latest_attempt_id")
                || int_of(&q, "source_revision") != int_of(&task, "revision")
                || text(&q, "status") != "awaiting_review"
                || q["base_revision"] != task["base_revision"]
                || q["plan_decision_id"] != task["plan_decision_id"]
                || q["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || !q["verification"].is_object()
                || q["verification"]["checks_passed"] != json!(true)
                || q["verification"]["cleanup_confirmed"] != json!(true)
                || q["candidate_commit"].is_null()
                || q["gate_manifest_sha256"].is_null()
                || task["repair_source_review_id"] == q["review_id"]
            {
                return Err(mismatch());
            }
            let peer = tx
                .peer_for_source_review(
                    workflow_id,
                    command.task_id,
                    uuid_of(&q, "review_id"),
                )?
                .ok_or_else(not_reviewable)?;
            let peer_id = uuid_of(&peer, "workflow_review_id");
            let decided = tx.decided_action_for_review(workflow_id, peer_id)?;
            let handoff = decided.as_ref().map(|action| &action["finish_receipt"]);
            let expected_reason = if followup {
                "owner_continuation_exhausted"
            } else {
                "repair_budget_exhausted"
            };
            let handoff_ok = decided
                .as_ref()
                .map(|action| !action["finish_token"].is_null())
                .unwrap_or(false)
                && handoff
                    .map(|handoff| {
                        handoff["status"].as_str() == Some("escalated")
                            && handoff["reason"].as_str() == Some(expected_reason)
                            && handoff["review_id"].as_str()
                                == Some(&uuid_of(&q, "review_id").to_string())
                            && handoff["workflow_review_id"].as_str()
                                == Some(&peer_id.to_string())
                            && handoff["workflow_id"].as_str()
                                == Some(&workflow_id.to_string())
                    })
                    .unwrap_or(false);
            if !handoff_ok {
                return Err(not_reviewable());
            }
            let handoff = handoff.unwrap().clone();
            let target = parse_review_target(
                text(&peer, "target_json").as_bytes(),
                text(&peer, "target_sha256"),
            )
            .map_err(|_| mismatch())?;
            let verdict = parse_review_verdict(
                text(&peer, "verdict_json").as_bytes(),
                &target,
            )
            .map_err(|_| mismatch())?;
            if text(&verdict, "decision") != "revise"
                || verdict["findings"]
                    .as_array()
                    .map(|findings| !(1..=3).contains(&findings.len()))
                    .unwrap_or(true)
                || sha256_hex(text(&peer, "verdict_json").as_bytes())
                    != text(&peer, "verdict_sha256")
                || opt_uuid(&peer, "source_attempt_id")
                    != opt_uuid(&task, "latest_attempt_id")
                || int_of(&peer, "source_revision") != int_of(&task, "revision")
                || peer["source_result_sha256"] != q["parent_result_sha256"]
                || peer["candidate_commit"] != q["candidate_commit"]
                || peer["gate_manifest_sha256"] != q["gate_manifest_sha256"]
                || target["policy_digest"] != w["policy_digest"]
                || target["workflow_id"].as_str() != Some(&workflow_id.to_string())
                || target["workflow_review_id"].as_str()
                    != Some(&peer_id.to_string())
                || target["reviewer_task_id"] != peer["reviewer_task_id"]
                || target["source_task_id"].as_str()
                    != Some(&command.task_id.to_string())
                || target["source_attempt_id"].as_str()
                    != task["latest_attempt_id"].as_str()
                || target["source_revision"] != task["revision"]
                || target["source_result_sha256"] != q["parent_result_sha256"]
                || target["author_profile"] != p["author_profile"]
                || target["reviewer_profile"] != p["reviewer_profile"]
                || target["integration_base"] != q["verification"]["integration_base"]
                || target["review_id"].as_str()
                    != Some(&uuid_of(&q, "review_id").to_string())
                || target["workspace_digest"]
                    != q["verification"]["candidate_workspace_digest"]
                || target["candidate_commit"] != q["candidate_commit"]
                || target["gate_manifest_sha256"] != q["gate_manifest_sha256"]
            {
                return Err(mismatch());
            }
            if followup {
                let previous = history.last().ok_or_else(not_reviewable)?;
                let old = &previous["intent"];
                if history.len() >= MAX_OWNER_SOURCE_ACTIONS
                    || bool_of(&task, "auto_repair")
                    || history.iter().any(|entry| {
                        entry["intent"]["peer_review_id"].as_str()
                            == Some(&peer_id.to_string())
                    })
                    || peer["updated_at"].as_str()
                        <= previous["created_at"].as_str()
                    || peer["created_at"].as_str()
                        <= previous["created_at"].as_str()
                    || task["latest_attempt_id"].as_str()
                        == old["source_attempt_id"].as_str()
                    || int_of(&task, "revision")
                        < previous["finish_receipt"]["receipt"]["revision"]
                            .as_i64()
                            .unwrap_or(0)
                            + 2
                    || old["policy_digest"] != w["policy_digest"]
                    || old["recipe_digest"].as_str() != Some(recipe.digest.as_str())
                    || old["plan_decision_id"] != target["plan_decision_id"]
                    || old["plan_sha256"] != target["approved_plan"]["sha256"]
                    || old["plan_revisions"] != w["plan_revisions"]
                    || !budget_compatible_repair_policy(
                        &p["repair_policy"],
                        &old["repair_policy"],
                    )
                {
                    return Err(not_reviewable());
                }
                let completed = &q["finish_receipt"];
                let outcome = &completed["outcome"];
                if q["finish_token"].is_null()
                    || !outcome.is_object()
                    || completed["review_id"].as_str()
                        != Some(&uuid_of(&q, "review_id").to_string())
                    || completed["status"].as_str() != Some("awaiting_review")
                    || outcome["disposition"].as_str() != Some("awaiting_review")
                    || outcome["candidate_commit"] != q["candidate_commit"]
                    || outcome["gate_manifest_sha256"] != q["gate_manifest_sha256"]
                    || outcome["verification"] != q["verification"]
                {
                    return Err(mismatch());
                }
                let checks = &q["verification"]["checks"];
                let checks_ok = checks
                    .as_array()
                    .map(|items| {
                        items.len() == 3
                            && ["make-ci", "browser-acceptance", "agent-runner-tests"]
                                .iter()
                                .all(|id| {
                                    items.iter().any(|check| {
                                        check["check_id"].as_str() == Some(id)
                                    })
                                })
                            && items.iter().all(|check| {
                                check["status"].as_str() == Some("passed")
                                    && check["head_sha"] == q["candidate_commit"]
                            })
                    })
                    .unwrap_or(false);
                if !checks_ok {
                    return Err(mismatch());
                }
            }
            let critic = tx
                .task_in_project(
                    project,
                    uuid_of(&peer, "reviewer_task_id"),
                    true,
                )?
                .ok_or_else(mismatch)?;
            let expected_critic =
                PinnedRecipe::from_snapshot(&p, "reviewer_review", flow.native())
                    .map_err(WorkError::store)?;
            if text(&critic, "status") != "completed"
                || critic["accepted_at"].is_null()
                || text(&critic, "mode") != "review"
                || opt_uuid(&critic, "workflow_review_id") != Some(peer_id)
                || critic["agent_profile"] != p["reviewer_profile"]
                || critic["recipe_digest"].as_str()
                    != Some(expected_critic.digest.as_str())
                || critic["pinned_recipe"] != expected_critic.to_dict()
                || opt_uuid(&critic, "latest_attempt_id")
                    != opt_uuid(&peer, "reviewer_attempt_id")
            {
                return Err(mismatch());
            }
            let critic_attempt = tx.critic_attempt_binding(
                project,
                uuid_of(&critic, "id"),
                uuid_of(&peer, "reviewer_attempt_id"),
            )?;
            let Some(critic_attempt) = critic_attempt else {
                return Err(mismatch());
            };
            if critic_attempt["pinned_recipe"] != expected_critic.to_dict()
                || critic_attempt["recipe_digest"].as_str()
                    != Some(expected_critic.digest.as_str())
                || opt_uuid(&critic_attempt, "workflow_id") != Some(workflow_id)
                || opt_uuid(&critic_attempt, "workflow_review_id") != Some(peer_id)
                || critic_attempt["review_target_sha256"] != peer["target_sha256"]
            {
                return Err(mismatch());
            }
            let critic_result = tx.artifact(
                uuid_of(&critic, "id"),
                uuid_of(&peer, "reviewer_attempt_id"),
            )?;
            let source = tx.artifact(
                command.task_id,
                uuid_of(&task, "latest_attempt_id"),
            )?;
            if critic_result["content"] != peer["verdict_json"]
                || critic_result["result_sha256"] != peer["reviewer_result_sha256"]
                || source["result_sha256"] != q["parent_result_sha256"]
            {
                return Err(mismatch());
            }
            let plan_id = opt_uuid(&task, "plan_decision_id")
                .or_else(|| opt_uuid(&task, "scope_plan_decision_id"))
                .ok_or_else(mismatch)?;
            let plan = tx.plan_decision(plan_id)?.ok_or_else(mismatch)?;
            let plan_artifact = tx.artifact(
                uuid_of(&plan, "task_id"),
                uuid_of(&plan, "plan_attempt_id"),
            )?;
            if text(&plan, "decision") != "resume"
                || target["plan_decision_id"].as_str()
                    != Some(&uuid_of(&plan, "decision_id").to_string())
                || plan["plan_sha256"] != plan_artifact["result_sha256"]
                || target["approved_plan"]["sha256"] != plan["plan_sha256"]
                || target["approved_plan"]["attempt_id"].as_str()
                    != plan["plan_attempt_id"].as_str()
            {
                return Err(mismatch());
            }
            let rec = tx.receipt_by_id(
                command.task_id,
                command.reconciliation_receipt_id,
            )?;
            let attempt = tx.attempt(
                command.task_id,
                uuid_of(&task, "latest_attempt_id"),
            )?;
            let (Some(rec), Some(attempt)) = (rec, attempt) else {
                return Err(reconcile_required());
            };
            let proof = &rec["stop_proof"];
            let checked = proof["checked_at"].as_str().and_then(parse_ts);
            let peer_updated = peer["updated_at"].as_str().and_then(parse_ts);
            if opt_uuid(&rec, "attempt_id") != opt_uuid(&task, "latest_attempt_id")
                || int_of(&rec, "task_revision") != int_of(&task, "revision")
                || rec["workspace_digest"] != q["workspace_digest"]
                || opt_uuid(&rec, "receipt_id")
                    == opt_uuid(&q, "reconciliation_receipt_id")
                || rec["created_at"].as_str() <= peer["updated_at"].as_str()
                || checked.is_none()
                || checked < peer_updated
                || (followup && checked.map(|c| c > now_nanos()).unwrap_or(false))
                || proof["scope_stopped"] != json!(true)
                || proof["source"].as_str() != Some("systemd")
                || proof["unit_name"] != attempt["unit_name"]
                || text(&attempt, "phase") != "stopped"
                || bool_of(&attempt, "reservation_active")
                || !attempt["lease_expires_at"].is_null()
                || attempt["published_at"].is_null()
                || attempt["result_sha256"] != q["parent_result_sha256"]
                || attempt["recipe_digest"].as_str() != Some(recipe.digest.as_str())
                || attempt["pinned_recipe"] != recipe.to_dict()
            {
                return Err(reconcile_required());
            }
            if tx.owner_workflow_busy(workflow_id)? {
                return Err(reconcile_required());
            }
            let root = if task["repair_root_task_id"].is_null() {
                command.task_id
            } else {
                uuid_of(&task, "repair_root_task_id")
            };
            let budget = tx.budget(project, root)?;
            let exhausted = flow.exhausted_code_budget(tx, &w, &task, &q)?;
            let budget_ok = budget.is_some()
                && (followup || exhausted.is_some())
                && handoff["budget"] == exhausted.clone().unwrap_or(Value::Null)
                && budget
                    .as_ref()
                    .map(|budget| {
                        budget_compatible_repair_policy(
                            &p["repair_policy"],
                            &budget["policy"],
                        )
                    })
                    .unwrap_or(false);
            if !budget_ok {
                return Err(not_reviewable());
            }
            let budget = budget.unwrap();
            let exhausted = exhausted.unwrap_or(Value::Null);
            require_owner_capability(tx)?;
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "implement", "escalation_reason": ""}),
            )?;
            for (profile, mode) in [
                (text(&p, "author_profile"), "implement"),
                (text(&p, "reviewer_profile"), "review"),
            ] {
                let enabled = flow
                    .config()
                    .profiles
                    .iter()
                    .find(|(alias, _)| alias == profile)
                    .map(|(_, profile)| profile.execution_enabled)
                    .unwrap_or(false);
                if !enabled {
                    return Err(denied());
                }
                flow.grant(tx, &w, profile, mode)?;
            }
            let digests: Vec<String> =
                NATIVE_POLICY_DIGESTS.iter().map(|d| d.to_string()).collect();
            let ready = tx.readiness(Some(&digests))?;
            if !ready_for_recipe(
                &ready,
                project,
                text(&p, "author_profile"),
                "implement",
                &recipe,
            ) || !ready_for_recipe(
                &ready,
                project,
                text(&p, "reviewer_profile"),
                "review",
                &expected_critic,
            ) {
                return Err(WorkError::rejected(503, "unavailable"));
            }
            if tx.queue_count(project)? >= flow.config().max_pending {
                return Err(WorkError::rejected(503, "queue_full"));
            }
            let findings = validate_findings(&verdict["findings"], true)
                .map_err(|_| mismatch())?;
            let mut ledger: Vec<Value> = q["findings"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|finding| {
                    finding["status"].as_str().unwrap_or("open") == "open"
                })
                .collect();
            for finding in findings.iter().cloned() {
                let id = text(&finding, "finding_id").to_string();
                if let Some(slot) = ledger
                    .iter_mut()
                    .find(|entry| text(entry, "finding_id") == id)
                {
                    *slot = finding;
                } else {
                    ledger.push(finding);
                }
            }
            let ledger = validate_findings(&Value::Array(ledger), true)
                .map_err(|_| mismatch())?;
            tx.update_review_row(
                uuid_of(&q, "review_id"),
                &json!({
                    "findings": ledger,
                    "status": "repair",
                    "summary": verdict["summary"],
                }),
            )?;
            // Keep the old repair_source_review_id. This
            // canonical SQL therefore binds the feedback to
            // q.workspace_digest and native_receipt.
            let feedback_id = tx
                .make_feedback(
                    uuid_of(&q, "review_id"),
                    command.task_id,
                    text(&verdict, "summary"),
                    &Value::Array(findings.clone()),
                )?
                .ok_or_else(|| WorkError::store("coding_make_feedback returned no id"))?;
            let feedback_row = tx
                .feedback_by_id(feedback_id)?
                .ok_or_else(mismatch)?;
            let raw_feedback: Value =
                serde_json::from_str(text(&feedback_row, "feedback_json"))
                    .map_err(|_| mismatch())?;
            if raw_feedback["workspace_digest"] != q["workspace_digest"]
                || raw_feedback["workspace_digest_kind"].as_str()
                    != Some("native_receipt")
                || raw_feedback["findings"] != Value::Array(findings.clone())
            {
                return Err(mismatch());
            }
            tx.update_review_row(
                uuid_of(&q, "review_id"),
                &json!({"feedback_id": feedback_id.to_string()}),
            )?;
            let context = format!(
                "Owner authorized ONE continuation; no automatic repair allowance renewed. Source review={}; peer verdict sha256={}; context only: {}",
                uuid_of(&q, "review_id"),
                text(&peer, "verdict_sha256"),
                command.note
            );
            let revision = tx
                .owner_queue_task(
                    project,
                    command.task_id,
                    text(&q, "workspace_digest"),
                    feedback_id,
                    text(&feedback_row, "feedback_sha256"),
                    &context,
                )?
                .ok_or_else(reconcile_required)?;
            let receipt = json!({
                "project_alias": command.project_alias,
                "task_id": command.task_id.to_string(),
                "base_revision": command.expected_revision,
                "revision": revision,
                "status": "queued",
                "recipe_digest": recipe.digest,
            });
            let policy = if followup {
                OWNER_CODE_FOLLOWUP
            } else {
                OWNER_CODE_RESUME
            };
            let mut intent = json!({
                "policy": policy,
                "request": request,
                "workflow_id": workflow_id.to_string(),
                "policy_digest": w["policy_digest"],
                "review_id": q["review_id"],
                "source_attempt_id": task["latest_attempt_id"],
                "source_result_sha256": q["parent_result_sha256"],
                "source_workspace_digest": q["workspace_digest"],
                "candidate_commit": q["candidate_commit"],
                "gate_manifest_sha256": q["gate_manifest_sha256"],
                "verification_sha256": sha256_canonical(&q["verification"]),
                "peer_review_id": peer_id.to_string(),
                "target_sha256": peer["target_sha256"],
                "verdict_sha256": peer["verdict_sha256"],
                "reviewer_attempt_id": peer["reviewer_attempt_id"],
                "reviewer_result_sha256": peer["reviewer_result_sha256"],
                "plan_decision_id": uuid_of(&plan, "decision_id").to_string(),
                "plan_sha256": plan["plan_sha256"],
                "recipe_digest": recipe.digest,
                "repair_rounds": budget["repair_rounds"],
                "stagnant_rounds": budget["stagnant_rounds"],
                "review_stagnant_rounds": q["stagnant_rounds"],
                "infrastructure_retries": q["infrastructure_retries"],
                "plan_revisions": w["plan_revisions"],
                "review_round": q["round"],
                "auto_repair": task["auto_repair"],
                "repair_policy": budget["policy"],
            });
            let key = if followup {
                intent["previous_owner_action_id"] =
                    history.last().unwrap()["action_id"].clone();
                intent["previous_peer_review_id"] =
                    history.last().unwrap()["intent"]["peer_review_id"].clone();
                intent["manual_source_sequence"] = json!(history.len() + 1);
                intent["automatic_allowance_renewed"] = json!(false);
                followup_source_key(workflow_id, peer_id)
            } else {
                owner_source_key(workflow_id)
            };
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": flow.config().owner,
                "project_alias": project,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {"status": "owner_continued", "receipt": receipt},
            }))?;
            tx.insert_control_receipt(
                project,
                command.task_id,
                "resume",
                &command.idempotency_key,
                &digest,
                command.expected_revision,
                revision,
                &receipt,
            )?;
            let mut payload = receipt.clone();
            payload["policy"] = json!(policy);
            payload["workflow_id"] = json!(workflow_id.to_string());
            payload["review_id"] = json!(uuid_of(&q, "review_id").to_string());
            payload["verdict_sha256"] = peer["verdict_sha256"].clone();
            payload["feedback_id"] = json!(feedback_id.to_string());
            payload["reconciliation_receipt_id"] =
                json!(uuid_of(&rec, "receipt_id").to_string());
            payload["workspace_digest"] = q["workspace_digest"].clone();
            payload["spent_budget"] = exhausted;
            payload["auto_repair"] = json!(false);
            tx.insert_event(
                project,
                command.task_id,
                "resumed",
                payload,
                &operator_actor(&flow.config().owner),
                None,
                None,
                false,
            )?;
            tx.notify_jobs()?;
            Ok(receipt)
        })?;
        Ok(if outcome.is_null() {
            None
        } else {
            Some(outcome)
        })
    }
}
