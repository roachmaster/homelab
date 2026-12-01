use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;
use uuid::Uuid;

use crate::work_actors::Actor;
use crate::work_error::WorkError;

use super::*;

/// WorkflowCoordinator: the run_once loop body. The LISTEN wait
/// and thread lifecycle are host concerns (S7); the pass-through
/// ingresses are the store's own methods (F4d).
pub struct WorkflowCoordinator {
    pub store: Rc<WorkflowStore>,
    pub worker_id: String,
    pub interval_seconds: u64,
    external_maintenance: RefCell<Option<Box<dyn RunOnceHook>>>,
    external_workflow: RefCell<Option<Box<dyn ExternalWorkflowHook>>>,
    delivery_repair: RefCell<Option<Box<dyn ExternalWorkflowHook>>>,
    next_external: RefCell<f64>,
}

impl WorkflowCoordinator {
    pub fn new(store: Rc<WorkflowStore>, worker_id: &str, interval_seconds: u64) -> Self {
        WorkflowCoordinator {
            store,
            worker_id: worker_id.to_string(),
            interval_seconds,
            external_maintenance: RefCell::new(None),
            external_workflow: RefCell::new(None),
            delivery_repair: RefCell::new(None),
            next_external: RefCell::new(f64::NEG_INFINITY),
        }
    }

    pub fn set_external_maintenance(&self, hook: Box<dyn RunOnceHook>) {
        *self.external_maintenance.borrow_mut() = Some(hook);
    }

    pub fn set_external_workflow(&self, hook: Box<dyn ExternalWorkflowHook>) {
        *self.external_workflow.borrow_mut() = Some(hook);
    }

    pub fn set_delivery_repair(&self, hook: Box<dyn ExternalWorkflowHook>) {
        *self.delivery_repair.borrow_mut() = Some(hook);
    }

    /// run_once: external maintenance on its 30s cadence, the
    /// external workflow pass, one claim+process, delivery
    /// repair. Returns whether anything changed. `now` is the
    /// caller's monotonic clock (seconds).
    pub fn run_once(&self, now: f64) -> Result<bool, WorkError> {
        if let Some(hook) = self.external_maintenance.borrow().as_ref() {
            if now >= *self.next_external.borrow() {
                *self.next_external.borrow_mut() = now + 30.0;
                hook.run_once()?;
            }
        }
        let external_changed = match self.external_workflow.borrow().as_ref() {
            Some(hook) => hook.run_once()?,
            None => false,
        };
        let job = self.store.claim(&self.worker_id)?;
        if let Some(job) = &job {
            self.store.process(job)?;
        }
        let repaired = match self.delivery_repair.borrow().as_ref() {
            Some(hook) => hook.run_once()?,
            None => false,
        };
        Ok(job.is_some() || external_changed || repaired)
    }

    /// revive_workflow pass-through.
    pub fn revive_workflow(
        &self,
        project_alias: &str,
        workflow_id: Uuid,
        idempotency_key: &str,
        note: &str,
        actor: Option<Actor>,
    ) -> Result<Value, WorkError> {
        self.store
            .revive_workflow(project_alias, workflow_id, idempotency_key, note, actor)
    }

    /// retry_native_timeout pass-through.
    #[allow(clippy::too_many_arguments)]
    pub fn retry_native_timeout(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        reconciliation_receipt_id: Uuid,
        idempotency_key: &str,
        note: &str,
    ) -> Result<Value, WorkError> {
        self.store.retry_native_timeout(
            project_alias,
            task_id,
            expected_revision,
            reconciliation_receipt_id,
            idempotency_key,
            note,
        )
    }

    /// retry_peer_verdict pass-through.
    #[allow(clippy::too_many_arguments)]
    pub fn retry_peer_verdict(
        &self,
        project_alias: &str,
        workflow_review_id: Uuid,
        expected_revision: i64,
        reviewer_attempt_id: Uuid,
        reviewer_result_sha256: &str,
        target_sha256: &str,
        idempotency_key: &str,
    ) -> Result<Value, WorkError> {
        self.store.retry_peer_verdict(
            project_alias,
            workflow_review_id,
            expected_revision,
            reviewer_attempt_id,
            reviewer_result_sha256,
            target_sha256,
            idempotency_key,
        )
    }

    /// retry_preparation pass-through.
    #[allow(clippy::too_many_arguments)]
    pub fn retry_preparation(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        reconciliation_receipt_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Value, WorkError> {
        self.store.retry_preparation(
            project_alias,
            task_id,
            expected_revision,
            review_id,
            reconciliation_receipt_id,
            idempotency_key,
        )
    }

    /// defer_source_readiness pass-through.
    #[allow(clippy::too_many_arguments)]
    pub fn defer_source_readiness(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        reconciliation_receipt_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Value, WorkError> {
        self.store.defer_source_readiness(
            project_alias,
            task_id,
            expected_revision,
            review_id,
            reconciliation_receipt_id,
            idempotency_key,
        )
    }
}
