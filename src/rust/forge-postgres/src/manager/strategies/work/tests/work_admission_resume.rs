//! Continuation replay, source bindings, and branch selection.

use super::*;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_requests::ResumeRequest;
use forge_work::{ControlOutcome, TaskSummary, WorkError};

struct MemoryResumePort {
    owner: String,
    max_pending: i64,
    task: Option<ControlTask>,
    agent_profile: String,
    recipe_digest: String,
    cancelled_at: Option<String>,
    publication_busy: bool,
    reconciliation_receipt: Option<(Uuid, ResumeReconciliationReceipt)>,
    attempt_reservation: AttemptReservation,
    pending_count: i64,
    pinned_recipe: Option<Value>,
    events: Vec<(String, Value)>,
    control_receipts: Vec<(String, String, Value)>,
}

impl MemoryResumePort {
    fn new_cancelled(workflow_required: bool, latest_attempt_id: Option<Uuid>) -> Self {
        let task_id = Uuid::from_u128(101);
        let workflow_id = workflow_required.then_some(Uuid::from_u128(202));
        let recipe_digest = "c".repeat(64);
        Self {
            owner: "incident-i1b".to_string(),
            max_pending: 32,
            task: Some(ControlTask {
                task_id,
                project_alias: "homelab".to_string(),
                status: "cancelled".to_string(),
                mode: if workflow_required {
                    "plan".to_string()
                } else {
                    "implement".to_string()
                },
                plan_decision_id: None,
                revision: 3,
                latest_attempt_id,
                review_required: !workflow_required,
                workflow_required,
                base_revision: "a".repeat(40),
                workflow_id,
                root_task_id: task_id,
                replay: None,
            }),
            agent_profile: "codex-author".to_string(),
            recipe_digest,
            cancelled_at: Some("2026-11-29T00:00:00Z".to_string()),
            publication_busy: false,
            reconciliation_receipt: None,
            attempt_reservation: AttemptReservation {
                reserved: 0,
                attempt_stopped: None,
            },
            pending_count: 0,
            pinned_recipe: Some(serde_json::json!({
                "version": 2,
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "mode": "implement",
                "generation_token_limit": Value::Null,
                "policy_digest": "b".repeat(64),
            })),
            events: Vec::new(),
            control_receipts: Vec::new(),
        }
    }

    fn resume_request(&self, receipt_id: Uuid) -> ResumeRequest {
        let task = self.task.as_ref().expect("seeded task");
        ResumeRequest {
            project_alias: task.project_alias.clone(),
            task_id: task.task_id,
            expected_revision: task.revision,
            idempotency_key: "pin-i1b-resume".to_string(),
            agent_profile: self.agent_profile.clone(),
            reconciliation_receipt_id: receipt_id,
            note: "pinpoint resume".to_string(),
            allowed_modes: vec!["plan".to_string(), "implement".to_string()],
            recipe_digest: self.recipe_digest.clone(),
            actor: Actor::new(ActorKind::Operator, self.owner.clone()),
        }
    }
}

impl ResumePort for MemoryResumePort {
    fn owner(&self) -> &str {
        &self.owner
    }

    fn max_pending(&self) -> i64 {
        self.max_pending
    }

    fn tx_scope_id(&self) -> u64 {
        1
    }

    fn lock_project(&mut self, _project_alias: &str) -> Result<(), WorkError> {
        Ok(())
    }

    fn load_task_for_update(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
    ) -> Result<Option<ControlTask>, WorkError> {
        Ok(self
            .task
            .as_ref()
            .filter(|t| t.project_alias == project_alias && t.task_id == task_id)
            .map(|t| ControlTask {
                task_id: t.task_id,
                project_alias: t.project_alias.clone(),
                status: t.status.clone(),
                mode: t.mode.clone(),
                plan_decision_id: t.plan_decision_id,
                revision: t.revision,
                latest_attempt_id: t.latest_attempt_id,
                review_required: t.review_required,
                workflow_required: t.workflow_required,
                base_revision: t.base_revision.clone(),
                workflow_id: t.workflow_id,
                root_task_id: t.root_task_id,
                replay: None,
            }))
    }

    fn control_receipt(
        &mut self,
        _project_alias: &str,
        _task_id: Uuid,
        _idempotency_key: &str,
    ) -> Result<Option<ResumeControlReceipt>, WorkError> {
        Ok(None)
    }

    fn outcome_for(
        &mut self,
        _project_alias: &str,
        _task_id: Uuid,
        _receipt_revision: i64,
        replayed: bool,
    ) -> Result<ControlOutcome, WorkError> {
        let task = self.task.as_ref().expect("seeded task");
        Ok(ControlOutcome {
            receipt_id: Uuid::from_u128(999),
            task: TaskSummary {
                task_id: task.task_id,
                correlation_id: Uuid::from_u128(102),
                project_alias: task.project_alias.clone(),
                base_revision: task.base_revision.clone(),
                mode: task.mode.clone(),
                agent_profile: self.agent_profile.clone(),
                recipe_digest: self.recipe_digest.clone(),
                status: task.status.clone(),
                revision: task.revision,
                created_at: "2026-11-29T00:00:00Z".to_string(),
                title: None,
                task_kind: "feature".to_string(),
                defect: None,
                filed_defects: Vec::new(),
                workflow_required: Some(task.workflow_required),
                workflow_phase: task.workflow_required.then(|| "plan".to_string()),
                updated_at: Some("2026-11-29T00:01:00Z".to_string()),
                workflow_enabled: task.workflow_required.then_some(true),
                delivery: None,
                retry_event: None,
            },
            replayed,
            recorded_receipt: None,
        })
    }

    fn any_publication_exists(
        &mut self,
        _project_alias: &str,
        _task_id: Uuid,
    ) -> Result<bool, WorkError> {
        Ok(false)
    }

    fn publication_busy(&mut self, _task: &ControlTask) -> Result<bool, WorkError> {
        Ok(self.publication_busy)
    }

    fn reviews_for_attempt(
        &mut self,
        _project_alias: &str,
        _task_id: Uuid,
        _attempt_id: Uuid,
    ) -> Result<Vec<ResumeReviewRow>, WorkError> {
        Ok(Vec::new())
    }

    fn reconciliation_receipt(
        &mut self,
        _project_alias: &str,
        _task_id: Uuid,
        receipt_id: Uuid,
    ) -> Result<Option<ResumeReconciliationReceipt>, WorkError> {
        Ok(self
            .reconciliation_receipt
            .as_ref()
            .filter(|(id, _)| *id == receipt_id)
            .map(|(_, rec)| ResumeReconciliationReceipt {
                attempt_id: rec.attempt_id,
                task_revision: rec.task_revision,
                workspace_digest: rec.workspace_digest.clone(),
            }))
    }

    fn attempt_reservation(
        &mut self,
        _project_alias: &str,
        _task_id: Uuid,
        _attempt_id: Option<Uuid>,
    ) -> Result<AttemptReservation, WorkError> {
        Ok(AttemptReservation {
            reserved: self.attempt_reservation.reserved,
            attempt_stopped: self.attempt_reservation.attempt_stopped,
        })
    }

    fn pending_count(&mut self, _project_alias: &str) -> Result<i64, WorkError> {
        Ok(self.pending_count)
    }

    fn pinned_recipe(
        &mut self,
        _project_alias: &str,
        recipe_digest: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(if recipe_digest == self.recipe_digest {
            self.pinned_recipe.clone()
        } else {
            None
        })
    }

    fn update_task_resumed(
        &mut self,
        update: &ResumeTaskUpdate<'_>,
    ) -> Result<Option<i64>, WorkError> {
        let task = self.task.as_mut().expect("seeded task");
        if task.task_id != update.task_id || task.revision != update.expected_revision {
            return Ok(None);
        }
        task.status = "queued".to_string();
        task.revision += 1;
        task.review_required = update.review_required;
        self.agent_profile = update.agent_profile.to_string();
        self.recipe_digest = update.recipe_digest.to_string();
        self.cancelled_at = None;
        Ok(Some(task.revision))
    }

    fn insert_resumed_event(
        &mut self,
        _request: &ResumeRequest,
        payload: Value,
    ) -> Result<(), WorkError> {
        self.events.push(("resumed".to_string(), payload));
        Ok(())
    }

    fn insert_resume_receipt(
        &mut self,
        request: &ResumeRequest,
        _intent: &str,
        _new_revision: i64,
        receipt: &Value,
    ) -> Result<(), WorkError> {
        self.control_receipts.push((
            "resume".to_string(),
            request.idempotency_key.clone(),
            receipt.clone(),
        ));
        Ok(())
    }

    fn notify(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
}

#[test]
fn i1b_cancelled_workflow_task_resume_rejected_not_reviewable() {
    let mut port = MemoryResumePort::new_cancelled(true, None);
    let request = port.resume_request(Uuid::from_u128(303));
    let intent = prepare_resume(&request).unwrap();

    let err = apply_resume_with_port(&mut port, &request, &intent, None).unwrap_err();

    assert!(
        matches!(err, WorkError::Rejected { status: 409, ref code } if code == "not_reviewable"),
        "expected 409 not_reviewable, got {err:?}"
    );
    assert_eq!(port.task.as_ref().unwrap().status, "cancelled");
    assert!(port.cancelled_at.is_some());
    assert!(port.events.is_empty());
}

#[test]
fn i1b_cancelled_standalone_task_without_attempt_rejected_reconcile_required() {
    let mut port = MemoryResumePort::new_cancelled(false, None);
    let request = port.resume_request(Uuid::from_u128(303));
    let intent = prepare_resume(&request).unwrap();

    let err = apply_resume_with_port(&mut port, &request, &intent, None).unwrap_err();

    assert!(
        matches!(err, WorkError::Rejected { status: 409, ref code } if code == "reconcile_required"),
        "expected 409 reconcile_required, got {err:?}"
    );
    assert_eq!(port.task.as_ref().unwrap().status, "cancelled");
    assert!(port.cancelled_at.is_some());
    assert!(port.events.is_empty());
}

#[test]
fn i1b_cancelled_standalone_task_with_stopped_attempt_and_receipt_resumes_to_queued() {
    let attempt_id = Uuid::from_u128(404);
    let receipt_id = Uuid::from_u128(505);
    let mut port = MemoryResumePort::new_cancelled(false, Some(attempt_id));
    port.attempt_reservation = AttemptReservation {
        reserved: 0,
        attempt_stopped: Some(true),
    };
    port.reconciliation_receipt = Some((
        receipt_id,
        ResumeReconciliationReceipt {
            attempt_id,
            task_revision: 3,
            workspace_digest: "d".repeat(64),
        },
    ));
    let request = port.resume_request(receipt_id);
    let intent = prepare_resume(&request).unwrap();

    let outcome = apply_resume_with_port(&mut port, &request, &intent, None).unwrap();

    assert_eq!(outcome.task.status, "queued");
    assert_eq!(outcome.task.revision, 4);
    assert!(!outcome.replayed);
    assert_eq!(port.task.as_ref().unwrap().status, "queued");
    assert_eq!(port.task.as_ref().unwrap().revision, 4);
    assert!(port.cancelled_at.is_none());
    assert_eq!(port.events.len(), 1);
    assert_eq!(port.events[0].0, "resumed");
    assert_eq!(port.control_receipts.len(), 1);
    assert_eq!(port.control_receipts[0].0, "resume");
}
