use super::*;

// -- Binary-pin recovery harness --------------------------------
// A scripted WorkflowTx (the workflow.rs StubTx shape with the
// probes recover_binary_pin actually reads made live), a
// factory that runs the service body against a clone of the
// template, and canned decision/proof ports. Records land in
// PinRecords so tests can assert what the recovery wrote.

#[derive(Default)]
pub(super) struct PinRecords {
    pub(super) actions: Vec<Value>,
    pub(super) events: Vec<Value>,
    pub(super) workflow_updates: Vec<Value>,
}

#[derive(Clone)]
pub(super) struct FakeTx {
    pub(super) scope: u64,
    pub(super) lease: Option<(String, Option<String>, bool)>,
    pub(super) state: Option<(bool, String)>,
    pub(super) task: Option<Value>,
    pub(super) workflow: Option<Value>,
    pub(super) previous_action: Option<Value>,
    pub(super) attempt: Option<Value>,
    pub(super) receipt: Option<Value>,
    pub(super) busy: bool,
    pub(super) prefix_actions: Vec<Value>,
    pub(super) newer_plan: bool,
    pub(super) task_blocked: bool,
    pub(super) cancel_event: bool,
    pub(super) busy_any: bool,
    pub(super) route_actions: Vec<Value>,
    pub(super) successful_attempt: Option<Uuid>,
    pub(super) resume_used: i64,
    pub(super) review_open: bool,
    pub(super) worker_rows: Vec<Value>,
    pub(super) readiness_rows: Vec<Value>,
    pub(super) records: Rc<RefCell<PinRecords>>,
}

macro_rules! unused {
    ($name:ident, $($t:ty),* => $r:ty) => {
        fn $name(&mut self, $(_: $t),*) -> $r { unimplemented!() }
    };
}

impl RetryEvents for FakeTx {
    unused!(observe_failure, &RetryScope, &str, &str, &str, &[String], &str, &[String] => Result<Value, WorkError>);
    unused!(reserve, Uuid, &str => Result<Value, WorkError>);
    unused!(resolve_verified, &RetryScope, &str, &str, &str, Option<&str> => Result<Value, WorkError>);
    unused!(resolve_open_scope, &RetryScope => Result<i64, WorkError>);
    unused!(adopt_legacy, Uuid, i64, &str, &str => Result<Value, WorkError>);
    unused!(bind_review, Uuid, Uuid, &str => Result<(), WorkError>);
    unused!(get, Uuid => Result<Value, WorkError>);
    unused!(project, &RetryScope => Result<Option<Value>, WorkError>);
}

impl WorkflowTx for FakeTx {
    fn transition(
        &mut self,
        operation: crate::workflow_transition::WorkflowTransition<'_>,
    ) -> Result<Value, WorkError> {
        use crate::workflow_transition::WorkflowTransition;
        let task = self.task.as_ref().expect("fixture task");
        let request = match operation {
            WorkflowTransition::ResumeProviderModel {
                request,
                authority,
                recipe,
            } => {
                authority.validate(task, "provider_model_route")?;
                assert_eq!(recipe.digest, request.recipe_digest);
                request
            }
            WorkflowTransition::ResumeBinaryPin {
                request,
                authority,
                recipe,
            } => {
                authority.validate(task, "stopped_binary_pin")?;
                assert_eq!(recipe.digest, request.recipe_digest);
                request
            }
            _ => panic!("unexpected scripted transition"),
        };
        assert_eq!(request.task_id.to_string(), task["id"]);
        Ok(json!({"status":"resumed","task_id":request.task_id.to_string()}))
    }
    fn scope_id(&self) -> u64 {
        self.scope
    }
    fn owner(&self) -> &str {
        "owner"
    }
    fn action_lease_state(
        &mut self,
        _action_id: Uuid,
    ) -> Result<Option<(String, Option<String>, bool)>, WorkError> {
        Ok(self.lease.clone())
    }
    fn workflow_state(&mut self, _workflow_id: Uuid) -> Result<Option<(bool, String)>, WorkError> {
        Ok(self.state.clone())
    }
    fn project_lock(&mut self, _project: &str) -> Result<(), WorkError> {
        Ok(())
    }
    unused!(savepoint, &str => Result<(), WorkError>);
    unused!(rollback_to_savepoint, &str => Result<(), WorkError>);
    unused!(release_savepoint, &str => Result<(), WorkError>);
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
        self.records
            .borrow_mut()
            .events
            .push(json!({"kind": kind, "payload": payload}));
        Ok(())
    }
    fn workflow(
        &mut self,
        _workflow_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.workflow.clone())
    }
    fn task(&mut self, _task_id: Uuid, _for_update: bool) -> Result<Option<Value>, WorkError> {
        Ok(self.task.clone())
    }
    unused!(task_in_project, &str, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(tasks_of_workflow, Uuid => Result<Vec<Value>, WorkError>);
    unused!(lock_workflow_tasks, Uuid => Result<(), WorkError>);
    unused!(workflow_review, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(action, Uuid, bool => Result<Option<Value>, WorkError>);
    fn action_by_source(
        &mut self,
        _workflow_id: Uuid,
        _kind: &str,
        _source_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.previous_action.clone())
    }
    fn actions_by_source_prefix(
        &mut self,
        _workflow_id: Uuid,
        _kind: Option<&str>,
        _prefix: &str,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.prefix_actions.clone())
    }
    unused!(count_actions_by_source_prefix, Uuid, Option<&str>, &str => Result<i64, WorkError>);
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
    unused!(review_row, Uuid, bool => Result<Option<Value>, WorkError>);
    unused!(latest_local_review, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(plan_decision, Uuid => Result<Option<Value>, WorkError>);
    unused!(budget, &str, Uuid => Result<Option<Value>, WorkError>);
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
    unused!(artifact, Uuid, Uuid => Result<Value, WorkError>);
    unused!(owner_continuation_used, Uuid => Result<bool, WorkError>);
    unused!(revival_floor, Uuid => Result<Option<String>, WorkError>);
    unused!(retained_sources, Uuid => Result<Vec<Value>, WorkError>);
    unused!(queue_count, &str => Result<i64, WorkError>);
    unused!(max_review_no, &str, Uuid => Result<Option<i64>, WorkError>);
    unused!(review_identity, Uuid => Result<Option<(Uuid, Uuid)>, WorkError>);
    unused!(lock_task, Uuid => Result<(), WorkError>);
    unused!(lease_valid, Uuid => Result<bool, WorkError>);
    unused!(revival_live, Uuid => Result<bool, WorkError>);
    unused!(operator_cancelled, Uuid => Result<bool, WorkError>);
    unused!(insert_task, &Value => Result<(), WorkError>);
    unused!(queue_workflow_review, &Value => Result<Option<Uuid>, WorkError>);
    fn insert_action(&mut self, row: &Value) -> Result<Uuid, WorkError> {
        self.records.borrow_mut().actions.push(row.clone());
        Ok(Uuid::from_u128(900))
    }
    unused!(insert_action_if_absent, &Value => Result<(), WorkError>);
    fn update_workflow(&mut self, _workflow_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.records.borrow_mut().workflow_updates.push(set.clone());
        Ok(1)
    }
    unused!(update_task, Uuid, &Value => Result<u64, WorkError>);
    unused!(update_workflow_review, Uuid, &Value => Result<u64, WorkError>);
    unused!(update_action, Uuid, &Value => Result<u64, WorkError>);
    unused!(update_review_row, Uuid, &Value => Result<u64, WorkError>);
    unused!(set_workflow_phase, Uuid, &str => Result<Option<Uuid>, WorkError>);
    unused!(cancel_workflow_tasks, Uuid => Result<Vec<Value>, WorkError>);
    unused!(escalate_workflow_tasks, Uuid => Result<Vec<Value>, WorkError>);
    unused!(cancel_pending_actions, Uuid => Result<(), WorkError>);
    unused!(handoff_pending_actions, Uuid => Result<(), WorkError>);
    unused!(claim_action, &str => Result<Option<Value>, WorkError>);
    unused!(recover_workflows, => Result<Vec<Value>, WorkError>);
    unused!(recover_tasks, Uuid, &str => Result<Vec<Value>, WorkError>);
    unused!(peer_review_state, Uuid => Result<Option<Value>, WorkError>);
    unused!(reconciliation_exists, &str, Uuid, Uuid => Result<bool, WorkError>);
    unused!(latest_publication, Uuid => Result<Option<Value>, WorkError>);
    unused!(merge_action_active, Uuid => Result<bool, WorkError>);
    unused!(ensure_decide_action, Uuid, &str => Result<(), WorkError>);
    unused!(hosted_merge_candidates, Uuid => Result<Vec<Value>, WorkError>);
    unused!(insert_merge_action, Uuid, &str, Uuid, &str => Result<(), WorkError>);
    fn workflow_busy(
        &mut self,
        _workflow_id: Uuid,
        _check: crate::workflow_tx::BusyCheck,
    ) -> Result<bool, WorkError> {
        Ok(self.busy_any)
    }
    unused!(writer_active, Uuid => Result<bool, WorkError>);
    unused!(amend_policy_available, => Result<bool, WorkError>);
    unused!(allowance_workflows, Option<(&str, Uuid)> => Result<Vec<Value>, WorkError>);
    unused!(allowance_manual_tasks, &Value, Option<(&str, Uuid)> => Result<Vec<Value>, WorkError>);
    unused!(amend_retry_allowance, &str, Uuid, &Value => Result<(), WorkError>);
    unused!(control_receipt, &str, Uuid, &str => Result<Option<Value>, WorkError>);
    unused!(deadline_witnessed, Uuid, Uuid, &str => Result<bool, WorkError>);
    unused!(blocked_event, Uuid, &str => Result<bool, WorkError>);
    unused!(sibling_failure, Uuid, Uuid => Result<bool, WorkError>);
    unused!(legacy_deadline_actions, Uuid, &str, Uuid, &str => Result<Vec<Value>, WorkError>);
    unused!(retained_resume_receipt, Uuid, Uuid, &str => Result<Option<Value>, WorkError>);
    unused!(action_by_source_review, Uuid, Uuid, &str, &str, bool => Result<Option<Value>, WorkError>);
    unused!(insert_workflow_review, &Value => Result<Uuid, WorkError>);
    unused!(insert_readiness_successor, Uuid, Uuid, &str => Result<Uuid, WorkError>);
    fn model_route_actions(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.route_actions.clone())
    }
    fn newer_plan_task_exists(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
        _task_id: Uuid,
        _created_at: &str,
        _or_equal: bool,
    ) -> Result<bool, WorkError> {
        Ok(self.newer_plan)
    }
    fn workflow_task_blocked(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        Ok(self.task_blocked)
    }
    fn operator_cancel_event_exists(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.cancel_event)
    }
    fn successful_route_attempt(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
        _profile: &str,
        _model: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        Ok(self.successful_attempt)
    }
    fn quota_resume_used(&mut self, _workflow_id: Uuid, _episode: &str) -> Result<i64, WorkError> {
        Ok(self.resume_used)
    }
    fn workflow_review_open(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.review_open)
    }
    unused!(plan_resume_exists, &str, Uuid, Uuid => Result<bool, WorkError>);
    fn readiness_for_worker(
        &mut self,
        _worker_id: &str,
        _incarnation: Uuid,
        _policy_digest: &str,
        _activated_at: &str,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.worker_rows.clone())
    }
    fn binary_pin_busy(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
        _task_id: Uuid,
        _created_at: &str,
    ) -> Result<bool, WorkError> {
        Ok(self.busy)
    }
    fn insert_action_returning(&mut self, row: &Value) -> Result<Option<Uuid>, WorkError> {
        self.records.borrow_mut().actions.push(row.clone());
        Ok(Some(Uuid::from_u128(901)))
    }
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
    unused!(feedback_packet, Uuid, &str, Uuid => Result<Option<Value>, WorkError>);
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
    unused!(owner_workflow_busy, Uuid => Result<bool, WorkError>);
    unused!(deadline_retry_count, Uuid => Result<i64, WorkError>);
    unused!(verification_retries_sum, Uuid, Uuid => Result<i64, WorkError>);
    unused!(receipt_review_actions, &str, Uuid, &str, &[String] => Result<Vec<Value>, WorkError>);
    unused!(latest_review, &str, Uuid => Result<Option<Value>, WorkError>);
    unused!(peer_for_source_review, Uuid, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(decided_action_for_review, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(critic_attempt_binding, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
    unused!(owner_capability, => Result<Option<Value>, WorkError>);
    unused!(insert_control_receipt, &str, Uuid, &str, &str, &str, i64, i64, &Value => Result<(), WorkError>);
    unused!(owner_queue_task, &str, Uuid, &str, Uuid, &str, &str => Result<Option<i64>, WorkError>);
    unused!(make_feedback, Uuid, Uuid, &str, &Value => Result<Option<Uuid>, WorkError>);
    unused!(feedback_by_id, Uuid => Result<Option<Value>, WorkError>);
    unused!(clear_pending_review, Uuid, Uuid => Result<u64, WorkError>);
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
    unused!(plan_source_present, => Result<bool, WorkError>);
    unused!(plan_lineage_busy, Uuid, Uuid, Uuid => Result<bool, WorkError>);
    unused!(cancel_receipt_exists, &str, &[Uuid] => Result<bool, WorkError>);
    unused!(verified_local_reviews, &str, Uuid => Result<Vec<Uuid>, WorkError>);
    unused!(postfix_event_state, &str, Uuid, Uuid => Result<Option<Value>, WorkError>);
}

pub(super) struct ScriptedFactory {
    pub(super) template: FakeTx,
}

impl WorkflowTxFactory for ScriptedFactory {
    fn run(
        &self,
        _read_only: bool,
        body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let mut tx = self.template.clone();
        body(&mut tx)
    }

    fn native_timeout_candidates(
        &self,
        _retry_events: bool,
        _native_digests: &[String],
    ) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }
    fn handoff_candidates(
        &self,
        _profiles: &[String],
        _position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }

    fn handoff_available(&self) -> Result<bool, WorkError> {
        Ok(false)
    }

    fn superseding_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }

    fn feedback_recovery_candidates(&self, _summaries: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
}

pub(super) struct PinDecisions {
    pub(super) receipt: Value,
}

impl WorkflowDecisionPort for PinDecisions {
    fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide(&self, _request: &ReviewDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume(&self, _request: &ResumeRequest) -> Result<Value, WorkError> {
        Ok(self.receipt.clone())
    }
    fn resume_corrected(
        &self,
        _request: &ResumeRequest,
        _authority: &crate::reviewer_correction::BoundReviewerCorrectionAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_native_retry(
        &self,
        _request: &ResumeRequest,
        _authority: &crate::workflow_ingress::BoundNativeRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_plan_lineage(
        &self,
        _request: &ResumeRequest,
        _authority: &crate::plan_lineage::BoundPlanLineageAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_preparation(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &crate::workflow_ingress::BoundPreparationRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_owner(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &crate::owner_reverification::BoundOwnerVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_postfix(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &crate::native_ci_postfix::BoundPostfixVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn handoff_author(
        &self,
        _command: &crate::operator_dtos::AuthorHandoff,
        _target_profile: &str,
        _recipe: &PinnedRecipe,
        _workspace_digest: Option<&str>,
        _authority: &crate::agent_handoff::BoundAuthorHandoffAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
}

pub(super) struct ResolvingCatalog {
    pub(super) profiles: Vec<(String, CatalogProfile)>,
}

impl WorkflowCatalog for ResolvingCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        self.profiles
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, profile)| profile.clone())
    }

    fn resolve(
        &self,
        _alias: &str,
        mode: &str,
        native: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, "gemini-primary");
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native).ok()
    }

    fn resolve_backup(
        &self,
        _alias: &str,
        mode: &str,
        model: &str,
        native: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, model);
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native).ok()
    }
}

pub(super) struct PinProof {
    pub(super) evidence: BinaryPinEvidence,
}

impl BinaryProofPort for PinProof {
    fn acquire(
        &self,
        _command: &BinaryPinRecovery,
        _task: &Value,
        _attempt: &Value,
        _workflow: &Value,
    ) -> Result<BinaryPinEvidence, WorkError> {
        Ok(self.evidence.clone())
    }
}

pub(super) fn ready_row(alias: &str, mode: &str) -> Value {
    ready_row_m(alias, "gemini-primary", mode)
}

pub(super) fn ready_row_m(alias: &str, model: &str, mode: &str) -> Value {
    json!({"projects": ["homelab"], "profiles": [{
        "alias": alias, "backend": "antigravity",
        "model": model, "modes": [mode]}]})
}

pub(super) struct PinWorld {
    pub(super) template: FakeTx,
    pub(super) records: Rc<RefCell<PinRecords>>,
    pub(super) command: BinaryPinRecovery,
    pub(super) proof: PinProof,
    pub(super) decisions_receipt: Value,
}

impl PinWorld {
    pub(super) fn store(&self) -> WorkflowStore {
        let profile = |model: &str| CatalogProfile {
            execution_enabled: true,
            backend: "antigravity".to_string(),
            model: model.to_string(),
            backup_models: Vec::new(),
            quota_handoff_profile: None,
        };
        let profiles = vec![
            ("agy-author".to_string(), profile("gemini-primary")),
            ("codex-reviewer".to_string(), profile("gemini-primary")),
        ];
        let config = CoordinatorConfig {
            owner: "owner".to_string(),
            allowed_projects: vec!["homelab".to_string()],
            allowed_modes: vec![
                "plan".to_string(),
                "review".to_string(),
                "implement".to_string(),
            ],
            max_pending: 8,
            profiles: profiles.clone(),
            project_workflows: vec![(
                "homelab".to_string(),
                ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false).unwrap(),
            )],
            repair_policy: json!({}),
            workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
        };
        WorkflowStore::new(
            config,
            Box::new(ResolvingCatalog { profiles }),
            Box::new(ScriptedFactory {
                template: self.template.clone(),
            }),
            Box::new(PinDecisions {
                receipt: self.decisions_receipt.clone(),
            }),
            Box::new(native),
            true,
        )
    }
}
