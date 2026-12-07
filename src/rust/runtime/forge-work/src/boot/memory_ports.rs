//! Stateful thread-safe in-memory implementations of [`WorkReadPort`],
//! [`WorkAdmissionPort`], and [`WorkDecisionPort`] for offline tests.

use crate::canonical::{canonical_json, sha256_hex};
use crate::control_replay::{self, ControlReplayRequest};
use crate::decision_requests::{
    ExternalOverrideRequest, ExternalRecoveryRequest, HandoffAuthority, HandoffRequest,
    PlanDecideRequest, PublicationRetryRequest, RepairRequest, ReviewDecideRequest, ReviewDecision,
};
use crate::port_admission::WorkAdmissionPort;
use crate::port_decision::WorkDecisionPort;
use crate::port_read::WorkReadPort;
use crate::work_error::WorkError;
use crate::work_events::EventKind;
use crate::work_requests::{
    AcceptRequest, CancelRequest, PlanDecision, ResumeRequest, SubmitRequest,
};
use crate::work_types::{
    ControlOutcome, EventPage, EventView, PolicyIdentity, ResultChunk, ScopeCounts, StageLogView,
    TaskPage, TaskSummary, TaskView,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Debug, Default)]
struct MemoryWorkState {
    next_id: u128,
    tasks: BTreeMap<(String, Uuid), TaskView>,
    events: BTreeMap<(String, Uuid), Vec<EventView>>,
    results: BTreeMap<(String, Uuid, Uuid), ResultChunk>,
    stage_logs: BTreeMap<(String, Uuid, Uuid, String, String), StageLogView>,
    submit_receipts: BTreeMap<(String, String), (String, ControlOutcome)>,
    control_receipts: BTreeMap<(String, Uuid, String, String), (String, ControlOutcome)>,
    policies: BTreeMap<(String, String), PolicyIdentity>,
    drifted_workflows: BTreeSet<Uuid>,
    forced_error: Option<WorkError>,
}

/// Stateful in-memory double implementing [`WorkReadPort`], [`WorkAdmissionPort`],
/// and [`WorkDecisionPort`].
#[derive(Clone, Debug, Default)]
pub struct MemoryWorkPorts {
    state: Arc<Mutex<MemoryWorkState>>,
}

impl MemoryWorkPorts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fail_with(&self, err: Option<WorkError>) {
        self.state.lock().unwrap().forced_error = err;
    }

    pub fn seed_task(&self, view: TaskView) {
        let mut st = self.state.lock().unwrap();
        let key = (view.summary.project_alias.clone(), view.summary.task_id);
        st.tasks.insert(key, view);
    }

    pub fn seed_event(&self, project_alias: &str, task_id: Uuid, event: EventView) {
        let mut st = self.state.lock().unwrap();
        st.events
            .entry((project_alias.to_string(), task_id))
            .or_default()
            .push(event);
    }

    pub fn seed_result(
        &self,
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        chunk: ResultChunk,
    ) {
        self.state
            .lock()
            .unwrap()
            .results
            .insert((project_alias.to_string(), task_id, attempt_id), chunk);
    }

    pub fn seed_stage_log(&self, log: StageLogView) {
        self.state.lock().unwrap().stage_logs.insert(
            (
                log.project_alias.clone(),
                log.task_id,
                log.action_id,
                log.stage_id.clone(),
                log.view.clone(),
            ),
            log,
        );
    }

    pub fn set_policy_drifted(&self, workflow_id: Uuid, drifted: bool) {
        let mut st = self.state.lock().unwrap();
        if drifted {
            st.drifted_workflows.insert(workflow_id);
        } else {
            st.drifted_workflows.remove(&workflow_id);
        }
    }

    fn alloc_uuid(st: &mut MemoryWorkState) -> Uuid {
        st.next_id += 1;
        Uuid::from_u128(0x1000_0000_0000_0000_0000_0000_0000_0000 + st.next_id)
    }

    fn check_err(st: &MemoryWorkState) -> Result<(), WorkError> {
        if let Some(err) = &st.forced_error {
            return Err(err.clone());
        }
        Ok(())
    }

    fn mutate_task<F>(
        &self,
        action: &str,
        project_alias: &str,
        task_id: Uuid,
        idempotency_key: &str,
        expected_revision: i64,
        intent_digest: String,
        mut update: F,
    ) -> Result<ControlOutcome, WorkError>
    where
        F: FnMut(&mut TaskView) -> Result<(EventKind, &'static str), WorkError>,
    {
        let mut st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let rkey = (
            project_alias.to_string(),
            task_id,
            action.to_string(),
            idempotency_key.to_string(),
        );
        if let Some((saved_digest, outcome)) = st.control_receipts.get(&rkey) {
            if saved_digest != &intent_digest {
                return Err(WorkError::rejected(409, "idempotency_conflict"));
            }
            let mut replayed = outcome.clone();
            replayed.replayed = true;
            return Ok(replayed);
        }
        let tkey = (project_alias.to_string(), task_id);
        let mut view = st
            .tasks
            .get(&tkey)
            .cloned()
            .ok_or_else(|| WorkError::not_found("task"))?;
        if view.summary.revision != expected_revision {
            return Err(WorkError::rejected(409, "stale_revision"));
        }
        let (ev_kind, new_status) = update(&mut view)?;
        view.summary.revision += 1;
        view.summary.status = new_status.to_string();
        let receipt_id = Self::alloc_uuid(&mut st);
        let event_id = Self::alloc_uuid(&mut st);
        let corr = view.summary.correlation_id;
        let next_seq = st
            .events
            .get(&tkey)
            .map(|v| v.last().map(|e| e.sequence + 1).unwrap_or(1))
            .unwrap_or(1);
        st.events.entry(tkey.clone()).or_default().push(EventView {
            event_id,
            correlation_id: corr,
            public: json!({"status": new_status, "revision": view.summary.revision}),
            sequence: next_seq,
            kind: ev_kind,
            actor: None,
            cause: None,
            payload: json!({"action": action}),
            created_at: "2026-12-05T00:00:00Z".into(),
        });
        st.tasks.insert(tkey, view.clone());
        let outcome = ControlOutcome {
            receipt_id,
            task: view.summary,
            replayed: false,
            recorded_receipt: None,
        };
        st.control_receipts
            .insert(rkey, (intent_digest, outcome.clone()));
        Ok(outcome)
    }
}

fn digest_json(value: &Value) -> String {
    sha256_hex(canonical_json(value).as_bytes())
}

impl WorkReadPort for MemoryWorkPorts {
    fn get(&self, project_alias: &str, task_id: Uuid) -> Result<TaskView, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        st.tasks
            .get(&(project_alias.to_string(), task_id))
            .cloned()
            .ok_or_else(|| WorkError::not_found("task"))
    }

    fn list_tasks(
        &self,
        project_alias: &str,
        status_filter: Option<&str>,
        limit: i64,
        cursor_task_id: Option<Uuid>,
        _delivery_visible: bool,
        task_kind_filter: Option<&str>,
    ) -> Result<TaskPage, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let all: Vec<TaskSummary> = st
            .tasks
            .iter()
            .filter(|((proj, _), _)| proj == project_alias)
            .map(|(_, view)| view.summary.clone())
            .collect();
        let active = all
            .iter()
            .filter(|t| matches!(t.status.as_str(), "queued" | "running" | "resumed"))
            .count() as u64;
        let attention = all
            .iter()
            .filter(|t| matches!(t.status.as_str(), "awaiting_review" | "needs_reconcile"))
            .count() as u64;
        let total = all.len() as u64;
        let history = total.saturating_sub(active + attention);
        let filtered: Vec<TaskSummary> = all
            .into_iter()
            .filter(|t| status_filter.is_none_or(|f| t.status == f))
            .filter(|t| task_kind_filter.is_none_or(|f| t.task_kind == f))
            .filter(|t| cursor_task_id.is_none_or(|c| t.task_id > c))
            .collect();
        let max = usize::try_from(limit.max(0)).unwrap_or(50);
        let next_cursor = if filtered.len() > max {
            filtered.get(max.saturating_sub(1)).map(|t| t.task_id)
        } else {
            None
        };
        let items = filtered.into_iter().take(max).collect();
        Ok(TaskPage {
            items,
            next_cursor,
            scope_counts: Some(ScopeCounts {
                active,
                attention,
                history,
                all: total,
            }),
        })
    }

    fn events(
        &self,
        project_alias: &str,
        task_id: Uuid,
        after_sequence: i64,
        limit: i64,
    ) -> Result<EventPage, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let key = (project_alias.to_string(), task_id);
        let task = st
            .tasks
            .get(&key)
            .ok_or_else(|| WorkError::not_found("task"))?;
        let max = usize::try_from(limit.max(0)).unwrap_or(50);
        let items: Vec<EventView> = st
            .events
            .get(&key)
            .map(|evs| {
                evs.iter()
                    .filter(|e| e.sequence > after_sequence)
                    .take(max)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let next_after = items.last().map(|e| e.sequence).unwrap_or(after_sequence);
        Ok(EventPage {
            status: task.summary.status.clone(),
            revision: task.summary.revision,
            items,
            next_after,
        })
    }

    fn result(
        &self,
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        _cursor: Option<&str>,
        _limit_bytes: i64,
    ) -> Result<ResultChunk, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        st.results
            .get(&(project_alias.to_string(), task_id, attempt_id))
            .cloned()
            .ok_or_else(|| WorkError::not_found("result"))
    }

    fn cicd_stage_log(
        &self,
        project_alias: &str,
        task_id: Uuid,
        _correlation_id: Uuid,
        action_id: Uuid,
        stage_id: &str,
        view: &str,
        _cursor_token: Option<&str>,
        _delivery_enabled: bool,
    ) -> Result<StageLogView, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        st.stage_logs
            .get(&(
                project_alias.to_string(),
                task_id,
                action_id,
                stage_id.to_string(),
                view.to_string(),
            ))
            .cloned()
            .ok_or_else(|| WorkError::not_found("stage_log"))
    }
}

impl WorkAdmissionPort for MemoryWorkPorts {
    fn control_replay(
        &self,
        request: &ControlReplayRequest,
    ) -> Result<Option<ControlOutcome>, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let key = (
            request.project_alias.clone(),
            request.task_id,
            request.action.as_str().to_string(),
            request.idempotency_key.clone(),
        );
        let Some((saved_digest, outcome)) = st.control_receipts.get(&key) else {
            return Ok(None);
        };
        if saved_digest != &request.intent_digest {
            return Err(WorkError::rejected(409, "idempotency_conflict"));
        }
        let mut replayed = outcome.clone();
        replayed.replayed = true;
        Ok(Some(replayed))
    }

    fn submit_replay(&self, request: &SubmitRequest) -> Result<Option<ControlOutcome>, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let key = (
            request.project_alias.clone(),
            request.idempotency_key.clone(),
        );
        let intent = digest_json(&json!({
            "project_alias": request.project_alias,
            "base_revision": request.base_revision,
            "mode": request.mode,
            "agent_profile": request.agent_profile,
            "prompt": request.prompt,
            "acceptance_criteria": request.acceptance_criteria,
            "task_kind": request.task_kind,
        }));
        let Some((saved, outcome)) = st.submit_receipts.get(&key) else {
            return Ok(None);
        };
        if saved != &intent {
            return Err(WorkError::rejected(409, "idempotency_conflict"));
        }
        let mut replayed = outcome.clone();
        replayed.replayed = true;
        Ok(Some(replayed))
    }

    fn submit(&self, request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
        let mut st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let key = (
            request.project_alias.clone(),
            request.idempotency_key.clone(),
        );
        let intent = digest_json(&json!({
            "project_alias": request.project_alias,
            "base_revision": request.base_revision,
            "mode": request.mode,
            "agent_profile": request.agent_profile,
            "prompt": request.prompt,
            "acceptance_criteria": request.acceptance_criteria,
            "task_kind": request.task_kind,
        }));
        if let Some((saved, outcome)) = st.submit_receipts.get(&key) {
            if saved != &intent {
                return Err(WorkError::rejected(409, "idempotency_conflict"));
            }
            let mut replayed = outcome.clone();
            replayed.replayed = true;
            return Ok(replayed);
        }
        let task_id = Self::alloc_uuid(&mut st);
        let correlation_id = Self::alloc_uuid(&mut st);
        let receipt_id = Self::alloc_uuid(&mut st);
        let event_id = Self::alloc_uuid(&mut st);
        let summary = TaskSummary {
            task_id,
            correlation_id,
            project_alias: request.project_alias.clone(),
            base_revision: request.base_revision.clone(),
            mode: request.mode.clone(),
            agent_profile: request.agent_profile.clone(),
            recipe_digest: request.recipe_digest.clone(),
            status: "queued".into(),
            revision: 1,
            created_at: "2026-12-05T00:00:00Z".into(),
            title: None,
            task_kind: request.task_kind.clone(),
            defect: request.defect.clone(),
            filed_defects: vec![],
            workflow_required: Some(request.workflow_snapshot.is_some()),
            workflow_phase: Some(request.mode.clone()),
            updated_at: Some("2026-12-05T00:00:00Z".into()),
            workflow_enabled: Some(true),
            delivery: None,
            retry_event: None,
        };
        let tkey = (request.project_alias.clone(), task_id);
        st.tasks.insert(
            tkey.clone(),
            TaskView {
                summary: summary.clone(),
                projection: json!({"status": "queued", "revision": 1}),
            },
        );
        st.events.insert(
            tkey,
            vec![EventView {
                event_id,
                correlation_id,
                public: json!({"status": "queued"}),
                sequence: 1,
                kind: EventKind::Queued,
                actor: Some(request.actor.clone()),
                cause: None,
                payload: json!({"mode": request.mode}),
                created_at: "2026-12-05T00:00:00Z".into(),
            }],
        );
        let outcome = ControlOutcome {
            receipt_id,
            task: summary,
            replayed: false,
            recorded_receipt: None,
        };
        st.submit_receipts.insert(key, (intent, outcome.clone()));
        Ok(outcome)
    }

    fn cancel(&self, request: &CancelRequest) -> Result<ControlOutcome, WorkError> {
        let intent = digest_json(&json!({
            "project_alias": request.project_alias,
            "task_id": request.task_id.to_string(),
            "expected_revision": request.expected_revision,
        }));
        self.mutate_task(
            "cancel",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |_| Ok((EventKind::CancelRequested, "cancel_requested")),
        )
    }

    fn accept(&self, request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        let intent = digest_json(&json!({
            "project_alias": request.project_alias,
            "task_id": request.task_id.to_string(),
            "expected_revision": request.expected_revision,
            "review_note": request.review_note,
        }));
        self.mutate_task(
            "accept",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |_| Ok((EventKind::Completed, "completed")),
        )
    }

    fn resume(&self, request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        let intent = control_replay::resume(request).intent_digest;
        self.mutate_task(
            "resume",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |view| {
                view.summary.agent_profile = request.agent_profile.clone();
                view.summary.recipe_digest = request.recipe_digest.clone();
                Ok((EventKind::Resumed, "resumed"))
            },
        )
    }

    fn policy_identity(
        &self,
        project_alias: &str,
        kind: &str,
        snapshot: &Value,
    ) -> Result<PolicyIdentity, WorkError> {
        let mut st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let key = (project_alias.to_string(), kind.to_string());
        let identity = PolicyIdentity {
            kind: kind.to_string(),
            digest: digest_json(snapshot),
        };
        st.policies.insert(key, identity.clone());
        Ok(identity)
    }

    fn policy_drifted(&self, workflow_id: Uuid, _snapshot: &Value) -> Result<bool, WorkError> {
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        Ok(st.drifted_workflows.contains(&workflow_id))
    }
}

impl WorkDecisionPort for MemoryWorkPorts {
    fn plan_decide(&self, request: &PlanDecideRequest) -> Result<ControlOutcome, WorkError> {
        let intent = control_replay::plan(request).intent_digest;
        self.mutate_task(
            "plan_decide",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |view| match request.decision {
                PlanDecision::Resume => {
                    view.summary.mode = "implement".into();
                    Ok((EventKind::Resumed, "queued"))
                }
                PlanDecision::Revise => {
                    view.summary.mode = "plan".into();
                    Ok((EventKind::Resumed, "queued"))
                }
                PlanDecision::Cancel => Ok((EventKind::Cancelled, "cancelled")),
            },
        )
    }

    fn review_decide(&self, request: &ReviewDecideRequest) -> Result<ControlOutcome, WorkError> {
        let intent = control_replay::review(request).intent_digest;
        self.mutate_task(
            "review_decide",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |view| match request.decision {
                ReviewDecision::Approve => {
                    view.summary.mode = "implement".into();
                    Ok((EventKind::Resumed, "queued"))
                }
                ReviewDecision::Repair => {
                    view.summary.mode = "implement".into();
                    Ok((EventKind::Resumed, "queued"))
                }
                ReviewDecision::Escalate => Ok((EventKind::NeedsReconcile, "needs_reconcile")),
                ReviewDecision::RetryInfrastructure => Ok((EventKind::Queued, "queued")),
                ReviewDecision::Cancel => Ok((EventKind::Cancelled, "cancelled")),
            },
        )
    }

    fn handoff_author(
        &self,
        request: &HandoffRequest,
        authority: &HandoffAuthority,
    ) -> Result<ControlOutcome, WorkError> {
        if !authority.matches("forge-coordinator") {
            return Err(WorkError::rejected(403, "denied"));
        }
        let st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let summary = st
            .tasks
            .values()
            .next()
            .map(|v| v.summary.clone())
            .ok_or_else(|| WorkError::not_found("task"))?;
        let mut updated = summary;
        updated.agent_profile = request.target_profile.clone();
        updated.recipe_digest = request.recipe_digest.clone();
        Ok(ControlOutcome {
            receipt_id: Uuid::from_u128(0xdead_beef),
            task: updated,
            replayed: false,
            recorded_receipt: None,
        })
    }

    fn repair(&self, request: &RepairRequest) -> Result<ControlOutcome, WorkError> {
        let intent = control_replay::repair(request).intent_digest;
        self.mutate_task(
            "repair",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |view| {
                view.summary.mode = "implement".into();
                Ok((EventKind::Queued, "queued"))
            },
        )
    }

    fn publication_retry(
        &self,
        request: &PublicationRetryRequest,
    ) -> Result<ControlOutcome, WorkError> {
        let intent = digest_json(&json!({
            "project_alias": request.project_alias,
            "task_id": request.task_id.to_string(),
            "publication_id": request.publication_id.to_string(),
            "expected_revision": request.expected_revision,
        }));
        self.mutate_task(
            "publication_retry",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |_| Ok((EventKind::Queued, "queued")),
        )
    }

    fn approve_external_plan_override(
        &self,
        request: &ExternalOverrideRequest,
    ) -> Result<ControlOutcome, WorkError> {
        let intent = digest_json(&json!({
            "project_alias": request.project_alias,
            "workflow_id": request.workflow_id.to_string(),
            "task_id": request.task_id.to_string(),
            "expected_revision": request.expected_revision,
        }));
        self.mutate_task(
            "approve_external_plan_override",
            &request.project_alias,
            request.task_id,
            &request.idempotency_key,
            request.expected_revision,
            intent,
            |_| Ok((EventKind::Resumed, "resumed")),
        )
    }

    fn recover_external_review_infrastructure(
        &self,
        request: &ExternalRecoveryRequest,
    ) -> Result<ControlOutcome, WorkError> {
        let mut st = self.state.lock().unwrap();
        Self::check_err(&st)?;
        let summary = st
            .tasks
            .values()
            .find(|v| v.summary.project_alias == request.project_alias)
            .map(|v| v.summary.clone())
            .ok_or_else(|| WorkError::not_found("task"))?;
        let receipt_id = Self::alloc_uuid(&mut st);
        Ok(ControlOutcome {
            receipt_id,
            task: summary,
            replayed: false,
            recorded_receipt: None,
        })
    }
}
