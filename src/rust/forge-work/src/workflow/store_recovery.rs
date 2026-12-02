use serde_json::{json, Value};

use crate::retry_policy::AGENT_RETRY_LIMIT;
use crate::revival::superseded_by_revival;
use crate::work_error::WorkError;
use crate::workflow_continuation::is_retained_source;
use crate::workflow_tx::WorkflowTx;

use super::*;

impl WorkflowStore {
    /// _apply_retry_allowances: only the explicitly selected
    /// common twenty-attempt policy widens old ledgers, and only
    /// on the legacy path (no durable retry events).
    pub fn apply_retry_allowances(&self) -> Result<(), WorkError> {
        if self.retry_events_enabled {
            return Ok(());
        }
        if [
            "max_rounds",
            "max_stagnant_rounds",
            "max_infrastructure_retries",
        ]
        .iter()
        .any(|key| self.config.repair_policy[key].as_i64() != Some(AGENT_RETRY_LIMIT))
        {
            return Ok(());
        }
        let repair_policy = self.config.repair_policy.clone();
        self.tx_factory
            .run(false, &mut |tx| {
                if !tx.amend_policy_available()? {
                    return Ok(Value::Null);
                }
                let position = self.retry_allowance_position.borrow().clone();
                let rows =
                    tx.allowance_workflows(position.as_ref().map(|(at, id)| (at.as_str(), *id)))?;
                if rows.len() == 64 {
                    let last = rows.last().cloned().unwrap_or(Value::Null);
                    *self.retry_allowance_position.borrow_mut() = Some((
                        last["created_at"].as_str().unwrap_or_default().to_string(),
                        uuid_of(&last, "workflow_id"),
                    ));
                } else {
                    *self.retry_allowance_position.borrow_mut() = None;
                }
                for workflow in &rows {
                    let policy = match self.current_policy(tx, workflow) {
                        Ok(policy) => policy,
                        Err(WorkError::Rejected { .. }) => continue,
                        Err(error) => return Err(error),
                    };
                    if policy.max_plan_revisions != AGENT_RETRY_LIMIT {
                        continue;
                    }
                    let enabled = [&policy.author_profile, &policy.reviewer_profile]
                        .iter()
                        .all(|alias| {
                            self.config
                                .profile(alias)
                                .map(|profile| profile.execution_enabled)
                                .unwrap_or(false)
                        });
                    if !enabled {
                        continue;
                    }
                    tx.project_lock(text(workflow, "project_alias"))?;
                    tx.amend_retry_allowance(
                        text(workflow, "project_alias"),
                        uuid_of(workflow, "root_task_id"),
                        &repair_policy,
                    )?;
                }
                let position = self.manual_allowance_position.borrow().clone();
                let manual = tx.allowance_manual_tasks(
                    &repair_policy,
                    position.as_ref().map(|(at, id)| (at.as_str(), *id)),
                )?;
                if manual.len() == 64 {
                    let last = manual.last().cloned().unwrap_or(Value::Null);
                    *self.manual_allowance_position.borrow_mut() = Some((
                        last["created_at"].as_str().unwrap_or_default().to_string(),
                        uuid_of(&last, "id"),
                    ));
                } else {
                    *self.manual_allowance_position.borrow_mut() = None;
                }
                for row in &manual {
                    let profile = self.config.profile(text(row, "agent_profile"));
                    let allowed = profile
                        .map(|profile| profile.execution_enabled)
                        .unwrap_or(false)
                        && self
                            .config
                            .allowed_modes
                            .iter()
                            .any(|mode| mode == text(row, "mode"));
                    if !allowed {
                        continue;
                    }
                    tx.project_lock(text(row, "project_alias"))?;
                    tx.amend_retry_allowance(
                        text(row, "project_alias"),
                        uuid_of(row, "id"),
                        &repair_policy,
                    )?;
                }
                Ok(Value::Null)
            })
            .map(|_| ())
    }

    /// _queue_review.
    pub(super) fn queue_review(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        task: &Value,
        local: Option<&Value>,
    ) -> Result<(), WorkError> {
        let workflow_id = uuid_of(workflow, "workflow_id");
        let row = json!({
            "workflow_id": workflow_id.to_string(),
            "owner_id": self.config.owner,
            "project_alias": text(workflow, "project_alias"),
            "target_kind": if local.is_some() { "code" } else { "plan" },
            "source_task_id": text(task, "id"),
            "source_attempt_id": text(task, "latest_attempt_id"),
            "source_result_sha256": task["result_sha256"],
            "source_revision": int_of(task, "revision"),
            "source_review_id": local.map(|q| text(q, "review_id").to_string()),
            "candidate_commit": local.map(|q| q["candidate_commit"].clone()).unwrap_or(Value::Null),
            "gate_manifest_sha256": local.map(|q| q["gate_manifest_sha256"].clone()).unwrap_or(Value::Null),
        });
        let Some(review_id) = tx.queue_workflow_review(&row)? else {
            return Ok(());
        };
        tx.insert_action(&json!({
            "workflow_id": workflow_id.to_string(),
            "owner_id": self.config.owner,
            "project_alias": text(workflow, "project_alias"),
            "workflow_review_id": review_id.to_string(),
            "kind": "review",
            "source_key": review_id.to_string(),
        }))?;
        tx.update_workflow(
            workflow_id,
            &json!({"phase": if local.is_some() { "code_review" } else { "plan_review" }}),
        )?;
        Ok(())
    }

    /// recover(): authoritative replay filling missed callbacks
    /// using immutable source keys. Runs inside the caller's
    /// transaction (claim's, in the coordinator loop).
    pub fn recover_tx(&self, tx: &mut dyn WorkflowTx) -> Result<(), WorkError> {
        let workflows = tx.recover_workflows()?;
        for workflow in &workflows {
            let workflow_id = uuid_of(workflow, "workflow_id");
            let project = text(workflow, "project_alias");
            let all_tasks = tx.recover_tasks(workflow_id, project)?;
            let root = all_tasks
                .iter()
                .find(|task| uuid_of(task, "id") == uuid_of(workflow, "root_task_id"))
                .cloned();
            let floor = tx.revival_floor(workflow_id)?;
            let retained = tx.retained_sources(workflow_id)?;
            let unverifiable = retained.iter().any(|binding| {
                !all_tasks
                    .iter()
                    .any(|task| is_retained_source(task, std::slice::from_ref(binding)))
            });
            if unverifiable {
                self.escalate(
                    tx,
                    workflow,
                    "Incident continuation source could not be verified; reconciliation is required.",
                    None,
                )?;
                continue;
            }
            let tasks: Vec<Value> = all_tasks
                .iter()
                .filter(|task| {
                    !superseded_by_revival(task, floor.as_deref())
                        && !is_retained_source(task, &retained)
                })
                .cloned()
                .collect();
            if let Some(root) = &root {
                if ["cancelled", "cancel_requested"].contains(&text(root, "status"))
                    && floor.is_none()
                    && !is_retained_source(root, &retained)
                {
                    self.cancel_workflow(tx, workflow, "Workflow root task was cancelled.")?;
                    continue;
                }
            }
            match self.current_policy(tx, workflow) {
                Ok(_) => {}
                Err(WorkError::Rejected { .. }) => {
                    self.escalate(
                        tx,
                        workflow,
                        "Workflow delegation or role grant is no longer current.",
                        None,
                    )?;
                    continue;
                }
                Err(error) => return Err(error),
            }
            let mut broke = false;
            for task in &tasks {
                let status = text(task, "status");
                if status == "quota_blocked" {
                    if let Some(hook) = self.execution_policy.borrow().as_ref() {
                        if hook.handles_quota(workflow, task) {
                            continue;
                        }
                    }
                }
                if [
                    "quota_blocked",
                    "blocked_auth",
                    "blocked_permission",
                    "needs_reconcile",
                    "failed",
                ]
                .contains(&status)
                {
                    self.escalate(tx, workflow, &format!("Agent stopped: {status}"), None)?;
                    broke = true;
                    break;
                }
                if status == "cancelled" {
                    self.escalate(tx, workflow, "Workflow task was cancelled.", None)?;
                    broke = true;
                    break;
                }
                if status == "queued" || status == "running" {
                    if present(task, "workflow_review_id") {
                        if let Some(peer) =
                            tx.peer_review_state(uuid_of(task, "workflow_review_id"))?
                        {
                            self.phase(
                                tx,
                                workflow,
                                if text(&peer, "target_kind") == "code" {
                                    "code_review"
                                } else {
                                    "plan_review"
                                },
                            )?;
                        }
                    } else if text(task, "mode") == "plan" {
                        self.phase(
                            tx,
                            workflow,
                            if int_of(workflow, "plan_revisions") > 0 {
                                "plan_revision"
                            } else {
                                "plan"
                            },
                        )?;
                    } else if text(task, "mode") == "implement" {
                        self.phase(
                            tx,
                            workflow,
                            if present(task, "feedback_id") {
                                "repair"
                            } else {
                                "implement"
                            },
                        )?;
                    }
                }
                if status != "awaiting_review"
                    || text(task, "attempt_phase") != "stopped"
                    || bool_of(task, "reservation_active")
                    || present(task, "lease_expires_at")
                    || !present(task, "published_at")
                    || !present(task, "result_sha256")
                {
                    continue;
                }
                if !tx.reconciliation_exists(
                    project,
                    uuid_of(task, "id"),
                    uuid_of(task, "latest_attempt_id"),
                )? {
                    continue;
                }
                if present(task, "workflow_review_id") {
                    let review_id = uuid_of(task, "workflow_review_id");
                    if let Some(peer) = tx.peer_review_state(review_id)? {
                        if text(&peer, "status") == "reviewing" {
                            self.phase(
                                tx,
                                workflow,
                                if text(&peer, "target_kind") == "code" {
                                    "code_review"
                                } else {
                                    "plan_review"
                                },
                            )?;
                        }
                    }
                    tx.ensure_decide_action(
                        review_id,
                        &format!(
                            "{}:{}",
                            uuid_of(task, "latest_attempt_id"),
                            text(task, "result_sha256")
                        ),
                    )?;
                    continue;
                }
                if text(task, "mode") == "plan" {
                    self.queue_review(tx, workflow, task, None)?;
                } else if text(task, "mode") == "implement" {
                    if self.retry_events_enabled {
                        let scope = self.retry_scope(workflow)?;
                        tx.resolve_verified(
                            &scope,
                            "infrastructure",
                            &format!("native-artifact:{}", uuid_of(task, "latest_attempt_id")),
                            text(task, "result_sha256"),
                            Some(&native_deadline_phase(uuid_of(task, "id"))),
                        )?;
                    }
                    let local = tx.latest_local_review(
                        project,
                        uuid_of(task, "id"),
                        uuid_of(task, "latest_attempt_id"),
                    )?;
                    if let Some(local) = &local {
                        let local_status = text(local, "status");
                        if local_status == "awaiting_review"
                            && local["verification"]["checks_passed"] == json!(true)
                            && local["verification"]["cleanup_confirmed"] == json!(true)
                        {
                            self.queue_review(tx, workflow, task, Some(local))?;
                        } else if ["handoff", "needs_reconcile", "revise_plan"]
                            .contains(&local_status)
                        {
                            let reason = if present(local, "reason") {
                                text(local, "reason").to_string()
                            } else {
                                local_status.to_string()
                            };
                            self.escalate(tx, workflow, &reason, None)?;
                        } else if ["pending", "checking", "retry_infrastructure"]
                            .contains(&local_status)
                        {
                            self.phase(tx, workflow, "checks")?;
                        } else if local_status == "repair" {
                            self.phase(tx, workflow, "repair")?;
                        } else if local_status == "approved" {
                            if present(local, "repair_task_id") {
                                self.phase(tx, workflow, "repair")?;
                                continue;
                            }
                            let publication = tx.latest_publication(uuid_of(local, "review_id"))?;
                            match &publication {
                                Some(publication) if text(publication, "status") == "published" => {
                                    let active = tx.merge_action_active(uuid_of(
                                        publication,
                                        "publication_id",
                                    ))?;
                                    self.phase(
                                        tx,
                                        workflow,
                                        if active { "merging" } else { "hosted" },
                                    )?;
                                }
                                Some(publication) if text(publication, "status") == "failed" => {
                                    self.escalate(tx, workflow, "Trusted publication stopped; retained source and remote metadata require reconciliation.", None)?;
                                }
                                _ => {
                                    self.phase(tx, workflow, "publishing")?;
                                }
                            }
                        }
                    }
                }
            }
            if broke {
                continue;
            }
            let active = tx.workflow(workflow_id, false)?;
            let Some(active) = active else { continue };
            if !bool_of(&active, "enabled")
                || ["completed", "cancelled", "escalated"].contains(&text(&active, "phase"))
            {
                continue;
            }
            let candidates = tx.hosted_merge_candidates(workflow_id)?;
            for publication in &candidates {
                if retained
                    .iter()
                    .any(|binding| binding["id"] == publication["task_id"])
                {
                    continue;
                }
                if workflow["snapshot"]["auto_merge"] != json!(true) {
                    continue;
                }
                tx.insert_merge_action(
                    workflow_id,
                    project,
                    uuid_of(publication, "publication_id"),
                    text(publication, "commit_sha"),
                )?;
            }
        }
        Ok(())
    }

    /// claim(): run the recovery passes, then lease one action.
    pub fn claim(&self, worker_id: &str) -> Result<Option<Value>, WorkError> {
        if let Some(hook) = self.execution_policy.borrow().as_ref() {
            hook.run_once(self)?;
        }
        self.apply_retry_allowances()?;
        if let Some(hook) = self.feedback_recovery.borrow().as_ref() {
            hook.run_once()?;
        }
        if let Some(hook) = self.peer_feedback_recovery.borrow().as_ref() {
            hook.run_once()?;
        }
        self.recover_source_readiness()?;
        self.recover_preparations()?;
        self.recover_peer_verdicts()?;
        if let Some(hook) = self.superseding_review.borrow().as_ref() {
            hook.recover()?;
        }
        self.recover_native_timeouts()?;
        let mut projects = self.config.allowed_projects.clone();
        projects.sort();
        let claimed = self.tx_factory.run(false, &mut |tx| {
            for project in &projects {
                tx.project_lock(project)?;
            }
            self.recover_tx(tx)?;
            Ok(tx.claim_action(worker_id)?.unwrap_or(Value::Null))
        })?;
        Ok(if claimed.is_null() {
            None
        } else {
            Some(claimed)
        })
    }
}
