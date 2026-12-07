use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::pinned_recipe::PinnedRecipe;
use crate::revival::{validate_revival, Refused, REVIVAL_POLICY};
use crate::work_actors::Actor;
use crate::work_error::WorkError;
use crate::workflow_tx::WorkflowTx;

use super::*;

/// The revival outcome: a receipt, or a recorded refusal.
pub(super) enum RevivalError {
    Refused(Refused),
    Work(WorkError),
}

impl From<WorkError> for RevivalError {
    fn from(error: WorkError) -> Self {
        RevivalError::Work(error)
    }
}

impl WorkflowStore {
    /// revive_workflow: revive one disabled+escalated workflow
    /// or record why not (the refusal audit lands in its own
    /// transaction so it survives).
    pub fn revive_workflow(
        &self,
        project_alias: &str,
        workflow_id: Uuid,
        idempotency_key: &str,
        note: &str,
        actor: Option<Actor>,
    ) -> Result<Value, WorkError> {
        validate_revival(project_alias, &workflow_id, idempotency_key, note)?;
        if !self
            .config
            .allowed_projects
            .iter()
            .any(|project| project == project_alias)
        {
            return Err(WorkError::rejected(404, "not_found"));
        }
        let actor = actor.unwrap_or_else(|| operator_actor(&self.config.owner));
        let key = format!(
            "{}{}",
            crate::revival::REVIVAL_SOURCE_PREFIX,
            idempotency_key
        );
        let intent = json!({
            "policy": REVIVAL_POLICY,
            "workflow_id": workflow_id.to_string(),
            "project_alias": project_alias,
            "idempotency_key": idempotency_key,
            "note": note,
            "actor": actor_json(&actor),
        });
        let mut refusal: Option<Refused> = None;
        let mut prior = Value::Null;
        let mut root_task_id = Uuid::default();
        let project = project_alias.to_string();
        let receipt = self.tx_factory.run(false, &mut |tx| {
            tx.project_lock(&project)?;
            let workflow = tx
                .workflow(workflow_id, true)?
                .filter(|row| {
                    text(row, "owner_id") == self.config.owner
                        && text(row, "project_alias") == project
                })
                .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
            root_task_id = uuid_of(&workflow, "root_task_id");
            if let Some(previous) = tx.action_by_source(workflow_id, "decide", &key)? {
                if previous["intent"] != intent {
                    return Err(WorkError::rejected(409, "idempotency_conflict"));
                }
                if text(&previous, "status") != "completed" || !present(&previous, "finish_receipt")
                {
                    return Err(WorkError::rejected(409, "reconcile_required"));
                }
                return Ok(previous["finish_receipt"]["receipt"].clone());
            }
            prior = json!({
                "phase": workflow["phase"],
                "enabled": workflow["enabled"],
                "escalation_reason": workflow["escalation_reason"],
            });
            match self.revive_in_tx(tx, &workflow, &prior, (&key, &intent), note, &actor) {
                Ok(receipt) => Ok(receipt),
                Err(RevivalError::Refused(refused)) => {
                    refusal = Some(refused);
                    Ok(Value::Null)
                }
                Err(RevivalError::Work(error)) => Err(error),
            }
        })?;
        if !receipt.is_null() {
            return Ok(receipt);
        }
        let refused = refusal.ok_or_else(|| WorkError::store("revival produced no outcome"))?;
        let detail: String = refused.detail.chars().take(512).collect();
        self.tx_factory.run(false, &mut |tx| {
            tx.project_lock(&project)?;
            tx.insert_event(
                &project,
                root_task_id,
                "checkpoint",
                json!({
                    "stage": "workflow_revival_refused",
                    "policy": REVIVAL_POLICY,
                    "workflow_id": workflow_id.to_string(),
                    "reason": refused.reason,
                    "detail": detail,
                    "prior_state": prior,
                    "idempotency_key": idempotency_key,
                }),
                &actor,
                None,
                None,
                false,
            )?;
            Ok(Value::Null)
        })?;
        Ok(json!({
            "status": "refused",
            "reason": refused.reason,
            "detail": refused.detail,
            "workflow_id": workflow_id.to_string(),
            "prior_state": prior,
        }))
    }

    /// _revive.
    pub(super) fn revive_in_tx(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        prior: &Value,
        continuation: (&str, &Value),
        note: &str,
        actor: &Actor,
    ) -> Result<Value, RevivalError> {
        let (key, intent) = continuation;
        let workflow_id = uuid_of(workflow, "workflow_id");
        let project = text(workflow, "project_alias");
        if bool_of(workflow, "enabled") || text(workflow, "phase") != "escalated" {
            return Err(RevivalError::Refused(Refused::new(
                "not_escalated",
                "Only a disabled, escalated workflow can be revived.",
            )));
        }
        if tx.revival_live(workflow_id)? {
            return Err(RevivalError::Refused(Refused::new(
                "attempt_live",
                "An attempt, lease, queued task or pending action is still live; reconcile it first.",
            )));
        }
        if tx.operator_cancelled(workflow_id)? {
            return Err(RevivalError::Refused(Refused::new(
                "operator_cancelled",
                "A person cancelled work in this workflow; it is never reopened.",
            )));
        }
        let root = tx.task_in_project(project, uuid_of(workflow, "root_task_id"), true)?;
        let plan = match &root {
            Some(root) if present(root, "plan_decision_id") => {
                tx.plan_decision(uuid_of(root, "plan_decision_id"))?
            }
            _ => None,
        };
        let plan = plan
            .filter(|plan| {
                text(plan, "decision") == "resume"
                    && root
                        .as_ref()
                        .map(|root| plan["task_id"] == root["id"])
                        .unwrap_or(false)
            })
            .ok_or_else(|| {
                RevivalError::Refused(Refused::new(
                    "plan_not_approved",
                    "The workflow Plan was never approved; revival needs an approved Plan.",
                ))
            })?;
        let root = root.ok_or_else(|| WorkError::store("workflow root task vanished"))?;
        if tx.count_actions_by_source_prefix(
            workflow_id,
            Some("decide"),
            crate::revival::REVIVAL_SOURCE_PREFIX,
        )? >= crate::revival::REVIVAL_LIMIT
        {
            return Err(RevivalError::Refused(Refused::new(
                "revival_limit",
                "This workflow already used its bounded revivals.",
            )));
        }
        tx.savepoint("workflow_revival_grant")?;
        tx.update_workflow(
            workflow_id,
            &json!({"enabled": true, "phase": "implement", "escalation_reason": ""}),
        )?;
        let grant = (|| -> Result<Value, WorkError> {
            let snapshot = self.snapshot_of(workflow)?;
            self.grant(tx, workflow, text(&snapshot, "author_profile"), "implement")?;
            self.grant(tx, workflow, text(&snapshot, "reviewer_profile"), "review")?;
            let enabled = self
                .config
                .profile(text(&snapshot, "author_profile"))
                .map(|profile| profile.execution_enabled)
                .unwrap_or(false);
            if !enabled {
                return Err(denied());
            }
            Ok(snapshot)
        })();
        let snapshot = match grant {
            Ok(snapshot) => {
                tx.release_savepoint("workflow_revival_grant")?;
                snapshot
            }
            Err(WorkError::Rejected { code, .. }) => {
                tx.rollback_to_savepoint("workflow_revival_grant")?;
                return Err(RevivalError::Refused(Refused::new(
                    "grant_not_covered",
                    &format!("The current grant does not cover the workflow profiles ({code})."),
                )));
            }
            Err(error) => return Err(RevivalError::Work(error)),
        };
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_implement", self.native())
            .map_err(WorkError::store)?;
        if tx.queue_count(project)? >= self.config.max_pending {
            return Err(RevivalError::Work(WorkError::rejected(503, "queue_full")));
        }
        let task_id = Uuid::new_v4();
        let receipt = json!({
            "status": "revived",
            "project_alias": project,
            "workflow_id": workflow_id.to_string(),
            "task_id": task_id.to_string(),
            "revision": 1,
            "recipe_digest": recipe.digest,
            "plan_decision_id": text(&plan, "decision_id"),
            "prior_state": prior,
        });
        let mut prompt = format!(
            "{}\n\nRevival note: the earlier attempts of this workflow were stopped by an escalation and remain cancelled. Implement the approved Plan from the current base.\nOperator context: {}",
            text(&root, "prompt"),
            note
        );
        prompt = prompt.chars().take(65536).collect();
        let mut digest_intent = intent.clone();
        digest_intent["task_id"] = json!(task_id.to_string());
        tx.insert_task(&json!({
            "owner_id": self.config.owner,
            "project_alias": project,
            "id": task_id.to_string(),
            "idempotency_key": format!("revival-{task_id}"),
            "intent_digest": sha256_hex(canonical_json(&digest_intent).as_bytes()),
            "base_revision": root["base_revision"],
            "mode": "implement",
            "agent_profile": text(&snapshot, "author_profile"),
            "title": prepare_title(&format!("Revive {}", text(&root, "title")))?,
            "prompt": prompt,
            "acceptance_criteria": root["acceptance_criteria"],
            "pinned_recipe": recipe.to_dict(),
            "recipe_digest": recipe.digest,
            "status": "queued",
            "revision": 1,
            "auto_repair": root["auto_repair"],
            "review_required": root["review_required"],
            "workflow_required": true,
            "workflow_id": workflow_id.to_string(),
            "parent_task_id": text(&root, "id"),
            "repair_root_task_id": text(&root, "id"),
            "scope_plan_decision_id": text(&plan, "decision_id"),
        }))?;
        tx.insert_action(&json!({
            "workflow_id": workflow_id.to_string(),
            "owner_id": self.config.owner,
            "project_alias": project,
            "kind": "decide",
            "source_key": key,
            "status": "completed",
            "intent": intent,
            "finish_receipt": {"status": "workflow_revived", "receipt": receipt},
        }))?;
        tx.insert_event(
            project,
            uuid_of(&root, "id"),
            "checkpoint",
            json!({
                "stage": "workflow_revived",
                "policy": REVIVAL_POLICY,
                "workflow_id": workflow_id.to_string(),
                "prior_state": prior,
                "continuation_task_id": task_id.to_string(),
                "plan_decision_id": text(&plan, "decision_id"),
                "idempotency_key": intent["idempotency_key"],
            }),
            actor,
            None,
            None,
            false,
        )?;
        tx.insert_event(
            project,
            task_id,
            "queued",
            json!({
                "project_alias": project,
                "task_id": task_id.to_string(),
                "revision": 1,
                "status": "queued",
                "recipe_digest": recipe.digest,
            }),
            actor,
            None,
            None,
            true,
        )?;
        tx.notify_jobs()?;
        Ok(receipt)
    }
}
