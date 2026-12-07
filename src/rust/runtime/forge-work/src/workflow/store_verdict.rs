use crate::workflow_transition::WorkflowTransition;

use serde_json::{json, Value};

use crate::canonical::{loose_json, sha256_hex};
use crate::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use crate::peer_review::validate_live_review_verdict;
use crate::pinned_recipe::PinnedRecipe;
use crate::work_error::WorkError;
use crate::work_requests::PlanDecision;
use crate::workflow_tx::WorkflowTx;

use super::*;

impl WorkflowStore {
    /// _apply_verdict.
    pub(super) fn apply_verdict(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        review: &Value,
        task: &Value,
        action: &Value,
        target: &Value,
    ) -> FlowResult<Value> {
        let snapshot = self.snapshot_of(workflow)?;
        self.grant(tx, workflow, text(&snapshot, "reviewer_profile"), "review")?;
        let critic = tx.task_in_project(
            text(workflow, "project_alias"),
            uuid_of(review, "reviewer_task_id"),
            true,
        )?;
        let expected = PinnedRecipe::from_snapshot(&snapshot, "reviewer_review", self.native())?;
        let critic = critic.ok_or_else(mismatch)?;
        if text(&critic, "mode") != "review"
            || text(&critic, "agent_profile") != text(&snapshot, "reviewer_profile")
            || text(&critic, "recipe_digest") != expected.digest
            || critic["workflow_review_id"] != review["workflow_review_id"]
            || text(&critic, "status") != "awaiting_review"
        {
            return Err(mismatch().into());
        }
        let result = tx.artifact(
            uuid_of(&critic, "id"),
            uuid_of(&critic, "latest_attempt_id"),
        )?;
        let verdict =
            match validate_live_review_verdict(text(&result, "content").as_bytes(), target) {
                Ok(verdict) => verdict,
                Err(error) => {
                    if let Some(incomplete) = &error.incomplete {
                        if let Some(hook) = self.reviewer_correction.borrow().as_ref() {
                            return Ok(hook.correct(
                                CorrectionContext {
                                    tx,
                                    workflow,
                                    review,
                                    task,
                                    critic: &critic,
                                    result: &result,
                                    action,
                                },
                                incomplete,
                            )?);
                        }
                        return Err(WorkError::rejected(503, "unavailable").into());
                    }
                    if let Some(hook) = self.superseding_review.borrow().as_ref() {
                        if let Some(receipt) = hook.correct(
                            CorrectionContext {
                                tx,
                                workflow,
                                review,
                                task,
                                critic: &critic,
                                result: &result,
                                action,
                            },
                            &error,
                        )? {
                            return Ok(receipt);
                        }
                    }
                    return Err(error.into());
                }
            };
        let content_sha = sha256_hex(text(&result, "content").as_bytes());
        tx.update_workflow_review(
            uuid_of(review, "workflow_review_id"),
            &json!({
                "reviewer_attempt_id": text(&critic, "latest_attempt_id"),
                "reviewer_result_sha256": text(&result, "result_sha256"),
                "verdict_json": text(&result, "content"),
                "verdict_sha256": content_sha,
            }),
        )?;
        let mut review = review.clone();
        review["reviewer_attempt_id"] = json!(text(&critic, "latest_attempt_id"));
        review["reviewer_result_sha256"] = json!(text(&result, "result_sha256"));
        let authority = BoundDelegatedAuthority::new(tx, workflow, action, &review, &verdict);
        let decision = text(&verdict, "decision").to_string();
        let key = format!("peer-{}", text(&review, "workflow_review_id"));
        let mut event_exhausted = false;
        if self.retry_events_enabled {
            let scope = self.retry_scope(workflow)?;
            let kind = if text(&review, "target_kind") == "plan" {
                "planning"
            } else {
                "review"
            };
            let source = text(&review, "workflow_review_id").to_string();
            let family = if present(&review, "supersedes_review_id") {
                match self.superseding_review.borrow().as_ref() {
                    Some(hook) => hook.root_review_id(tx, &review)?,
                    None => uuid_of(&review, "workflow_review_id"),
                }
            } else {
                uuid_of(&review, "workflow_review_id")
            };
            tx.resolve_verified(
                &scope,
                "reviewer_correction",
                &source,
                &content_sha,
                Some(&format!("reviewer_correction.{family}")),
            )?;
            if decision == "approve" {
                tx.resolve_verified(&scope, kind, &source, &content_sha, None)?;
            } else if decision == "revise" {
                let mut event =
                    tx.observe_failure(&scope, kind, &source, &content_sha, &[], "", &[])?;
                if text(&review, "target_kind") == "plan" {
                    event = tx.reserve(
                        uuid_of(&event, "event_id"),
                        &format!("plan-revision.{source}"),
                    )?;
                }
                event_exhausted = text(&event, "status") == "exhausted";
                if text(&review, "target_kind") == "code" && !event_exhausted {
                    tx.bind_review(
                        uuid_of(&review, "source_review_id"),
                        uuid_of(&event, "event_id"),
                        &format!("peer-revision.{source}"),
                    )?;
                }
            }
        }
        let mut incident_budget_spent = false;
        if decision == "revise"
            && !tx
                .retained_sources(uuid_of(workflow, "workflow_id"))?
                .is_empty()
        {
            let spent = if text(&review, "target_kind") == "code" {
                tx.budget(
                    text(workflow, "project_alias"),
                    uuid_of(workflow, "root_task_id"),
                )?
                .map(|budget| int_of(&budget, "repair_rounds"))
                .unwrap_or(0)
            } else {
                int_of(workflow, "plan_revisions")
            };
            let limit_key = if text(&review, "target_kind") == "plan" {
                "max_plan_revisions"
            } else {
                "max_code_revisions"
            };
            incident_budget_spent = spent >= self.retry_limit(tx, workflow, limit_key)?;
        }
        let plan_revise_exhausted = text(&review, "target_kind") == "plan"
            && decision == "revise"
            && !self.retry_events_enabled
            && int_of(workflow, "plan_revisions")
                >= self.retry_limit(tx, workflow, "max_plan_revisions")?;
        let receipt: Value;
        if decision == "escalate"
            || event_exhausted
            || incident_budget_spent
            || plan_revise_exhausted
        {
            let cause = if decision == "escalate" {
                "review_verdict"
            } else if event_exhausted {
                "retry_exhausted"
            } else {
                "budget_exhausted"
            };
            self.escalate(tx, workflow, text(&verdict, "summary"), Some(cause))?;
            receipt = json!({
                "status": "escalated",
                "workflow_id": text(workflow, "workflow_id"),
            });
        } else if text(&review, "target_kind") == "plan" {
            let mode = if decision == "approve" {
                "implement"
            } else {
                "plan"
            };
            self.grant(tx, workflow, text(&snapshot, "author_profile"), mode)?;
            let mut note = text(&verdict, "summary").to_string();
            if verdict["findings"]
                .as_array()
                .map(|f| !f.is_empty())
                .unwrap_or(false)
            {
                note += "\n";
                note += &loose_json(&verdict["findings"]);
            }
            if note.len() > 2048 {
                note = text(&verdict, "summary").to_string();
            }
            let recipe = PinnedRecipe::from_snapshot(
                &snapshot,
                if decision == "approve" {
                    "author_implement"
                } else {
                    "author_plan"
                },
                self.native(),
            )?;
            receipt = tx.transition(WorkflowTransition::Plan {
                request: &PlanDecideRequest {
                    project_alias: text(workflow, "project_alias").to_string(),
                    task_id: uuid_of(task, "id"),
                    expected_revision: int_of(task, "revision"),
                    plan_attempt_id: uuid_of(&review, "source_attempt_id"),
                    plan_sha256: text(&review, "source_result_sha256").to_string(),
                    decision: if decision == "approve" {
                        PlanDecision::Resume
                    } else {
                        PlanDecision::Revise
                    },
                    agent_profile: text(&snapshot, "author_profile").to_string(),
                    idempotency_key: key.clone(),
                    note,
                    recipe_digest: recipe.digest.clone(),
                    auto_repair: true,
                    actor: coordinator_actor(),
                    cause: None,
                },
                recipe: &recipe,
                authority: &authority,
            })?;
            tx.update_workflow(
                uuid_of(workflow, "workflow_id"),
                &json!({
                    "phase": if decision == "approve" { "implement" } else { "plan_revision" },
                    "plan_revisions": {"$incr": if decision == "approve" { 0 } else { 1 }},
                }),
            )?;
        } else {
            let source = self.code_review_source(tx, &review, task, &authority)?;
            let budget = if decision == "revise" && !self.retry_events_enabled {
                self.exhausted_code_budget(tx, workflow, task, &source)?
            } else {
                None
            };
            let owner_spent = decision == "revise"
                && tx.owner_continuation_used(uuid_of(workflow, "workflow_id"))?;
            if owner_spent {
                authority.validate(tx, task, "code")?;
                receipt = self.code_handoff(
                    tx,
                    workflow,
                    &review,
                    "owner_continuation_exhausted",
                    budget,
                )?;
            } else if budget.is_some() {
                authority.validate(tx, task, "code")?;
                receipt =
                    self.code_handoff(tx, workflow, &review, "repair_budget_exhausted", budget)?;
            } else {
                if decision == "revise" {
                    self.grant(tx, workflow, text(&snapshot, "author_profile"), "implement")?;
                }
                tx.savepoint("peer_code_decision")?;
                let recipe =
                    PinnedRecipe::from_snapshot(&snapshot, "author_implement", self.native())?;
                let outcome = tx.transition(WorkflowTransition::Review {
                    request: &ReviewDecideRequest {
                        project_alias: text(workflow, "project_alias").to_string(),
                        task_id: uuid_of(task, "id"),
                        expected_revision: int_of(task, "revision"),
                        review_id: uuid_of(&review, "source_review_id"),
                        decision: if decision == "approve" {
                            crate::decision_requests::ReviewDecision::Approve
                        } else {
                            crate::decision_requests::ReviewDecision::Repair
                        },
                        agent_profile: Some(text(&snapshot, "author_profile").to_string()),
                        note: text(&verdict, "summary").to_string(),
                        idempotency_key: key.clone(),
                        findings: verdict["findings"].clone(),
                        verified_finding_ids: verdict["attested_finding_ids"]
                            .as_array()
                            .map(|ids| {
                                ids.iter()
                                    .filter_map(|id| id.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        recipe_digest: Some(recipe.digest.clone()),
                        actor: coordinator_actor(),
                    },
                    recipe: &recipe,
                    authority: &authority,
                });
                match outcome {
                    Ok(value) => {
                        tx.release_savepoint("peer_code_decision")?;
                        receipt = value;
                    }
                    Err(error) => {
                        let p0009 = matches!(
                            &error,
                            WorkError::Store { message } if message.contains("[P0009]")
                        );
                        if !p0009 {
                            return Err(error.into());
                        }
                        tx.rollback_to_savepoint("peer_code_decision")?;
                        tx.release_savepoint("peer_code_decision")?;
                        authority.validate(tx, task, "code")?;
                        receipt = self.code_handoff(
                            tx,
                            workflow,
                            &review,
                            "code_transition_not_reviewable",
                            None,
                        )?;
                    }
                }
                if receipt["status"] != json!("escalated") {
                    tx.update_workflow(
                        uuid_of(workflow, "workflow_id"),
                        &json!({
                            "phase": if decision == "approve" { "publishing" } else { "repair" },
                        }),
                    )?;
                }
            }
        }
        if receipt["status"] != json!("escalated")
            && ["approve", "revise"].contains(&decision.as_str())
            && !plan_revise_exhausted
        {
            let next_task = if present(&receipt, "repair_task_id") {
                uuid_of(&receipt, "repair_task_id")
            } else {
                uuid_of(task, "id")
            };
            tx.update_task(
                next_task,
                &json!({
                    "workflow_feedback_review_id": text(&review, "workflow_review_id"),
                    "workflow_feedback_sha256": content_sha,
                }),
            )?;
        }
        tx.update_workflow_review(
            uuid_of(&review, "workflow_review_id"),
            &json!({"status": "decided"}),
        )?;
        tx.update_task(
            uuid_of(&critic, "id"),
            &json!({
                "status": "completed",
                "accepted_at": {"$now": true},
                "revision": {"$incr": 1},
            }),
        )?;
        Ok(receipt)
    }
}
