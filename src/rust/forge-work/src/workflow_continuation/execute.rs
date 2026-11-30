use serde_json::{json, Value};
use uuid::Uuid;

use super::*;
use crate::execution_policy::sha256_canonical;
use crate::work_error::WorkError;
use crate::workflow::{
    coordinator_actor, int_of, operator_actor, prepare_title, present, ready_for_recipe, text,
    truncate_chars, uuid_of, WorkflowStore, NATIVE_POLICY_DIGESTS,
};
use crate::workflow_tx::WorkflowTx;

impl WorkflowContinuation {
    pub fn new(
        evidence: Box<dyn RetryEvidencePort>,
        profile_branches: Vec<(String, String)>,
    ) -> Self {
        Self {
            evidence,
            profile_branches,
        }
    }

    pub(super) fn branch_qualified(&self, profile: &str) -> bool {
        let Some((_, owned)) = OWNED_FEATURE_BRANCHES
            .iter()
            .find(|(alias, _)| *alias == profile)
        else {
            return false;
        };
        self.profile_branches
            .iter()
            .any(|(alias, branch)| alias == profile && branch == owned)
    }

    /// _lock: root-before-workflow lock order, matching
    /// operator cancellation.
    pub(super) fn lock(
        &self,
        flow: &WorkflowStore,
        tx: &mut dyn WorkflowTx,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<(Value, Value), WorkError> {
        flow.require_project(project)?;
        tx.project_lock(project)?;
        let root_id = tx
            .workflow_root(project, workflow_id)?
            .ok_or_else(|| rejected(404, "not_found"))?;
        let root = tx
            .task(root_id, true)?
            .ok_or_else(|| rejected(404, "not_found"))?;
        tx.lock_workflow_tasks(workflow_id)?;
        let workflow = tx
            .workflow(workflow_id, true)?
            .ok_or_else(|| rejected(404, "not_found"))?;
        Ok((root, workflow))
    }

    /// _source: bind the exact historical source, including
    /// cancellation and stop evidence, for the fingerprint.
    pub(super) fn source(
        &self,
        flow: &WorkflowStore,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
    ) -> Result<Value, WorkError> {
        let workflow_id = uuid_of(workflow, "workflow_id");
        let parts = tx.continuation_source(
            text(workflow, "project_alias"),
            workflow_id,
            uuid_of(workflow, "root_task_id"),
        )?;
        Ok(json!({
            "workflow": {
                "snapshot": workflow["snapshot"],
                "policy_digest": workflow["policy_digest"],
                "phase": workflow["phase"],
                "enabled": workflow["enabled"],
                "escalation_reason": workflow["escalation_reason"],
                "plan_revisions": workflow["plan_revisions"],
            },
            "effective": flow.snapshot_of(workflow)?,
            "tasks": parts["tasks"],
            "attempts": parts["attempts"],
            "stops": parts["stops"],
            "events": parts["events"],
            "controls": parts["controls"],
            "retry_events": self.evidence.read(
                text(workflow, "owner_id"),
                text(workflow, "project_alias"),
                workflow_id,
            )?,
            "repair_budget": parts["repair_budget"],
        }))
    }

    pub fn inspect(
        &self,
        flow: &WorkflowStore,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<Value, WorkError> {
        flow.tx_factory().run(false, &mut |tx| {
            let (_root, workflow) = self.lock(flow, tx, project, workflow_id)?;
            let source = self.source(flow, tx, &workflow)?;
            let retained: Vec<Value> = source["tasks"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(task_binding)
                .collect();
            Ok(json!({
                "policy": CONTINUATION_POLICY,
                "workflow_id": workflow_id.to_string(),
                "source_sha256": sha256_canonical(&source),
                "retained_sources": retained,
            }))
        })
    }

    /// execute: admit one new Plan in the original workflow
    /// under the locked source fingerprint.
    pub fn execute(
        &self,
        flow: &WorkflowStore,
        command: &PolicyIncidentContinuation,
    ) -> Result<Value, WorkError> {
        let intent = json!({
            "policy": CONTINUATION_POLICY,
            "project_alias": command.project_alias,
            "workflow_id": command.workflow_id.to_string(),
            "source_sha256": command.source_sha256,
            "idempotency_key": command.idempotency_key.to_string(),
            "note": command.note,
        });
        let key = format!("{CONTINUATION_PREFIX}{}", command.idempotency_key);
        flow.tx_factory().run(false, &mut |tx| {
            let (root, workflow) =
                self.lock(flow, tx, &command.project_alias, command.workflow_id)?;
            let workflow_id = command.workflow_id;
            if let Some(previous) = tx.action_by_source(workflow_id, "decide", &key)? {
                if previous["intent"] != intent {
                    return Err(rejected(409, "idempotency_conflict"));
                }
                return Ok(previous["finish_receipt"]["receipt"].clone());
            }
            if workflow["enabled"].as_bool() == Some(true)
                || text(&workflow, "phase") != "escalated"
                || text(&workflow, "escalation_reason") != INCIDENT
            {
                return Err(rejected(409, "not_policy_incident"));
            }
            if !tx
                .actions_by_source_prefix(workflow_id, None, CONTINUATION_PREFIX)?
                .is_empty()
            {
                return Err(rejected(409, "continuation_limit"));
            }
            let source = self.source(flow, tx, &workflow)?;
            if sha256_canonical(&source) != command.source_sha256 {
                return Err(rejected(409, "source_changed"));
            }
            let operator_cancelled = source["controls"]
                .as_array()
                .map(|controls| {
                    controls
                        .iter()
                        .any(|control| text(control, "action") == "cancel")
                })
                .unwrap_or(false)
                || source["events"]
                    .as_array()
                    .map(|events| {
                        events.iter().any(|event| {
                            matches!(text(event, "event_kind"), "cancelled" | "cancel_requested")
                                && (event["payload"]["cause"].as_str()
                                    == Some("operator_request")
                                    || event["payload"]["actor"]["kind"].as_str()
                                        == Some("operator"))
                        })
                    })
                    .unwrap_or(false);
            if operator_cancelled {
                return Err(rejected(409, "operator_cancelled"));
            }
            let tasks = source["tasks"].as_array().cloned().unwrap_or_default();
            if tasks.iter().any(|task| {
                matches!(
                    text(task, "status"),
                    "queued" | "running" | "cancel_requested" | "needs_reconcile"
                )
            }) {
                return Err(reconcile_required());
            }
            let stops = source["stops"].as_array().cloned().unwrap_or_default();
            let attempts = source["attempts"].as_array().cloned().unwrap_or_default();
            if attempts.iter().any(|attempt| {
                text(attempt, "phase") != "stopped"
                    || attempt["reservation_active"].as_bool() == Some(true)
                    || present(attempt, "lease_expires_at")
                    || !stops
                        .iter()
                        .any(|stop| stop["attempt_id"] == attempt["attempt_id"])
            }) {
                return Err(reconcile_required());
            }
            if tx.continuation_busy(workflow_id)? {
                return Err(reconcile_required());
            }
            // Existing publications need their own remote/
            // rollback reconciliation. Recovery does not reset,
            // resolve or manufacture retry observations.
            let retry_events = source["retry_events"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if evidence_exhausted(&retry_events) {
                return Err(rejected(409, "retry_exhausted"));
            }
            if int_of(&workflow, "plan_revisions")
                >= flow.retry_limit(tx, &workflow, "max_plan_revisions")?
            {
                return Err(rejected(409, "retry_exhausted"));
            }
            flow.current_policy(tx, &workflow)?;
            let snapshot = flow.snapshot_of(&workflow)?;
            // Review runs use pinned detached read-only
            // snapshots. Only the author can develop/publish,
            // and must have the owned feature ref.
            if !self.branch_qualified(text(&snapshot, "author_profile")) {
                return Err(rejected(409, "branch_not_qualified"));
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "plan", "escalation_reason": ""}),
            )?;
            for (profile, mode) in [
                (text(&snapshot, "author_profile"), "plan"),
                (text(&snapshot, "author_profile"), "implement"),
                (text(&snapshot, "reviewer_profile"), "review"),
            ] {
                flow.grant(tx, &workflow, profile, mode)?;
            }
            let digests: Vec<String> =
                NATIVE_POLICY_DIGESTS.iter().map(|d| d.to_string()).collect();
            let ready = tx.readiness(Some(&digests))?;
            for (role, mode, entry) in [
                ("author_profile", "plan", "author_plan"),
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
            if tx.queue_count(&command.project_alias)? >= flow.config().max_pending {
                return Err(rejected(503, "queue_full"));
            }
            let task_id = Uuid::new_v4();
            let author_recipe = recipe(flow, &snapshot, "author_plan")?;
            let base = tx
                .delivery_head(&command.project_alias)?
                .unwrap_or_else(|| text(&root, "base_revision").to_string());
            let prompt = truncate_chars(
                &format!(
                    "{}\n\nCoordinator incident continuation: inspect current main and retained evidence. Write a fresh Plan for the remaining acceptance criteria. Earlier approvals do not approve this new Plan. Develop only on your assigned feature branch. Preserve previous workspaces and receipts. Operator context: {}",
                    text(&root, "prompt"),
                    command.note
                ),
                65536,
            );
            tx.insert_task(&json!({
                "owner_id": flow.config().owner,
                "project_alias": command.project_alias,
                "id": task_id.to_string(),
                "idempotency_key": format!("continuation-{task_id}"),
                "intent_digest": sha256_canonical(&intent),
                "base_revision": base,
                "mode": "plan",
                "agent_profile": text(&snapshot, "author_profile"),
                "title": prepare_title(&format!("Continue {}", text(&root, "title")))?,
                "prompt": prompt,
                "acceptance_criteria": root["acceptance_criteria"],
                "pinned_recipe": author_recipe.to_dict(),
                "recipe_digest": author_recipe.digest,
                "status": "queued",
                "revision": 1,
                "auto_repair": root["auto_repair"],
                "review_required": root["review_required"],
                "workflow_required": true,
                "workflow_id": workflow_id.to_string(),
                "parent_task_id": root["id"],
                "repair_root_task_id": root["id"],
            }))?;
            let retained: Vec<Value> = tasks.iter().map(task_binding).collect();
            let receipt = json!({
                "status": "plan_queued",
                "policy": CONTINUATION_POLICY,
                "workflow_id": workflow_id.to_string(),
                "task_id": task_id.to_string(),
                "base_revision": base,
                "source_sha256": command.source_sha256,
                "prior_state": source["workflow"],
                "preserved_retry_events": retry_events,
                "repair_budget_sha256": sha256_canonical(&source["repair_budget"]),
                "retained_sources": retained,
            });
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
            let actor = operator_actor(&flow.config().owner);
            let mut continued = receipt.clone();
            continued["stage"] = json!("policy_incident_continued");
            tx.insert_event(
                &command.project_alias,
                uuid_of(&root, "id"),
                "checkpoint",
                continued,
                &actor,
                None,
                None,
                false,
            )?;
            tx.insert_event(
                &command.project_alias,
                uuid_of(&root, "id"),
                "checkpoint",
                json!({
                    "workflow_id": workflow_id.to_string(),
                    "phase": "plan",
                    "related_task_id": task_id.to_string(),
                    "summary": "Policy incident recovered. A fresh Plan against the recorded base is queued; independent review is required.",
                }),
                &coordinator_actor(),
                None,
                None,
                false,
            )?;
            tx.insert_event(
                &command.project_alias,
                task_id,
                "queued",
                json!({
                    "stage": "fresh_plan_required",
                    "revision": 1,
                    "status": "queued",
                    "project_alias": command.project_alias,
                    "task_id": task_id.to_string(),
                    "recipe_digest": author_recipe.digest,
                    "source_workflow_id": workflow_id.to_string(),
                }),
                &actor,
                None,
                None,
                true,
            )?;
            tx.notify_jobs()?;
            Ok(receipt)
        })
    }
}
