use std::cell::RefCell;

use serde_json::{json, Value};

use crate::retry_events::RetryScope;
use crate::retry_policy::{budget_compatible_snapshot, effective_limit};
use crate::work_error::WorkError;
use crate::work_events::escalation_cause;
use crate::workflow_continuation::is_retained_source;
use crate::workflow_policy::{ProjectWorkflowPolicy, WorkflowCatalog, WorkflowPolicyProvider};
use crate::workflow_tx::{WorkflowTx, WorkflowTxFactory};

use super::*;

impl WorkflowStore {
    pub fn new(
        config: CoordinatorConfig,
        catalog: Box<dyn WorkflowCatalog>,
        tx_factory: Box<dyn WorkflowTxFactory>,
        decisions: Box<dyn WorkflowDecisionPort>,
        native_policy_matches: crate::workflow_policy::SharedNativePolicyMatcher,
        retry_events_enabled: bool,
    ) -> WorkflowStore {
        WorkflowStore {
            config,
            catalog,
            tx_factory,
            _legacy_decisions: decisions,
            native_policy_matches,
            retry_events_enabled,
            execution_policy: RefCell::new(None),
            feedback_recovery: RefCell::new(None),
            peer_feedback_recovery: RefCell::new(None),
            superseding_review: RefCell::new(None),
            reviewer_correction: RefCell::new(None),
            retry_allowance_position: RefCell::new(None),
            manual_allowance_position: RefCell::new(None),
        }
    }

    pub fn set_execution_policy(&self, hook: Box<dyn ExecutionPolicyHook>) {
        *self.execution_policy.borrow_mut() = Some(hook);
    }

    pub fn set_feedback_recovery(&self, hook: Box<dyn RunOnceHook>) {
        *self.feedback_recovery.borrow_mut() = Some(hook);
    }

    pub fn set_peer_feedback_recovery(&self, hook: Box<dyn RunOnceHook>) {
        *self.peer_feedback_recovery.borrow_mut() = Some(hook);
    }

    pub fn set_superseding_review(&self, hook: Box<dyn SupersedingHook>) {
        *self.superseding_review.borrow_mut() = Some(hook);
    }

    pub fn set_reviewer_correction(&self, hook: Box<dyn ReviewerCorrectionHook>) {
        *self.reviewer_correction.borrow_mut() = Some(hook);
    }

    pub fn owner(&self) -> &str {
        &self.config.owner
    }

    pub(crate) fn config(&self) -> &CoordinatorConfig {
        &self.config
    }

    pub(crate) fn catalog(&self) -> &dyn WorkflowCatalog {
        &*self.catalog
    }

    pub(crate) fn tx_factory(&self) -> &dyn WorkflowTxFactory {
        self.tx_factory.as_ref()
    }

    pub(crate) fn retry_events_enabled(&self) -> bool {
        self.retry_events_enabled
    }

    pub(crate) fn superseding_present(&self) -> bool {
        self.superseding_review.borrow().is_some()
    }

    /// WorkStore._require_project.
    pub(crate) fn require_project(&self, project: &str) -> Result<(), WorkError> {
        if self.config.allowed_projects.iter().any(|p| p == project) {
            Ok(())
        } else {
            Err(denied())
        }
    }

    /// _repair_limit: the configured repair-policy value (the
    /// caller has already run current_policy, as Python does).
    pub(crate) fn repair_limit(&self, key: &str) -> i64 {
        self.config.repair_policy[key].as_i64().unwrap_or(0)
    }

    pub(crate) fn native(&self) -> &crate::workflow_policy::NativePolicyMatcher<'_> {
        &*self.native_policy_matches
    }

    /// _snapshot: select future execution only.
    pub(crate) fn snapshot_of(&self, workflow: &Value) -> Result<Value, WorkError> {
        if let Some(hook) = self.execution_policy.borrow().as_ref() {
            return hook.effective(workflow);
        }
        Ok(workflow["snapshot"].clone())
    }

    /// _current_policy: the configured policy, gated on the
    /// mode grant, the M44 drift fence, and compatibility.
    pub(crate) fn current_policy(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
    ) -> Result<ProjectWorkflowPolicy, WorkError> {
        let policy = self
            .config
            .project_workflow(text(workflow, "project_alias"))
            .ok_or_else(denied)?;
        // Validate a configured assignment against its own frozen author roles,
        // without comparing an AGY assignment to the Grok default policy.
        let policy = policy
            .for_author(text(&workflow["snapshot"], "author_profile"))
            .unwrap_or_else(|| policy.clone());
        let current = policy.snapshot(
            self.catalog.as_ref(),
            &self.config.repair_policy,
            self.native(),
        )?;
        let drifted = match tx.policy_drifted(uuid_of(workflow, "workflow_id"), &current)? {
            Some(drifted) => drifted,
            None => current["policy_digest"] != workflow["policy_digest"],
        };
        if !["plan", "review", "implement"]
            .iter()
            .all(|mode| self.config.allowed_modes.iter().any(|m| m == mode))
        {
            return Err(denied());
        }
        let effective = self.snapshot_of(workflow)?;
        if drifted
            && !budget_compatible_snapshot(&workflow["snapshot"], &current)
            && self
                .compatibility_select(workflow, &current, &effective)?
                .is_none()
        {
            return Err(denied());
        }
        Ok(policy.clone())
    }

    pub(super) fn compatibility_select(
        &self,
        workflow: &Value,
        current: &Value,
        effective: &Value,
    ) -> Result<Option<Value>, WorkError> {
        let provider = WorkflowPolicyProvider::new(
            &self.config.workflow_policy_compatibility,
            self.catalog.as_ref(),
            self.native(),
        )
        .map_err(WorkError::store)?;
        Ok(provider.select(&workflow["snapshot"], current, effective))
    }

    /// _allowance_snapshot.
    pub(super) fn allowance_snapshot(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        policy: &ProjectWorkflowPolicy,
    ) -> Result<Value, WorkError> {
        let _ = tx;
        let current = policy.snapshot(
            self.catalog.as_ref(),
            &self.config.repair_policy,
            self.native(),
        )?;
        if budget_compatible_snapshot(&workflow["snapshot"], &current) {
            return Ok(current);
        }
        let effective = self.snapshot_of(workflow)?;
        self.compatibility_select(workflow, &current, &effective)?
            .ok_or_else(denied)
    }

    /// _retry_limit.
    pub(crate) fn retry_limit(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        key: &str,
    ) -> Result<i64, WorkError> {
        let policy = self.current_policy(tx, workflow)?;
        let allowance = self.allowance_snapshot(tx, workflow, &policy)?;
        effective_limit(&workflow["snapshot"], key, Some(&allowance)).map_err(WorkError::store)
    }

    /// _grant.
    pub(crate) fn grant(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        profile: &str,
        mode: &str,
    ) -> Result<(), WorkError> {
        self.current_policy(tx, workflow)?;
        if self.config.profile(profile).is_none() {
            return Err(denied());
        }
        if !tx.role_granted(uuid_of(workflow, "workflow_id"), profile, mode)? {
            return Err(denied());
        }
        Ok(())
    }

    pub(crate) fn retry_scope(&self, workflow: &Value) -> Result<RetryScope, WorkError> {
        RetryScope::new(
            &self.config.owner,
            text(workflow, "project_alias"),
            "native_workflow",
            uuid_of(workflow, "workflow_id"),
        )
        .map_err(WorkError::store)
    }

    /// _phase: the guarded phase update plus its checkpoint
    /// event when the phase actually changed.
    pub(super) fn phase(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        phase: &str,
    ) -> Result<(), WorkError> {
        if let Some(root_task_id) =
            tx.set_workflow_phase(uuid_of(workflow, "workflow_id"), phase)?
        {
            tx.insert_event(
                text(workflow, "project_alias"),
                root_task_id,
                "checkpoint",
                json!({
                    "workflow_id": text(workflow, "workflow_id"),
                    "phase": phase,
                    "summary": format!("Workflow entered {}.", phase.replace('_', " ")),
                }),
                &coordinator_actor(),
                None,
                None,
                false,
            )?;
        }
        Ok(())
    }

    /// _cancel_workflow.
    pub(super) fn cancel_workflow(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        reason: &str,
    ) -> Result<(), WorkError> {
        let reason = truncate_chars(reason, 2048);
        let workflow_id = uuid_of(workflow, "workflow_id");
        tx.update_workflow(
            workflow_id,
            &json!({"phase": "cancelled", "enabled": false}),
        )?;
        let affected = tx.cancel_workflow_tasks(workflow_id)?;
        tx.cancel_pending_actions(workflow_id)?;
        for task in &affected {
            let kind = if text(task, "status") == "running" {
                "cancel_requested"
            } else {
                "cancelled"
            };
            tx.insert_event(
                text(task, "project_alias"),
                uuid_of(task, "id"),
                kind,
                json!({
                    "base_revision": int_of(task, "revision"),
                    "revision": int_of(task, "revision") + 1,
                    "workflow_id": text(workflow, "workflow_id"),
                }),
                &coordinator_actor(),
                Some("workflow_cancelled"),
                Some(&reason),
                false,
            )?;
        }
        tx.insert_event(
            text(workflow, "project_alias"),
            uuid_of(workflow, "root_task_id"),
            "checkpoint",
            json!({
                "workflow_id": text(workflow, "workflow_id"),
                "phase": "cancelled",
                "summary": reason,
            }),
            &coordinator_actor(),
            None,
            None,
            false,
        )?;
        if self.retry_events_enabled {
            tx.resolve_open_scope(&self.retry_scope(workflow)?)?;
        }
        Ok(())
    }

    /// _escalate.
    pub(crate) fn escalate(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        reason: &str,
        cause: Option<&str>,
    ) -> Result<(), WorkError> {
        let code = escalation_cause(reason, cause).map_err(WorkError::store)?;
        let reason = truncate_chars(reason, 2048);
        let workflow_id = uuid_of(workflow, "workflow_id");
        let project = text(workflow, "project_alias");
        let root = tx.task_in_project(project, uuid_of(workflow, "root_task_id"), true)?;
        let current = tx.workflow(workflow_id, true)?;
        let current_phase = current
            .as_ref()
            .map(|row| text(row, "phase").to_string())
            .unwrap_or_else(|| text(workflow, "phase").to_string());
        if current_phase == "completed" || current_phase == "cancelled" {
            if self.retry_events_enabled {
                tx.resolve_open_scope(&self.retry_scope(workflow)?)?;
            }
            return Ok(());
        }
        if current_phase != "escalated" {
            if let Some(root) = &root {
                if ["cancelled", "cancel_requested"].contains(&text(root, "status"))
                    && tx.revival_floor(workflow_id)?.is_none()
                    && !is_retained_source(root, &tx.retained_sources(workflow_id)?)
                {
                    return self.cancel_workflow(tx, workflow, &reason);
                }
            }
        }
        tx.update_workflow(
            workflow_id,
            &json!({
                "enabled": false,
                "phase": "escalated",
                "escalation_reason": reason,
            }),
        )?;
        let affected = tx.escalate_workflow_tasks(workflow_id)?;
        tx.handoff_pending_actions(workflow_id)?;
        for task in &affected {
            let kind = if text(task, "status") == "queued" {
                "cancelled"
            } else {
                "cancel_requested"
            };
            tx.insert_event(
                text(task, "project_alias"),
                uuid_of(task, "id"),
                kind,
                json!({
                    "base_revision": int_of(task, "revision"),
                    "revision": int_of(task, "revision") + 1,
                    "workflow_id": text(workflow, "workflow_id"),
                    "escalation_cause": code,
                }),
                &coordinator_actor(),
                Some("workflow_cancelled"),
                Some(&reason),
                false,
            )?;
        }
        tx.insert_event(
            project,
            uuid_of(workflow, "root_task_id"),
            "checkpoint",
            json!({
                "workflow_id": text(workflow, "workflow_id"),
                "phase": "escalated",
                "summary": reason,
                "escalation_cause": code,
            }),
            &coordinator_actor(),
            None,
            None,
            false,
        )?;
        if self.retry_events_enabled {
            tx.resolve_open_scope(&self.retry_scope(workflow)?)?;
        }
        Ok(())
    }
}
