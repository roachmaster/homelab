use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::peer_review::{parse_review_target, validate_review_target};
use crate::pinned_recipe::PinnedRecipe;
use crate::work_error::WorkError;
use crate::workflow_tx::WorkflowTx;

use super::*;

impl WorkflowStore {
    /// process(): apply one leased review/decide action.
    pub fn process(&self, job: &Value) -> Result<(), WorkError> {
        let project = text(job, "project_alias").to_string();
        let review_key = uuid_of(job, "workflow_review_id");
        let action_key = uuid_of(job, "action_id");
        let job_token = job["lease_token"].clone();
        self.tx_factory
            .run(false, &mut |tx| {
                tx.project_lock(&project)?;
                let Some((source_task_id, root_task_id)) = tx.review_identity(review_key)? else {
                    return Ok(Value::Null);
                };
                if root_task_id != source_task_id {
                    tx.lock_task(root_task_id)?;
                }
                let task = tx
                    .task(source_task_id, true)?
                    .ok_or_else(|| WorkError::store("workflow source task vanished"))?;
                let review = tx
                    .workflow_review(review_key, true)?
                    .ok_or_else(|| WorkError::store("workflow review vanished"))?;
                let Some(action) = tx.action(action_key, true)? else {
                    return Ok(Value::Null);
                };
                if text(&action, "status") != "leased" || action["lease_token"] != job_token {
                    return Ok(Value::Null);
                }
                if !tx.lease_valid(action_key)? {
                    return Err(WorkError::rejected(409, "reconcile_required"));
                }
                let workflow = tx
                    .workflow(uuid_of(&action, "workflow_id"), true)?
                    .ok_or_else(|| WorkError::store("workflow vanished"))?;
                tx.savepoint("workflow_action")?;
                let outcome = self.process_inner(tx, &workflow, &review, &task, &action);
                match outcome {
                    Ok(receipt) => {
                        tx.update_action(
                            action_key,
                            &json!({
                                "status": "completed",
                                "finish_token": action["lease_token"],
                                "finish_receipt": receipt,
                                "lease_token": Value::Null,
                                "lease_expires_at": Value::Null,
                            }),
                        )?;
                    }
                    Err(error) => {
                        tx.rollback_to_savepoint("workflow_action")?;
                        if let FlowError::Work(WorkError::Rejected { status, code }) = &error {
                            if code == "reconcile_required" || *status >= 500 {
                                return Ok(Value::Null);
                            }
                        }
                        let suffix = match &error {
                            FlowError::Work(WorkError::Rejected { code, .. }) => code.clone(),
                            FlowError::Peer(_) => "PeerReviewError".to_string(),
                            FlowError::Work(_) => "ValueError".to_string(),
                        };
                        self.escalate(
                            tx,
                            &workflow,
                            &format!("Peer review could not safely continue: {suffix}"),
                            None,
                        )?;
                        let mut set = json!({"status": "escalated"});
                        if review
                            .as_object()
                            .map(|o| o.contains_key("diagnostics"))
                            .unwrap_or(false)
                        {
                            set["diagnostics"] = match &error {
                                FlowError::Peer(peer) if peer.check.is_some() => json!({
                                    "check": peer.check,
                                    "detail": Value::Object(peer.detail.clone()),
                                }),
                                _ => Value::Null,
                            };
                        }
                        tx.update_workflow_review(review_key, &set)?;
                    }
                }
                Ok(Value::Null)
            })
            .map(|_| ())
    }

    pub(super) fn process_inner(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        review: &Value,
        task: &Value,
        action: &Value,
    ) -> FlowResult<Value> {
        self.current_policy(tx, workflow)?;
        if !bool_of(workflow, "enabled")
            || ["cancelled", "escalated", "completed"].contains(&text(workflow, "phase"))
        {
            return Err(denied().into());
        }
        if task["revision"] != review["source_revision"]
            || task["latest_attempt_id"] != review["source_attempt_id"]
            || text(task, "status") != "awaiting_review"
        {
            return Err(mismatch().into());
        }
        if text(action, "kind") == "review" {
            self.admit_reviewer(tx, workflow, review, task, None)
        } else {
            let target = parse_review_target(
                text(review, "target_json").as_bytes(),
                text(review, "target_sha256"),
            )?;
            self.apply_verdict(tx, workflow, review, task, action, &target)
        }
    }

    /// _admit_reviewer.
    pub(crate) fn admit_reviewer(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        review: &Value,
        task: &Value,
        idempotency_key: Option<&str>,
    ) -> FlowResult<Value> {
        let snapshot = self.snapshot_of(workflow)?;
        self.grant(tx, workflow, text(&snapshot, "reviewer_profile"), "review")?;
        let source = tx.artifact(uuid_of(task, "id"), uuid_of(review, "source_attempt_id"))?;
        let reviewer_id = Uuid::new_v4();
        let assignment = tx
            .task_in_project(
                text(workflow, "project_alias"),
                uuid_of(workflow, "root_task_id"),
                false,
            )?
            .ok_or_else(mismatch)?;
        let mut target = json!({
            "version": 1,
            "workflow_id": text(workflow, "workflow_id"),
            "workflow_review_id": text(review, "workflow_review_id"),
            "policy_digest": text(workflow, "policy_digest"),
            "target_kind": text(review, "target_kind"),
            "reviewer_task_id": reviewer_id.to_string(),
            "author_profile": text(&snapshot, "author_profile"),
            "reviewer_profile": text(&snapshot, "reviewer_profile"),
            "source_task_id": text(task, "id"),
            "source_attempt_id": text(review, "source_attempt_id"),
            "source_result_sha256": text(review, "source_result_sha256"),
            "source_revision": int_of(review, "source_revision"),
            "base_revision": if present(review, "candidate_commit") {
                review["candidate_commit"].clone()
            } else {
                task["base_revision"].clone()
            },
            "plan_revision": int_of(workflow, "plan_revisions"),
            "plan_decision_id": Value::Null,
            "review_id": if present(review, "source_review_id") {
                review["source_review_id"].clone()
            } else {
                Value::Null
            },
            "candidate_commit": review["candidate_commit"],
            "gate_manifest_sha256": review["gate_manifest_sha256"],
            "integration_base": Value::Null,
            "workspace_digest": Value::Null,
            "source_text": source["content"],
            "request_prompt": assignment["prompt"],
            "acceptance_criteria": assignment["acceptance_criteria"],
            "findings": [],
            "verification": Value::Null,
            "approved_plan": Value::Null,
        });
        crate::defect::merge_defect_context(&mut target, &assignment);
        if text(review, "target_kind") == "code" {
            let local = tx
                .review_row(uuid_of(review, "source_review_id"), true)?
                .ok_or_else(|| WorkError::rejected(409, "not_reviewable"))?;
            if text(&local, "status") != "awaiting_review"
                || local["verification"]["checks_passed"] != json!(true)
                || local["verification"]["cleanup_confirmed"] != json!(true)
            {
                return Err(WorkError::rejected(409, "not_reviewable").into());
            }
            let plan_id = if present(task, "plan_decision_id") {
                uuid_of(task, "plan_decision_id")
            } else {
                uuid_of(task, "scope_plan_decision_id")
            };
            let plan = tx
                .plan_decision(plan_id)?
                .filter(|plan| text(plan, "decision") == "resume")
                .ok_or_else(|| WorkError::rejected(409, "not_reviewable"))?;
            let plan_source =
                tx.artifact(uuid_of(&plan, "task_id"), uuid_of(&plan, "plan_attempt_id"))?;
            let verified: Vec<String> = local["verified_finding_ids"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let findings: Vec<Value> = local["findings"]
                .as_array()
                .map(|findings| {
                    findings
                        .iter()
                        .map(|finding| {
                            let mut finding = finding.clone();
                            if verified.iter().any(|id| id == text(&finding, "finding_id")) {
                                finding["status"] = json!("verified");
                            } else if !present(&finding, "status") {
                                finding["status"] = json!("open");
                            }
                            finding
                        })
                        .collect()
                })
                .unwrap_or_default();
            let checks: Vec<Value> = local["verification"]["checks"]
                .as_array()
                .map(|checks| {
                    checks
                        .iter()
                        .map(|check| {
                            json!({
                                "check_id": check["check_id"],
                                "status": check["status"],
                                "head_sha": check["head_sha"],
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            target["plan_decision_id"] = json!(text(&plan, "decision_id"));
            target["integration_base"] = local["verification"]["integration_base"].clone();
            target["workspace_digest"] =
                local["verification"]["candidate_workspace_digest"].clone();
            target["findings"] = json!(findings);
            target["verification"] = json!({
                "checks_passed": true,
                "toolchain": local["verification"]
                    .get("toolchain")
                    .cloned()
                    .unwrap_or_else(|| json!("Not reported")),
                "checks": checks,
            });
            target["approved_plan"] = json!({
                "attempt_id": text(&plan, "plan_attempt_id"),
                "sha256": text(&plan, "plan_sha256"),
                "content": plan_source["content"],
            });
        }
        let target = validate_review_target(&target)?;
        let raw = canonical_json(&target);
        if raw.len() > MAX_TARGET_BYTES {
            return Err(WorkError::store("target_resource_bound").into());
        }
        let digest = sha256_hex(raw.as_bytes());
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "reviewer_review", self.native())?;
        if tx.queue_count(text(workflow, "project_alias"))? >= self.config.max_pending {
            return Err(WorkError::rejected(503, "queue_full").into());
        }
        let mut prompt = "Independently review the immutable agent-review.json target. Return exactly the specified source-bound JSON verdict. Do not modify source, execute builds, or implement fixes.".to_string();
        if present(review, "supersedes_review_id") {
            prompt += &format!(
                " Copy context_sha256 exactly as {digest} (64 lowercase hexadecimal characters). Check every identity against the supplied target before returning JSON."
            );
        }
        let receipt = json!({
            "task_id": reviewer_id.to_string(),
            "project_alias": text(workflow, "project_alias"),
            "revision": 1,
            "status": "queued",
            "recipe_digest": recipe.digest,
        });
        tx.insert_task(&json!({
            "owner_id": self.config.owner,
            "project_alias": text(workflow, "project_alias"),
            "id": reviewer_id.to_string(),
            "idempotency_key": idempotency_key
                .map(str::to_string)
                .unwrap_or_else(|| format!("peer-{}", text(review, "workflow_review_id"))),
            "intent_digest": sha256_hex(canonical_json(&target).as_bytes()),
            "base_revision": target["base_revision"],
            "mode": "review",
            "agent_profile": text(&snapshot, "reviewer_profile"),
            "title": prepare_title(&format!("Review {}", text(task, "title")))?,
            "prompt": prompt,
            "acceptance_criteria": "Return a strict source-bound verdict only.",
            "pinned_recipe": recipe.to_dict(),
            "recipe_digest": recipe.digest,
            "status": "queued",
            "revision": 1,
            "auto_repair": false,
            "review_required": false,
            "workflow_required": true,
            "workflow_id": text(workflow, "workflow_id"),
            "workflow_review_id": text(review, "workflow_review_id"),
            "review_target_sha256": digest,
        }))?;
        tx.update_workflow_review(
            uuid_of(review, "workflow_review_id"),
            &json!({
                "target_json": raw,
                "target_sha256": digest,
                "reviewer_task_id": reviewer_id.to_string(),
                "status": "reviewing",
            }),
        )?;
        tx.insert_event(
            text(workflow, "project_alias"),
            reviewer_id,
            "queued",
            receipt.clone(),
            &coordinator_actor(),
            None,
            None,
            true,
        )?;
        tx.notify_jobs()?;
        Ok(receipt)
    }

    /// _code_review_source.
    pub(super) fn code_review_source(
        &self,
        tx: &mut dyn WorkflowTx,
        review: &Value,
        task: &Value,
        authority: &BoundDelegatedAuthority,
    ) -> FlowResult<Value> {
        authority.validate(tx, task, "code")?;
        let source = tx
            .review_row(uuid_of(review, "source_review_id"), true)?
            .ok_or_else(mismatch)?;
        if text(&source, "status") != "awaiting_review"
            || source["attempt_id"] != task["latest_attempt_id"]
            || source["plan_decision_id"] != task["plan_decision_id"]
            || source["scope_plan_decision_id"] != task["scope_plan_decision_id"]
            || source["candidate_commit"] != review["candidate_commit"]
            || source["gate_manifest_sha256"] != review["gate_manifest_sha256"]
            || source["verification"]["checks_passed"] != json!(true)
            || source["verification"]["cleanup_confirmed"] != json!(true)
        {
            return Err(mismatch().into());
        }
        Ok(source)
    }

    /// _exhausted_code_budget.
    pub(crate) fn exhausted_code_budget(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        task: &Value,
        source: &Value,
    ) -> Result<Option<Value>, WorkError> {
        let root = if present(task, "repair_root_task_id") {
            uuid_of(task, "repair_root_task_id")
        } else {
            uuid_of(task, "id")
        };
        let Some(budget) = tx.budget(text(workflow, "project_alias"), root)? else {
            return Ok(None);
        };
        let evidence = json!({
            "repair_rounds": int_of(&budget, "repair_rounds"),
            "max_rounds": budget["policy"]["max_rounds"],
            "stagnant_rounds": i64::max(
                int_of(&budget, "stagnant_rounds"),
                int_of(source, "stagnant_rounds"),
            ),
            "max_stagnant_rounds": budget["policy"]["max_stagnant_rounds"],
        });
        if evidence["repair_rounds"].as_i64().unwrap_or(0)
            >= evidence["max_rounds"].as_i64().unwrap_or(0)
            || evidence["stagnant_rounds"].as_i64().unwrap_or(0)
                >= evidence["max_stagnant_rounds"].as_i64().unwrap_or(0)
        {
            return Ok(Some(evidence));
        }
        Ok(None)
    }

    /// _code_handoff.
    pub(super) fn code_handoff(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        review: &Value,
        reason: &str,
        budget: Option<Value>,
    ) -> FlowResult<Value> {
        let note = if reason == "repair_budget_exhausted" {
            "Independent code review requested revisions; the frozen repair budget is exhausted."
        } else {
            "The source-bound code decision was rejected by a repair/publication guard; retained verdict requires reconciliation."
        };
        self.escalate(tx, workflow, note, None)?;
        let mut receipt = json!({
            "status": "escalated",
            "reason": reason,
            "workflow_id": text(workflow, "workflow_id"),
            "workflow_review_id": text(review, "workflow_review_id"),
            "review_id": text(review, "source_review_id"),
        });
        if let Some(budget) = budget {
            receipt["budget"] = budget;
        }
        Ok(receipt)
    }
}
