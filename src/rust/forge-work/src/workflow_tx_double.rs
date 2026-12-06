//! Reusable scripted `WorkflowTx` and `WorkflowTxFactory` offline doubles.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::pinned_recipe::PinnedRecipe;
use crate::retry_events::{RetryEvents, RetryScope};
use crate::work_actors::Actor;
use crate::work_error::WorkError;
use crate::workflow::{CoordinatorConfig, WorkflowStore, NATIVE_POLICY_DIGESTS};
use crate::workflow_policy::{
    CatalogProfile, NativePolicyMatcher, ProjectWorkflowPolicy, WorkflowCatalog,
};
use crate::workflow_transition::WorkflowTransition;
use crate::workflow_tx::{WorkflowTx, WorkflowTxFactory};

#[derive(Default)]
pub(crate) struct TxLog {
    pub actions: Vec<Value>,
    pub events: Vec<Value>,
    pub workflow_updates: Vec<Value>,
}

#[derive(Clone, Default)]
pub(crate) struct ScriptedTx {
    pub owner: String,
    pub scope: u64,
    pub workflow: Option<Value>,
    pub tasks: BTreeMap<Uuid, Value>,
    pub actions: BTreeMap<String, Value>,
    pub attempt: Option<Value>,
    pub receipt: Option<Value>,
    pub reviews: BTreeMap<Uuid, Value>,
    pub plan_decisions: BTreeMap<Uuid, Value>,
    pub feedbacks: BTreeMap<Uuid, Value>,
    pub artifacts: BTreeMap<(Uuid, Uuid), Value>,
    pub readiness_rows: Vec<Value>,
    pub plan_source_ok: bool,
    pub lineage_busy: bool,
    pub siblings: Vec<Value>,
    pub retained_sources: Vec<Value>,
    pub event_reserved_status: String,
    pub postfix_event: Option<Value>,
    pub verified_reviews: Vec<Uuid>,
    pub cancel_receipt_hit: bool,
    pub amend_available: bool,
    pub allowance_workflows: Vec<Value>,
    pub manual_allowance_tasks: Vec<Value>,
    pub recover_workflows: Vec<Value>,
    pub recover_tasks: Vec<Value>,
    pub revival_floor: Option<String>,
    pub peer_review_state: Option<Value>,
    pub reconciliation_exists: bool,
    pub latest_local_review: Option<Value>,
    pub latest_publication: Option<Value>,
    pub merge_action_active: bool,
    pub hosted_merge_candidates: Vec<Value>,
    pub queue_review_id: Option<Uuid>,
    pub review_rows_map: BTreeMap<Uuid, Value>,
    pub actions_by_id: BTreeMap<Uuid, Value>,
    pub review_identity: Option<(Uuid, Uuid)>,
    pub lease_valid: bool,
    pub owner_continuation_used: bool,
    pub claimed_action: Option<Value>,
    pub lease_state: Option<(String, Option<String>, bool)>,
    pub revival_live: bool,
    pub operator_cancelled: bool,
    pub action_prefix_count: i64,
    pub queue_count: i64,
    pub deadline_witnessed: bool,
    pub blocked_event: bool,
    pub writer_active: bool,
    pub workflow_busy: bool,
    pub sibling_failure: bool,
    pub owner_workflow_busy: bool,
    pub legacy_deadline_actions: Vec<Value>,
    pub retained_resume_receipt: Option<Value>,
    pub event_get: Option<Value>,
    pub control_receipts: BTreeMap<String, Value>,
    pub latest_review: Option<Value>,
    pub budget: Option<Value>,
    pub owner_capability: Option<Value>,
    pub native_timeout_candidates: Vec<Value>,
    pub inserted_tasks: Rc<RefCell<Vec<Value>>>,
    pub log: Rc<RefCell<TxLog>>,
}

macro_rules! unused {
    ($name:ident, $($t:ty),* => $r:ty) => {
        fn $name(&mut self, $(_: $t),*) -> $r { unimplemented!() }
    };
}

impl RetryEvents for ScriptedTx {
    fn observe_failure(
        &mut self,
        _scope: &RetryScope,
        _category: &str,
        _key: &str,
        _digest: &str,
        _prior_keys: &[String],
        _phase: &str,
        _legacy_sources: &[String],
    ) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": Uuid::from_u128(0x7001).to_string(),
            "used": 1,
            "limit": 20,
            "status": "open",
        }))
    }

    fn reserve(&mut self, event_id: Uuid, _source_key: &str) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": event_id.to_string(),
            "used": 2,
            "limit": 20,
            "status": if self.event_reserved_status.is_empty() {
                "open"
            } else {
                &self.event_reserved_status
            },
        }))
    }

    fn resolve_verified(
        &mut self,
        _scope: &RetryScope,
        _category: &str,
        _source: &str,
        _digest: &str,
        _kind: Option<&str>,
    ) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": self
                .postfix_event
                .as_ref()
                .map(|e| e["event_id"].as_str().unwrap_or_default().to_string())
                .unwrap_or_else(|| Uuid::from_u128(0x8801).to_string()),
            "used": 20,
            "status": "resolved",
        }))
    }

    fn resolve_open_scope(&mut self, _scope: &RetryScope) -> Result<i64, WorkError> {
        Ok(0)
    }
    unused!(adopt_legacy, Uuid, i64, &str, &str => Result<Value, WorkError>);
    fn bind_review(
        &mut self,
        _review_id: Uuid,
        _event_id: Uuid,
        _source_key: &str,
    ) -> Result<(), WorkError> {
        Ok(())
    }
    fn get(&mut self, event_id: Uuid) -> Result<Value, WorkError> {
        Ok(self.event_get.clone().unwrap_or_else(|| {
            json!({
                "event_id": event_id.to_string(),
                "used": 1,
                "limit": 20,
                "status": "open",
            })
        }))
    }
    unused!(project, &RetryScope => Result<Option<Value>, WorkError>);
}

impl WorkflowTx for ScriptedTx {
    fn scope_id(&self) -> u64 {
        self.scope
    }
    fn owner(&self) -> &str {
        &self.owner
    }
    fn action_lease_state(
        &mut self,
        _action_id: Uuid,
    ) -> Result<Option<(String, Option<String>, bool)>, WorkError> {
        Ok(self.lease_state.clone())
    }
    fn workflow_state(&mut self, _workflow_id: Uuid) -> Result<Option<(bool, String)>, WorkError> {
        Ok(self.workflow.as_ref().map(|wf| {
            (
                wf["enabled"].as_bool().unwrap_or(true),
                wf["phase"].as_str().unwrap_or("plan").to_string(),
            )
        }))
    }
    fn project_lock(&mut self, _project: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn savepoint(&mut self, _name: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn rollback_to_savepoint(&mut self, _name: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn release_savepoint(&mut self, _name: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn notify_jobs(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn insert_event(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        kind: &str,
        payload: Value,
        _actor: &Actor,
        _cause: Option<&str>,
        _cause_detail: Option<&str>,
        _first: bool,
    ) -> Result<(), WorkError> {
        self.log
            .borrow_mut()
            .events
            .push(json!({"kind": kind, "payload": payload}));
        Ok(())
    }
    fn workflow(&mut self, _id: Uuid, _for_update: bool) -> Result<Option<Value>, WorkError> {
        Ok(self.workflow.clone())
    }
    fn task(&mut self, task_id: Uuid, _for_update: bool) -> Result<Option<Value>, WorkError> {
        Ok(self.tasks.get(&task_id).cloned())
    }
    fn task_in_project(
        &mut self,
        _project: &str,
        task_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.tasks.get(&task_id).cloned())
    }
    fn tasks_of_workflow(&mut self, _workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(self.siblings.clone())
    }
    unused!(lock_workflow_tasks, Uuid => Result<(), WorkError>);
    fn workflow_review(&mut self, id: Uuid, _for_update: bool) -> Result<Option<Value>, WorkError> {
        Ok(self.review_rows_map.get(&id).cloned())
    }
    fn action(&mut self, id: Uuid, _for_update: bool) -> Result<Option<Value>, WorkError> {
        Ok(self.actions_by_id.get(&id).cloned())
    }
    fn action_by_source(
        &mut self,
        _workflow_id: Uuid,
        _kind: &str,
        source_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.actions.get(source_key).cloned())
    }
    unused!(actions_by_source_prefix, Uuid, Option<&str>, &str => Result<Vec<Value>, WorkError>);
    fn count_actions_by_source_prefix(
        &mut self,
        _workflow_id: Uuid,
        _kind: Option<&str>,
        _prefix: &str,
    ) -> Result<i64, WorkError> {
        Ok(self.action_prefix_count)
    }
    fn attempt(&mut self, _task_id: Uuid, _attempt_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.attempt.clone())
    }
    unused!(attempts_of_task, Uuid => Result<Vec<Value>, WorkError>);
    fn receipt_by_id(
        &mut self,
        _task_id: Uuid,
        _receipt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.receipt.clone())
    }
    unused!(receipt_for_attempt, Uuid, Uuid, i64 => Result<Option<Value>, WorkError>);
    fn review_row(&mut self, review_id: Uuid, _lock: bool) -> Result<Option<Value>, WorkError> {
        Ok(self.reviews.get(&review_id).cloned())
    }
    fn latest_local_review(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        _attempt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.latest_local_review.clone())
    }
    fn plan_decision(&mut self, decision_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.plan_decisions.get(&decision_id).cloned())
    }
    fn budget(&mut self, _project: &str, _task_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.budget.clone())
    }
    fn readiness(&mut self, _policy_digests: Option<&[String]>) -> Result<Vec<Value>, WorkError> {
        Ok(self.readiness_rows.clone())
    }
    fn role_granted(
        &mut self,
        _workflow_id: Uuid,
        _profile: &str,
        _mode: &str,
    ) -> Result<bool, WorkError> {
        Ok(true)
    }
    fn policy_drifted(
        &mut self,
        _workflow_id: Uuid,
        _current_snapshot: &Value,
    ) -> Result<Option<bool>, WorkError> {
        Ok(Some(false))
    }
    fn artifact(&mut self, task_id: Uuid, attempt_id: Uuid) -> Result<Value, WorkError> {
        self.artifacts
            .get(&(task_id, attempt_id))
            .cloned()
            .ok_or_else(|| WorkError::not_found("artifact"))
    }
    fn owner_continuation_used(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.owner_continuation_used)
    }
    fn revival_floor(&mut self, _workflow_id: Uuid) -> Result<Option<String>, WorkError> {
        Ok(self.revival_floor.clone())
    }
    fn retained_sources(&mut self, _workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(self.retained_sources.clone())
    }
    fn queue_count(&mut self, _project: &str) -> Result<i64, WorkError> {
        Ok(self.queue_count)
    }
    unused!(max_review_no, &str, Uuid => Result<Option<i64>, WorkError>);
    fn review_identity(&mut self, _review_id: Uuid) -> Result<Option<(Uuid, Uuid)>, WorkError> {
        Ok(self.review_identity)
    }
    fn lock_task(&mut self, _task_id: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn lease_valid(&mut self, _action_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.lease_valid)
    }
    fn revival_live(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.revival_live)
    }
    fn operator_cancelled(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.operator_cancelled)
    }
    fn insert_task(&mut self, row: &Value) -> Result<(), WorkError> {
        self.inserted_tasks.borrow_mut().push(row.clone());
        Ok(())
    }
    fn queue_workflow_review(&mut self, _row: &Value) -> Result<Option<Uuid>, WorkError> {
        Ok(self.queue_review_id)
    }
    fn insert_action(&mut self, row: &Value) -> Result<Uuid, WorkError> {
        self.log.borrow_mut().actions.push(row.clone());
        Ok(Uuid::from_u128(0x9001))
    }
    unused!(insert_action_if_absent, &Value => Result<(), WorkError>);
    fn update_workflow(&mut self, _workflow_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.log.borrow_mut().workflow_updates.push(set.clone());
        Ok(1)
    }
    fn update_task(&mut self, _task_id: Uuid, _set: &Value) -> Result<u64, WorkError> {
        Ok(1)
    }
    fn update_workflow_review(&mut self, _review_id: Uuid, _set: &Value) -> Result<u64, WorkError> {
        Ok(1)
    }
    fn update_action(&mut self, _action_id: Uuid, _set: &Value) -> Result<u64, WorkError> {
        Ok(1)
    }
    fn update_review_row(&mut self, _review_id: Uuid, _set: &Value) -> Result<u64, WorkError> {
        Ok(1)
    }
    fn set_workflow_phase(
        &mut self,
        _workflow_id: Uuid,
        phase: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        let wf_id = self
            .workflow
            .as_ref()
            .and_then(|w| w["workflow_id"].as_str())
            .and_then(|s| Uuid::parse_str(s).ok());
        self.log
            .borrow_mut()
            .workflow_updates
            .push(json!({"phase": phase}));
        Ok(wf_id)
    }
    fn cancel_workflow_tasks(&mut self, _workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn escalate_workflow_tasks(&mut self, _workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn cancel_pending_actions(&mut self, _workflow_id: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn handoff_pending_actions(&mut self, _workflow_id: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn claim_action(&mut self, _worker_id: &str) -> Result<Option<Value>, WorkError> {
        Ok(self.claimed_action.clone())
    }
    fn recover_workflows(&mut self) -> Result<Vec<Value>, WorkError> {
        Ok(self.recover_workflows.clone())
    }
    fn recover_tasks(
        &mut self,
        _workflow_id: Uuid,
        _project: &str,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.recover_tasks.clone())
    }
    fn peer_review_state(&mut self, _review_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.peer_review_state.clone())
    }
    fn reconciliation_exists(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        _attempt_id: Uuid,
    ) -> Result<bool, WorkError> {
        Ok(self.reconciliation_exists)
    }
    fn latest_publication(&mut self, _review_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.latest_publication.clone())
    }
    fn merge_action_active(&mut self, _publication_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.merge_action_active)
    }
    fn ensure_decide_action(&mut self, _review_id: Uuid, _key: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn hosted_merge_candidates(&mut self, _workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(self.hosted_merge_candidates.clone())
    }
    fn insert_merge_action(
        &mut self,
        workflow_id: Uuid,
        project: &str,
        publication_id: Uuid,
        commit_sha: &str,
    ) -> Result<(), WorkError> {
        self.log.borrow_mut().actions.push(json!({
            "kind": "merge",
            "workflow_id": workflow_id.to_string(),
            "project_alias": project,
            "publication_id": publication_id.to_string(),
            "commit_sha": commit_sha,
        }));
        Ok(())
    }
    fn workflow_busy(
        &mut self,
        _workflow_id: Uuid,
        _check: crate::workflow_tx::BusyCheck,
    ) -> Result<bool, WorkError> {
        Ok(self.workflow_busy)
    }
    fn writer_active(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.writer_active)
    }
    fn amend_policy_available(&mut self) -> Result<bool, WorkError> {
        Ok(self.amend_available)
    }
    fn allowance_workflows(
        &mut self,
        _position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.allowance_workflows.clone())
    }
    fn allowance_manual_tasks(
        &mut self,
        _repair_policy: &Value,
        _position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.manual_allowance_tasks.clone())
    }
    fn amend_retry_allowance(
        &mut self,
        _project: &str,
        _id: Uuid,
        _repair_policy: &Value,
    ) -> Result<(), WorkError> {
        Ok(())
    }
    fn control_receipt(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        key: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.control_receipts.get(key).cloned())
    }
    fn deadline_witnessed(
        &mut self,
        _task_id: Uuid,
        _attempt_id: Uuid,
        _deadline_at: &str,
    ) -> Result<bool, WorkError> {
        Ok(self.deadline_witnessed)
    }
    fn blocked_event(&mut self, _task_id: Uuid, _started_at: &str) -> Result<bool, WorkError> {
        Ok(self.blocked_event)
    }
    fn sibling_failure(&mut self, _workflow_id: Uuid, _task_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.sibling_failure)
    }
    fn legacy_deadline_actions(
        &mut self,
        _workflow_id: Uuid,
        _project: &str,
        _task_id: Uuid,
        _started_at: &str,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.legacy_deadline_actions.clone())
    }
    fn retained_resume_receipt(
        &mut self,
        _task_id: Uuid,
        _receipt_id: Uuid,
        _key: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.retained_resume_receipt.clone())
    }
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
    fn feedback_packet(
        &mut self,
        feedback_id: Uuid,
        _project: &str,
        _task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.feedbacks.get(&feedback_id).cloned())
    }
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
    fn owner_workflow_busy(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.owner_workflow_busy)
    }
    fn deadline_retry_count(&mut self, _workflow_id: Uuid) -> Result<i64, WorkError> {
        Ok(0)
    }
    fn verification_retries_sum(
        &mut self,
        _workflow_id: Uuid,
        _review_id: Uuid,
    ) -> Result<i64, WorkError> {
        Ok(0)
    }
    unused!(receipt_review_actions, &str, Uuid, &str, &[String] => Result<Vec<Value>, WorkError>);
    fn latest_review(
        &mut self,
        _project: &str,
        _task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.latest_review.clone())
    }
    unused!(peer_for_source_review, Uuid, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(decided_action_for_review, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(critic_attempt_binding, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
    fn owner_capability(&mut self) -> Result<Option<Value>, WorkError> {
        Ok(self.owner_capability.clone())
    }
    fn insert_control_receipt(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        _action: &str,
        _key: &str,
        _digest: &str,
        _base_rev: i64,
        _result_rev: i64,
        _receipt: &Value,
    ) -> Result<(), WorkError> {
        Ok(())
    }
    unused!(owner_queue_task, &str, Uuid, &str, Uuid, &str, &str => Result<Option<i64>, WorkError>);
    unused!(make_feedback, Uuid, Uuid, &str, &Value => Result<Option<Uuid>, WorkError>);
    fn feedback_by_id(&mut self, feedback_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.feedbacks.get(&feedback_id).cloned())
    }
    fn clear_pending_review(&mut self, _new_id: Uuid, _old_id: Uuid) -> Result<u64, WorkError> {
        Ok(1)
    }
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
    fn transition(&mut self, operation: WorkflowTransition<'_>) -> Result<Value, WorkError> {
        let task_id = match operation {
            WorkflowTransition::ResumePlanLineage {
                request,
                authority,
                recipe,
            } => {
                let task = self.tasks.get(&request.task_id).expect("task");
                authority.validate(task, "plan_lineage_fix")?;
                assert_eq!(recipe.digest, request.recipe_digest);
                request.task_id
            }
            WorkflowTransition::Plan {
                request, recipe, ..
            } => {
                assert_eq!(recipe.digest, request.recipe_digest);
                request.task_id
            }
            WorkflowTransition::Review {
                request, recipe, ..
            } => {
                assert_eq!(
                    Some(recipe.digest.as_str()),
                    request.recipe_digest.as_deref()
                );
                request.task_id
            }
            WorkflowTransition::ResumeNativeRetry { request, .. } => request.task_id,
            WorkflowTransition::ReviewPreparation { request, .. } => {
                return Ok(json!({
                    "project_alias": request.project_alias,
                    "task_id": request.task_id.to_string(),
                    "review_id": Uuid::from_u128(0x9999).to_string(),
                    "base_revision": request.expected_revision,
                    "revision": request.expected_revision + 1,
                    "status": "queued",
                }));
            }
            _ => panic!("unexpected scripted transition"),
        };
        Ok(json!({
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "base_revision": 2,
            "revision": 3,
            "status": "queued",
            "recipe_digest": "b".repeat(64),
        }))
    }
    fn plan_source_present(&mut self) -> Result<bool, WorkError> {
        Ok(self.plan_source_ok)
    }
    fn plan_lineage_busy(
        &mut self,
        _workflow_id: Uuid,
        _task_id: Uuid,
        _attempt_id: Uuid,
    ) -> Result<bool, WorkError> {
        Ok(self.lineage_busy)
    }
    fn cancel_receipt_exists(
        &mut self,
        _project: &str,
        _task_ids: &[Uuid],
    ) -> Result<bool, WorkError> {
        Ok(self.cancel_receipt_hit)
    }
    fn verified_local_reviews(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
    ) -> Result<Vec<Uuid>, WorkError> {
        Ok(self.verified_reviews.clone())
    }
    fn postfix_event_state(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
        _event_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.postfix_event.clone())
    }
}

pub(crate) struct ScriptedTxFactory(pub ScriptedTx);

impl WorkflowTxFactory for ScriptedTxFactory {
    fn run(
        &self,
        _read_only: bool,
        body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let mut tx = self.0.clone();
        body(&mut tx)
    }
    fn native_timeout_candidates(&self, _: bool, _: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(self.0.native_timeout_candidates.clone())
    }
    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn handoff_candidates(
        &self,
        _: &[String],
        _: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn handoff_available(&self) -> Result<bool, WorkError> {
        Ok(false)
    }
    fn superseding_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn feedback_recovery_candidates(&self, _: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
}

pub(crate) struct SampleCatalog {
    pub author: String,
    pub reviewer: String,
}

pub(crate) fn build_recipe(mode: &str) -> PinnedRecipe {
    let val = json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": "forge-coding-v10",
        "mode": mode,
        "policy_digest": NATIVE_POLICY_DIGESTS[0],
    });
    let dig = sha256_hex(canonical_json(&val).as_bytes());
    PinnedRecipe::parse(&val, &dig, &|_, _, _| true).unwrap()
}

impl WorkflowCatalog for SampleCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        if alias == self.author || alias == self.reviewer {
            Some(CatalogProfile {
                execution_enabled: true,
                backend: "codex".into(),
                model: "gpt-5".into(),
                backup_models: vec![],
                quota_handoff_profile: None,
            })
        } else {
            None
        }
    }
    fn resolve(
        &self,
        _alias: &str,
        mode: &str,
        _native: &NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        Some(build_recipe(mode))
    }
    fn resolve_backup(
        &self,
        _alias: &str,
        mode: &str,
        _model: &str,
        _native: &NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        Some(build_recipe(mode))
    }
}

pub(crate) fn repair_policy_json() -> Value {
    json!({
        "max_rounds": 20,
        "max_stagnant_rounds": 20,
        "max_infrastructure_retries": 20,
    })
}

pub(crate) fn build_store(
    tx: ScriptedTx,
    author: &str,
    reviewer: &str,
    retry_events: bool,
) -> WorkflowStore {
    let policy = ProjectWorkflowPolicy::new(author, reviewer, 20, false).unwrap();
    let cfg = CoordinatorConfig {
        owner: "forge-owner".into(),
        allowed_projects: vec!["homelab".into()],
        allowed_modes: vec!["plan".into(), "review".into(), "implement".into()],
        max_pending: 8,
        profiles: vec![
            (
                author.into(),
                CatalogProfile {
                    execution_enabled: true,
                    backend: "codex".into(),
                    model: "gpt-5".into(),
                    backup_models: vec![],
                    quota_handoff_profile: None,
                },
            ),
            (
                reviewer.into(),
                CatalogProfile {
                    execution_enabled: true,
                    backend: "codex".into(),
                    model: "gpt-5".into(),
                    backup_models: vec![],
                    quota_handoff_profile: None,
                },
            ),
        ],
        project_workflows: vec![("homelab".into(), policy)],
        repair_policy: repair_policy_json(),
        workflow_policy_compatibility: "forge-autonomy-v1".into(),
    };
    let n = Box::new(|_: Option<&str>, _: Option<&str>, _: Option<&str>| true);
    WorkflowStore::new(
        cfg,
        Box::new(SampleCatalog {
            author: author.into(),
            reviewer: reviewer.into(),
        }),
        Box::new(ScriptedTxFactory(tx)),
        n,
        retry_events,
    )
}
