use serde_json::Value;
use uuid::Uuid;

use forge_work::work_actors::Actor;
use forge_work::work_error::WorkError;
use forge_work::workflow_tx::{BusyCheck, WorkflowTx};

use super::WorkflowTxImpl;

type R<T> = Result<T, WorkError>;
type OptVal = Option<Value>;

impl WorkflowTx for WorkflowTxImpl<'_, '_, '_, '_> {
    fn transition(
        &mut self,
        operation: forge_work::workflow_transition::WorkflowTransition<'_>,
    ) -> R<Value> {
        self.tx_core_transition(operation)
    }

    fn scope_id(&self) -> u64 {
        self.tx_core_scope_id()
    }

    fn owner(&self) -> &str {
        self.tx_core_owner()
    }

    fn project_lock(&mut self, project: &str) -> R<()> {
        self.tx_core_project_lock(project)
    }

    fn savepoint(&mut self, name: &str) -> R<()> {
        self.tx_core_savepoint(name)
    }

    fn rollback_to_savepoint(&mut self, name: &str) -> R<()> {
        self.tx_core_rollback_to_savepoint(name)
    }

    fn release_savepoint(&mut self, name: &str) -> R<()> {
        self.tx_core_release_savepoint(name)
    }

    fn notify_jobs(&mut self) -> R<()> {
        self.tx_core_notify_jobs()
    }

    fn insert_event(
        &mut self,
        project: &str,
        task_id: Uuid,
        kind: &str,
        payload: Value,
        actor: &Actor,
        cause: Option<&str>,
        cause_detail: Option<&str>,
        first: bool,
    ) -> R<()> {
        self.tx_core_insert_event(super::tx_core::InsertEventParams {
            project,
            task_id,
            kind,
            payload,
            actor,
            cause,
            cause_detail,
            first,
        })
    }

    fn workflow(&mut self, workflow_id: Uuid, for_update: bool) -> R<OptVal> {
        self.tx_core_workflow(workflow_id, for_update)
    }

    fn task(&mut self, task_id: Uuid, for_update: bool) -> R<OptVal> {
        self.tx_core_task(task_id, for_update)
    }

    fn task_in_project(&mut self, project: &str, task_id: Uuid, for_update: bool) -> R<OptVal> {
        self.tx_core_task_in_project(project, task_id, for_update)
    }

    fn tasks_of_workflow(&mut self, workflow_id: Uuid) -> R<Vec<Value>> {
        self.tx_core_tasks_of_workflow(workflow_id)
    }

    fn lock_workflow_tasks(&mut self, workflow_id: Uuid) -> R<()> {
        self.tx_core_lock_workflow_tasks(workflow_id)
    }

    fn workflow_review(&mut self, workflow_review_id: Uuid, for_update: bool) -> R<OptVal> {
        self.tx_core_workflow_review(workflow_review_id, for_update)
    }

    fn action(&mut self, action_id: Uuid, for_update: bool) -> R<OptVal> {
        self.tx_core_action(action_id, for_update)
    }

    fn action_by_source(&mut self, workflow_id: Uuid, kind: &str, source_key: &str) -> R<OptVal> {
        self.tx_core_action_by_source(workflow_id, kind, source_key)
    }

    fn actions_by_source_prefix(
        &mut self,
        workflow_id: Uuid,
        kind: Option<&str>,
        prefix: &str,
    ) -> R<Vec<Value>> {
        self.tx_core_actions_by_source_prefix(workflow_id, kind, prefix)
    }

    fn count_actions_by_source_prefix(
        &mut self,
        workflow_id: Uuid,
        kind: Option<&str>,
        prefix: &str,
    ) -> R<i64> {
        self.tx_core_count_actions_by_source_prefix(workflow_id, kind, prefix)
    }

    fn attempt(&mut self, task_id: Uuid, attempt_id: Uuid) -> R<OptVal> {
        self.tx_core_attempt(task_id, attempt_id)
    }

    fn attempts_of_task(&mut self, task_id: Uuid) -> R<Vec<Value>> {
        self.tx_core_attempts_of_task(task_id)
    }

    fn receipt_by_id(&mut self, task_id: Uuid, receipt_id: Uuid) -> R<OptVal> {
        self.tx_core_receipt_by_id(task_id, receipt_id)
    }

    fn receipt_for_attempt(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
    ) -> R<OptVal> {
        self.tx_core_receipt_for_attempt(task_id, attempt_id, task_revision)
    }

    fn review_row(&mut self, review_id: Uuid, for_update: bool) -> R<OptVal> {
        self.tx_core_review_row(review_id, for_update)
    }

    fn latest_local_review(&mut self, project: &str, task_id: Uuid, attempt_id: Uuid) -> R<OptVal> {
        self.tx_core_latest_local_review(project, task_id, attempt_id)
    }

    fn plan_decision(&mut self, decision_id: Uuid) -> R<OptVal> {
        self.tx_core_plan_decision(decision_id)
    }

    fn budget(&mut self, project: &str, root_task_id: Uuid) -> R<OptVal> {
        self.tx_core_budget(project, root_task_id)
    }

    fn readiness(&mut self, policy_digests: Option<&[String]>) -> R<Vec<Value>> {
        self.tx_core_readiness(policy_digests)
    }

    fn role_granted(&mut self, workflow_id: Uuid, profile: &str, mode: &str) -> R<bool> {
        self.tx_core_role_granted(workflow_id, profile, mode)
    }

    fn policy_drifted(
        &mut self,
        workflow_id: Uuid,
        current_snapshot: &Value,
    ) -> Result<Option<bool>, WorkError> {
        self.tx_core_policy_drifted(workflow_id, current_snapshot)
    }

    fn artifact(&mut self, task_id: Uuid, attempt_id: Uuid) -> R<Value> {
        self.tx_core_artifact(task_id, attempt_id)
    }

    fn owner_continuation_used(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_core_owner_continuation_used(workflow_id)
    }

    fn revival_floor(&mut self, workflow_id: Uuid) -> Result<Option<String>, WorkError> {
        self.tx_core_revival_floor(workflow_id)
    }

    fn retained_sources(&mut self, workflow_id: Uuid) -> R<Vec<Value>> {
        self.tx_core_retained_sources(workflow_id)
    }

    fn queue_count(&mut self, project: &str) -> R<i64> {
        self.tx_core_queue_count(project)
    }

    fn max_review_no(&mut self, project: &str, task_id: Uuid) -> Result<Option<i64>, WorkError> {
        self.tx_core_max_review_no(project, task_id)
    }

    // -- process / authority / revival probes ----------------------

    fn review_identity(
        &mut self,
        workflow_review_id: Uuid,
    ) -> Result<Option<(Uuid, Uuid)>, WorkError> {
        self.tx_core_review_identity(workflow_review_id)
    }

    fn lock_task(&mut self, task_id: Uuid) -> R<()> {
        self.tx_core_lock_task(task_id)
    }

    fn lease_valid(&mut self, action_id: Uuid) -> R<bool> {
        self.tx_core_lease_valid(action_id)
    }

    fn action_lease_state(
        &mut self,
        action_id: Uuid,
    ) -> Result<Option<(String, Option<String>, bool)>, WorkError> {
        self.tx_core_action_lease_state(action_id)
    }

    fn workflow_state(&mut self, workflow_id: Uuid) -> Result<Option<(bool, String)>, WorkError> {
        self.tx_core_workflow_state(workflow_id)
    }

    fn revival_live(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_core_revival_live(workflow_id)
    }

    fn operator_cancelled(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_core_operator_cancelled(workflow_id)
    }

    // -- row writes ------------------------------------------------

    fn insert_task(&mut self, row: &Value) -> R<()> {
        self.tx_mutations_insert_task(row)
    }

    fn queue_workflow_review(&mut self, row: &Value) -> R<Option<Uuid>> {
        self.tx_mutations_queue_workflow_review(row)
    }

    fn insert_action(&mut self, row: &Value) -> Result<Uuid, WorkError> {
        self.tx_mutations_insert_action(row)
    }

    fn insert_action_if_absent(&mut self, row: &Value) -> R<()> {
        self.tx_mutations_insert_action_if_absent(row)
    }

    fn update_workflow(&mut self, workflow_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.tx_mutations_update_workflow(workflow_id, set)
    }

    fn update_task(&mut self, task_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.tx_mutations_update_task(task_id, set)
    }

    fn update_workflow_review(&mut self, review_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.tx_mutations_update_workflow_review(review_id, set)
    }

    fn update_action(&mut self, action_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.tx_mutations_update_action(action_id, set)
    }

    fn update_review_row(&mut self, review_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.tx_mutations_update_review_row(review_id, set)
    }

    fn set_workflow_phase(&mut self, workflow_id: Uuid, phase: &str) -> R<Option<Uuid>> {
        self.tx_mutations_set_workflow_phase(workflow_id, phase)
    }

    fn cancel_workflow_tasks(&mut self, workflow_id: Uuid) -> R<Vec<Value>> {
        self.tx_mutations_cancel_workflow_tasks(workflow_id)
    }

    fn escalate_workflow_tasks(&mut self, workflow_id: Uuid) -> R<Vec<Value>> {
        self.tx_mutations_escalate_workflow_tasks(workflow_id)
    }

    fn cancel_pending_actions(&mut self, workflow_id: Uuid) -> R<()> {
        self.tx_mutations_cancel_pending_actions(workflow_id)
    }

    fn handoff_pending_actions(&mut self, workflow_id: Uuid) -> R<()> {
        self.tx_mutations_handoff_pending_actions(workflow_id)
    }

    // -- claim + recover -------------------------------------------

    fn claim_action(&mut self, worker_id: &str) -> R<OptVal> {
        self.tx_mutations_claim_action(worker_id)
    }

    fn recover_workflows(&mut self) -> R<Vec<Value>> {
        self.tx_mutations_recover_workflows()
    }

    fn recover_tasks(&mut self, workflow_id: Uuid, project: &str) -> R<Vec<Value>> {
        self.tx_mutations_recover_tasks(workflow_id, project)
    }

    fn peer_review_state(&mut self, workflow_review_id: Uuid) -> R<OptVal> {
        self.tx_mutations_peer_review_state(workflow_review_id)
    }

    fn reconciliation_exists(&mut self, project: &str, task_id: Uuid, attempt_id: Uuid) -> R<bool> {
        self.tx_mutations_reconciliation_exists(project, task_id, attempt_id)
    }

    fn latest_publication(&mut self, review_id: Uuid) -> R<OptVal> {
        self.tx_mutations_latest_publication(review_id)
    }

    fn merge_action_active(&mut self, publication_id: Uuid) -> R<bool> {
        self.tx_mutations_merge_action_active(publication_id)
    }

    fn ensure_decide_action(&mut self, workflow_review_id: Uuid, source_key: &str) -> R<()> {
        self.tx_mutations_ensure_decide_action(workflow_review_id, source_key)
    }

    fn hosted_merge_candidates(&mut self, workflow_id: Uuid) -> R<Vec<Value>> {
        self.tx_mutations_hosted_merge_candidates(workflow_id)
    }

    fn insert_merge_action(
        &mut self,
        workflow_id: Uuid,
        project: &str,
        publication_id: Uuid,
        commit_sha: &str,
    ) -> R<()> {
        self.tx_mutations_insert_merge_action(workflow_id, project, publication_id, commit_sha)
    }

    fn workflow_busy(&mut self, workflow_id: Uuid, check: BusyCheck) -> R<bool> {
        self.tx_mutations_workflow_busy(workflow_id, check)
    }

    fn writer_active(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_mutations_writer_active(workflow_id)
    }

    // -- retry allowance amendment ---------------------------------

    fn amend_policy_available(&mut self) -> R<bool> {
        self.tx_retry_receipts_amend_policy_available()
    }

    fn allowance_workflows(&mut self, position: Option<(&str, Uuid)>) -> R<Vec<Value>> {
        self.tx_retry_receipts_allowance_workflows(position)
    }

    fn allowance_manual_tasks(
        &mut self,
        repair_policy: &Value,
        position: Option<(&str, Uuid)>,
    ) -> R<Vec<Value>> {
        self.tx_retry_receipts_allowance_manual_tasks(repair_policy, position)
    }

    fn amend_retry_allowance(
        &mut self,
        project: &str,
        root_task_id: Uuid,
        policy: &Value,
    ) -> R<()> {
        self.tx_retry_receipts_amend_retry_allowance(project, root_task_id, policy)
    }

    fn control_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> R<OptVal> {
        self.tx_retry_receipts_control_receipt(project, task_id, idempotency_key)
    }

    fn deadline_witnessed(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        deadline_at: &str,
    ) -> R<bool> {
        self.tx_retry_receipts_deadline_witnessed(task_id, attempt_id, deadline_at)
    }

    fn blocked_event(&mut self, task_id: Uuid, started_at: &str) -> R<bool> {
        self.tx_retry_receipts_blocked_event(task_id, started_at)
    }

    fn sibling_failure(&mut self, workflow_id: Uuid, task_id: Uuid) -> R<bool> {
        self.tx_retry_receipts_sibling_failure(workflow_id, task_id)
    }

    fn legacy_deadline_actions(
        &mut self,
        workflow_id: Uuid,
        project: &str,
        task_id: Uuid,
        attempt_started_at: &str,
    ) -> R<Vec<Value>> {
        self.tx_retry_receipts_legacy_deadline_actions(
            workflow_id,
            project,
            task_id,
            attempt_started_at,
        )
    }

    fn retained_resume_receipt(
        &mut self,
        task_id: Uuid,
        receipt_id: Uuid,
        idempotency_key: &str,
    ) -> R<OptVal> {
        self.tx_retry_receipts_retained_resume_receipt(task_id, receipt_id, idempotency_key)
    }

    fn action_by_source_review(
        &mut self,
        workflow_id: Uuid,
        review_id: Uuid,
        kind: &str,
        source_key: &str,
        for_update: bool,
    ) -> R<OptVal> {
        self.tx_retry_receipts_action_by_source_review(
            workflow_id,
            review_id,
            kind,
            source_key,
            for_update,
        )
    }

    fn insert_workflow_review(&mut self, row: &Value) -> Result<Uuid, WorkError> {
        self.tx_retry_receipts_insert_workflow_review(row)
    }

    fn insert_readiness_successor(
        &mut self,
        review_id: Uuid,
        receipt_id: Uuid,
        summary: &str,
    ) -> Result<Uuid, WorkError> {
        self.tx_retry_receipts_insert_readiness_successor(review_id, receipt_id, summary)
    }

    // -- F4e provider model-route probes ---------------------------

    fn model_route_actions(&mut self, project: &str, workflow_id: Uuid) -> R<Vec<Value>> {
        self.tx_retry_receipts_model_route_actions(project, workflow_id)
    }

    fn newer_plan_task_exists(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        task_id: Uuid,
        created_at: &str,
        or_equal: bool,
    ) -> R<bool> {
        self.tx_retry_receipts_newer_plan_task_exists(
            project,
            workflow_id,
            task_id,
            created_at,
            or_equal,
        )
    }

    fn workflow_task_blocked(&mut self, project: &str, workflow_id: Uuid) -> R<bool> {
        self.tx_retry_receipts_workflow_task_blocked(project, workflow_id)
    }

    fn operator_cancel_event_exists(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_retry_receipts_operator_cancel_event_exists(workflow_id)
    }

    fn successful_route_attempt(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        profile: &str,
        model: &str,
    ) -> R<Option<Uuid>> {
        self.tx_retry_receipts_successful_route_attempt(project, workflow_id, profile, model)
    }

    fn quota_resume_used(&mut self, workflow_id: Uuid, episode: &str) -> R<i64> {
        self.tx_retry_receipts_quota_resume_used(workflow_id, episode)
    }

    fn workflow_review_open(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_retry_receipts_workflow_review_open(workflow_id)
    }

    fn plan_resume_exists(&mut self, project: &str, root_task_id: Uuid, plan_id: Uuid) -> R<bool> {
        self.tx_retry_receipts_plan_resume_exists(project, root_task_id, plan_id)
    }

    fn readiness_for_worker(
        &mut self,
        worker_id: &str,
        incarnation: Uuid,
        policy_digest: &str,
        activated_at: &str,
    ) -> R<Vec<Value>> {
        self.tx_retry_receipts_readiness_for_worker(
            worker_id,
            incarnation,
            policy_digest,
            activated_at,
        )
    }

    fn binary_pin_busy(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        task_id: Uuid,
        created_at: &str,
    ) -> R<bool> {
        self.tx_retry_receipts_binary_pin_busy(project, workflow_id, task_id, created_at)
    }

    // -- F4f continuation probes -------------------------------

    fn workflow_root(&mut self, project: &str, workflow_id: Uuid) -> R<Option<Uuid>> {
        self.tx_retry_receipts_workflow_root(project, workflow_id)
    }

    fn task_workflow(&mut self, project: &str, task_id: Uuid) -> R<Option<Uuid>> {
        self.tx_retry_receipts_task_workflow(project, task_id)
    }

    fn continuation_source(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        root_task_id: Uuid,
    ) -> R<Value> {
        self.tx_retry_receipts_continuation_source(project, workflow_id, root_task_id)
    }

    fn delivery_head(&mut self, project: &str) -> Result<Option<String>, WorkError> {
        self.tx_plan_lineage_delivery_head(project)
    }

    fn continuation_receipt_action(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        kind: Option<&str>,
    ) -> R<Option<Uuid>> {
        self.tx_plan_lineage_continuation_receipt_action(workflow_id, task_id, kind)
    }

    fn startup_action_intent(&mut self, workflow_id: Uuid, task_id: Uuid) -> R<OptVal> {
        self.tx_plan_lineage_startup_action_intent(workflow_id, task_id)
    }

    fn reviews_of_attempt(&mut self, task_id: Uuid, attempt_id: Uuid) -> R<Vec<Value>> {
        self.tx_plan_lineage_reviews_of_attempt(task_id, attempt_id)
    }

    fn result_chunk_count(&mut self, attempt_id: Uuid) -> R<i64> {
        self.tx_plan_lineage_result_chunk_count(attempt_id)
    }

    fn workflow_review_decided_plan(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> R<Vec<Value>> {
        self.tx_plan_lineage_workflow_review_decided_plan(workflow_id, task_id, attempt_id)
    }

    fn plan_receipt_digest(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
    ) -> Result<Option<String>, WorkError> {
        self.tx_plan_lineage_plan_receipt_digest(task_id, attempt_id, task_revision)
    }

    fn materialization_markers(&mut self, task_id: Uuid, attempt_id: Uuid) -> R<Vec<Value>> {
        self.tx_plan_lineage_materialization_markers(task_id, attempt_id)
    }

    fn plan_direction_busy(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_plan_lineage_plan_direction_busy(workflow_id)
    }

    fn plan_source_present(&mut self) -> R<bool> {
        self.tx_plan_lineage_plan_source_present()
    }

    fn plan_lineage_busy(&mut self, workflow_id: Uuid, task_id: Uuid, attempt_id: Uuid) -> R<bool> {
        self.tx_plan_lineage_plan_lineage_busy(workflow_id, task_id, attempt_id)
    }

    fn cancel_receipt_exists(&mut self, project: &str, task_ids: &[Uuid]) -> R<bool> {
        self.tx_plan_lineage_cancel_receipt_exists(project, task_ids)
    }

    fn verified_local_reviews(&mut self, project: &str, workflow_id: Uuid) -> R<Vec<Uuid>> {
        self.tx_plan_lineage_verified_local_reviews(project, workflow_id)
    }

    fn postfix_event_state(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        event_id: Uuid,
    ) -> R<OptVal> {
        self.tx_plan_lineage_postfix_event_state(project, workflow_id, event_id)
    }

    fn unstarted_busy(&mut self, task_id: Uuid, attempt_id: Uuid, workflow_id: Uuid) -> R<bool> {
        self.tx_plan_lineage_unstarted_busy(task_id, attempt_id, workflow_id)
    }

    fn continuation_busy(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_plan_lineage_continuation_busy(workflow_id)
    }

    fn insert_action_returning(&mut self, row: &Value) -> R<Option<Uuid>> {
        self.tx_plan_lineage_insert_action_returning(row)
    }

    fn handoff_actions(&mut self, project: &str, workflow_id: Uuid) -> R<Vec<Value>> {
        self.tx_plan_lineage_handoff_actions(project, workflow_id)
    }

    fn quota_source_attempt(&mut self, project: &str, profile: &str, model: &str) -> R<OptVal> {
        self.tx_plan_lineage_quota_source_attempt(project, profile, model)
    }

    fn handoff_busy(&mut self, workflow_id: Uuid, task_id: Uuid) -> R<bool> {
        self.tx_plan_lineage_handoff_busy(workflow_id, task_id)
    }

    fn latest_receipt(&mut self, project: &str, task_id: Uuid, attempt_id: Uuid) -> R<OptVal> {
        self.tx_plan_lineage_latest_receipt(project, task_id, attempt_id)
    }

    fn correction_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
        receipt_id: Option<Uuid>,
    ) -> R<OptVal> {
        self.tx_plan_lineage_correction_receipt(
            project,
            task_id,
            attempt_id,
            task_revision,
            receipt_id,
        )
    }

    fn any_live_attempt(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_plan_lineage_any_live_attempt(workflow_id)
    }

    fn correction_busy(&mut self, workflow_id: Uuid, action_id: Option<Uuid>) -> R<bool> {
        self.tx_plan_lineage_correction_busy(workflow_id, action_id)
    }

    fn correction_replay_actions(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> R<Vec<Value>> {
        self.tx_plan_lineage_correction_replay_actions(workflow_id, task_id, idempotency_key)
    }

    fn superseding_available(&mut self) -> R<bool> {
        self.tx_plan_lineage_superseding_available()
    }

    fn superseding_busy(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_plan_lineage_superseding_busy(workflow_id)
    }

    fn deciding_action(
        &mut self,
        workflow_id: Uuid,
        review_id: Uuid,
        source_key: &str,
    ) -> R<OptVal> {
        self.tx_plan_lineage_deciding_action(workflow_id, review_id, source_key)
    }

    fn other_actions_busy(&mut self, workflow_id: Uuid, action_id: Uuid) -> R<bool> {
        self.tx_feedback_followup_other_actions_busy(workflow_id, action_id)
    }

    fn feedback_packet(&mut self, feedback_id: Uuid, project: &str, task_id: Uuid) -> R<OptVal> {
        self.tx_feedback_followup_feedback_packet(feedback_id, project, task_id)
    }

    fn feedback_review(&mut self, project: &str, task_id: Uuid, review_id: Uuid) -> R<OptVal> {
        self.tx_feedback_followup_feedback_review(project, task_id, review_id)
    }

    fn recovery_busy(&mut self, workflow_id: Uuid, task_id: Uuid) -> R<bool> {
        self.tx_feedback_followup_recovery_busy(workflow_id, task_id)
    }

    fn recovery_budget(&mut self, workflow_id: Uuid) -> R<Value> {
        self.tx_feedback_followup_recovery_budget(workflow_id)
    }

    fn recovery_attempt_ready(&mut self, finished_at: &str) -> R<bool> {
        self.tx_feedback_followup_recovery_attempt_ready(finished_at)
    }

    fn feedback_resume_used(&mut self, workflow_id: Uuid, feedback_id: &str) -> R<i64> {
        self.tx_feedback_followup_feedback_resume_used(workflow_id, feedback_id)
    }

    fn needs_reconcile_witness(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: &str,
        finished_at: &str,
    ) -> R<Option<Uuid>> {
        self.tx_feedback_followup_needs_reconcile_witness(project, task_id, attempt_id, finished_at)
    }

    fn previous_attempt_id(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_no: i64,
    ) -> R<Option<Uuid>> {
        self.tx_feedback_followup_previous_attempt_id(project, task_id, attempt_no)
    }

    fn author_feedback_proof(&mut self, attempt_id: Uuid, kind: &str) -> R<OptVal> {
        self.tx_feedback_followup_author_feedback_proof(attempt_id, kind)
    }

    fn owner_source_history(
        &mut self,
        workflow_id: Uuid,
        source_key: &str,
        source_pattern: &str,
        policies: &[String],
        limit: i64,
    ) -> R<Vec<Value>> {
        self.tx_feedback_followup_owner_source_history(
            workflow_id,
            source_key,
            source_pattern,
            policies,
            limit,
        )
    }

    fn owner_followup_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        source_pattern: &str,
        policy: &str,
        task_id: &str,
        idempotency_key: &str,
    ) -> R<Vec<Value>> {
        self.tx_feedback_followup_owner_followup_actions(
            project,
            workflow_id,
            source_pattern,
            policy,
            task_id,
            idempotency_key,
        )
    }

    fn owner_followup_orphaned(
        &mut self,
        workflow_id: Uuid,
        source_pattern: &str,
        policy: &str,
    ) -> R<bool> {
        self.tx_feedback_followup_owner_followup_orphaned(workflow_id, source_pattern, policy)
    }

    fn owner_workflow_busy(&mut self, workflow_id: Uuid) -> R<bool> {
        self.tx_feedback_followup_owner_workflow_busy(workflow_id)
    }

    fn deadline_retry_count(&mut self, workflow_id: Uuid) -> R<i64> {
        self.tx_feedback_followup_deadline_retry_count(workflow_id)
    }

    fn verification_retries_sum(&mut self, workflow_id: Uuid, review_id: Uuid) -> R<i64> {
        self.tx_feedback_followup_verification_retries_sum(workflow_id, review_id)
    }

    fn receipt_review_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        review_id: &str,
        policies: &[String],
    ) -> R<Vec<Value>> {
        self.tx_feedback_followup_receipt_review_actions(project, workflow_id, review_id, policies)
    }

    fn latest_review(&mut self, project: &str, task_id: Uuid) -> R<OptVal> {
        self.tx_feedback_followup_latest_review(project, task_id)
    }

    fn peer_for_source_review(
        &mut self,
        workflow_id: Uuid,
        source_task_id: Uuid,
        source_review_id: Uuid,
    ) -> R<OptVal> {
        self.tx_feedback_followup_peer_for_source_review(
            workflow_id,
            source_task_id,
            source_review_id,
        )
    }

    fn decided_action_for_review(
        &mut self,
        workflow_id: Uuid,
        workflow_review_id: Uuid,
    ) -> R<OptVal> {
        self.tx_feedback_followup_decided_action_for_review(workflow_id, workflow_review_id)
    }

    fn critic_attempt_binding(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> R<OptVal> {
        self.tx_feedback_followup_critic_attempt_binding(project, task_id, attempt_id)
    }

    fn owner_capability(&mut self) -> R<OptVal> {
        self.tx_feedback_followup_owner_capability()
    }

    fn insert_control_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        action: &str,
        idempotency_key: &str,
        intent_digest: &str,
        base_revision: i64,
        result_revision: i64,
        receipt: &Value,
    ) -> R<()> {
        self.tx_feedback_followup_insert_control_receipt(
            super::tx_feedback_followup::ControlReceiptParams {
                project,
                task_id,
                action,
                idempotency_key,
                intent_digest,
                base_revision,
                result_revision,
                receipt,
            },
        )
    }

    fn owner_queue_task(
        &mut self,
        project: &str,
        task_id: Uuid,
        workspace_digest: &str,
        feedback_id: Uuid,
        feedback_sha256: &str,
        note: &str,
    ) -> Result<Option<i64>, WorkError> {
        self.tx_feedback_followup_owner_queue_task(
            project,
            task_id,
            workspace_digest,
            feedback_id,
            feedback_sha256,
            note,
        )
    }

    fn make_feedback(
        &mut self,
        review_id: Uuid,
        task_id: Uuid,
        summary: &str,
        findings: &Value,
    ) -> R<Option<Uuid>> {
        self.tx_feedback_followup_make_feedback(review_id, task_id, summary, findings)
    }

    fn feedback_by_id(&mut self, feedback_id: Uuid) -> R<OptVal> {
        self.tx_feedback_followup_feedback_by_id(feedback_id)
    }

    fn clear_pending_review(
        &mut self,
        review_id: Uuid,
        previous_review_id: Uuid,
    ) -> Result<u64, WorkError> {
        self.tx_feedback_followup_clear_pending_review(review_id, previous_review_id)
    }
}
