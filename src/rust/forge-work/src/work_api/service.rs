use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use forge_core::bridge::{Bridge, DispatchError};
use forge_core::ingress::{Envelope, Header, Payload};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::catalog::WorkCatalog;
use crate::decision_requests::{
    PlanDecideRequest, PublicationRetryRequest, RepairRequest, ReviewDecideRequest, ReviewDecision,
};
use crate::pinned_recipe::PinnedRecipe;
use crate::port_admission::WorkAdmissionPort;
use crate::port_decision::WorkDecisionPort;
use crate::port_read::WorkReadPort;
use crate::work_actors::{Actor, ActorKind, Cause};
use crate::work_config::{rejected_reason, WorkApiConfig};
use crate::work_error::WorkError;
use crate::work_payload::{route_key, WorkPayload};
use crate::work_requests::{
    AcceptRequest, CancelRequest, PlanDecision, ResumeRequest, SubmitRequest,
};
use crate::work_response::{WorkContext, WorkResponse};
use crate::work_types::ControlOutcome;

use super::*;

// ---------------------------------------------------------------------

/// The catalog read model (WorkStore.catalog): the host builds it
/// over the work store plus the API config projection.
pub trait WorkCatalogPort {
    fn catalog(&self, config: &WorkApiConfig) -> Result<Value, WorkError>;
    fn catalog_options(
        &self,
        config: &WorkApiConfig,
        _workflow_options: bool,
    ) -> Result<Value, WorkError> {
        self.catalog(config)
    }
}

/// The external workflow control surface (work_external_workflow):
/// cancel first-dibs and the manual-control guard.
pub trait ExternalControlPort {
    fn cancel(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        idempotency_key: &str,
        actor: &Actor,
    ) -> Result<Option<Value>, WorkError>;
    fn forbid_manual_control(&self, project_alias: &str, task_id: Uuid) -> Result<(), WorkError>;
}

/// The native owner-control surface (work_owner_control): resume
/// and review_decide first-dibs, returning wire receipt objects.
pub trait NativeControlPort {
    fn resume(&self, command: &WorkResume) -> Result<Option<Value>, WorkError>;
    fn review_decide(&self, command: &WorkReviewDecide) -> Result<Option<Value>, WorkError>;
}

/// The store's workflow policy identity lookup; absent on stores
/// without one (Python's getattr default is None).
pub trait PolicyIdentityPort {
    fn policy_identity(&self, project_alias: &str, kind: &str, snapshot: &Value) -> Option<Value>;
}

pub struct NoPolicyIdentity;

impl PolicyIdentityPort for NoPolicyIdentity {
    fn policy_identity(
        &self,
        _project_alias: &str,
        _kind: &str,
        _snapshot: &Value,
    ) -> Option<Value> {
        None
    }
}

// ---------------------------------------------------------------------
// The service
// ---------------------------------------------------------------------

use crate::work_service::WorkAdmissionPolicy;

pub struct WorkApiService {
    pub config: WorkApiConfig,
    read: Arc<dyn WorkReadPort + Send + Sync>,
    admission: Arc<dyn WorkAdmissionPort + Send + Sync>,
    decision: Arc<dyn WorkDecisionPort + Send + Sync>,
    catalog_port: Arc<dyn WorkCatalogPort + Send + Sync>,
    catalog: WorkCatalog,
    external: Option<Arc<dyn ExternalControlPort + Send + Sync>>,
    native_control: Option<Arc<dyn NativeControlPort + Send + Sync>>,
    policy_identity: Arc<dyn PolicyIdentityPort + Send + Sync>,
    pub admission_open: Arc<AtomicBool>,
}

impl WorkApiService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: WorkApiConfig,
        read: Arc<dyn WorkReadPort + Send + Sync>,
        admission: Arc<dyn WorkAdmissionPort + Send + Sync>,
        decision: Arc<dyn WorkDecisionPort + Send + Sync>,
        catalog_port: Arc<dyn WorkCatalogPort + Send + Sync>,
        catalog: WorkCatalog,
        external: Option<Arc<dyn ExternalControlPort + Send + Sync>>,
        native_control: Option<Arc<dyn NativeControlPort + Send + Sync>>,
        policy_identity: Arc<dyn PolicyIdentityPort + Send + Sync>,
    ) -> Result<Self, WorkError> {
        Ok(WorkApiService {
            config,
            read,
            admission,
            decision,
            catalog_port,
            catalog,
            external,
            native_control,
            policy_identity,
            admission_open: Arc::new(AtomicBool::new(true)),
        })
    }

    fn operator(&self) -> Actor {
        Actor::new(ActorKind::Operator, self.config.owner.clone())
    }

    fn require_project(&self, project_alias: &str) -> Result<(), WorkError> {
        if self
            .config
            .allowed_projects
            .iter()
            .any(|p| p == project_alias)
        {
            Ok(())
        } else {
            Err(WorkError::rejected(403, "denied"))
        }
    }

    fn call(&self, correlation: &str, payload: WorkPayload) -> Result<WorkResponse, WorkError> {
        let route = route_key(payload.kind())?;
        let header = Header::new(route, correlation).map_err(|_| invalid_request())?;
        let context = WorkContext::new(
            &*self.read,
            &*self.admission,
            &*self.decision,
            &self.catalog,
            self.admission_open
                .load(std::sync::atomic::Ordering::SeqCst),
        );
        // The exported work_bridge() is typed at WorkContext<'static>;
        // the registry is rebuilt per call so the context can borrow
        // this service's ports (the handlers are stateless closures).
        let mut builder: forge_core::bridge::RegistryBuilder<
            '_,
            WorkPayload,
            WorkContext<'_>,
            WorkResponse,
            WorkError,
        > = forge_core::bridge::RegistryBuilder::new();
        crate::routes_read::register_reads(&mut builder)?;
        crate::routes_admission::register_admission(&mut builder)?;
        crate::routes_decision::register_decision(&mut builder)?;
        let bridge = Bridge::new(builder.freeze(), WorkAdmissionPolicy);
        bridge
            .dispatch(Envelope::new(header, payload), &context)
            .map(|response| response.payload)
            .map_err(|error| match error {
                DispatchError::Handler(error) => error,
                DispatchError::Admission(_) => unavailable(),
                DispatchError::UnknownRoute(_) => WorkError::rejected(404, "not_found"),
                DispatchError::PayloadMismatch(_) => WorkError::rejected(500, "payload_mismatch"),
            })
    }

    fn replay_control(
        &self,
        correlation: &str,
        request: crate::control_replay::ControlReplayRequest,
    ) -> Result<Option<ControlOutcome>, WorkError> {
        match self.call(correlation, WorkPayload::ControlReplay(request))? {
            WorkResponse::Replay(outcome) => Ok(outcome),
            _ => Err(unavailable()),
        }
    }

    fn external_guard(&self, project_alias: &str, task_id: Uuid) -> Result<(), WorkError> {
        match &self.external {
            Some(external) => external.forbid_manual_control(project_alias, task_id),
            None => Ok(()),
        }
    }

    /// Python's submit-time recipe closure semantics, resolved
    /// eagerly (see the module note).
    fn resolve_for_submit(&self, command: &WorkSubmit) -> Result<PinnedRecipe, WorkError> {
        let profile = self
            .config
            .profile(&command.agent_profile)
            .expect("profile checked by caller");
        if !profile.execution_enabled {
            return Err(rejected_reason(403, "denied", "profile_disabled"));
        }
        if profile.is_external()
            && (!SUBMIT_EXTERNAL_MODES.contains(&command.mode.as_str()) || command.auto_repair)
        {
            return Err(rejected_reason(403, "denied", "profile_mode_not_allowed"));
        }
        self.config
            .resolve_recipe(&command.agent_profile, &command.mode)
            .ok_or_else(unavailable)
    }

    /// The shared 403-denied recipe guard for resume/plan/review/
    /// repair: profile must exist, be enabled and be native.
    fn resolve_guarded(&self, agent_profile: &str, mode: &str) -> Result<PinnedRecipe, WorkError> {
        let denied = || WorkError::rejected(403, "denied");
        if !self
            .config
            .allowed_modes
            .iter()
            .any(|allowed| allowed == mode)
        {
            return Err(denied());
        }
        let profile = self.config.profile(agent_profile).ok_or_else(denied)?;
        if !profile.execution_enabled || profile.is_external() {
            return Err(denied());
        }
        self.config
            .resolve_recipe(agent_profile, mode)
            .ok_or_else(unavailable)
    }

    pub fn dispatch(
        &self,
        route: WorkDestination,
        correlation: &str,
        command: WorkCommand,
        delivery_version: Option<i64>,
    ) -> Result<(u16, Value), WorkError> {
        match (route, command) {
            (WorkDestination::Catalog, WorkCommand::Catalog) => {
                let data = self.catalog_port.catalog(&self.config)?;
                Ok((200, envelope("work_catalog", correlation, data)))
            }
            (WorkDestination::Catalog, WorkCommand::CatalogWithWorkflowOptions) => {
                let data = self.catalog_port.catalog_options(&self.config, true)?;
                Ok((200, envelope("work_catalog", correlation, data)))
            }
            (WorkDestination::Submit, WorkCommand::Submit(command)) => {
                self.submit(correlation, &command)
            }
            (
                WorkDestination::Get,
                WorkCommand::Get {
                    project_alias,
                    task_id,
                },
            ) => {
                self.require_project(&project_alias)?;
                match self.call(
                    correlation,
                    WorkPayload::Get {
                        project_alias,
                        task_id,
                    },
                )? {
                    WorkResponse::Task(view) => {
                        let mut task = summary_dict(&view.summary);
                        if let (Value::Object(task_map), Value::Object(projection)) =
                            (&mut task, &view.projection)
                        {
                            for (key, value) in projection {
                                task_map.insert(key.clone(), value.clone());
                            }
                        }
                        Ok((
                            200,
                            envelope("work_opened", correlation, json!({"task": task})),
                        ))
                    }
                    _ => Err(unavailable()),
                }
            }
            (
                WorkDestination::List,
                WorkCommand::List {
                    project_alias,
                    status_filter,
                    limit,
                    cursor,
                    task_kind_filter,
                },
            ) => {
                self.require_project(&project_alias)?;
                let delivery_visible = if self.config.delivery_enabled {
                    delivery_version == Some(1)
                } else {
                    true
                };
                match self.call(
                    correlation,
                    WorkPayload::List {
                        project_alias: project_alias.clone(),
                        status_filter,
                        limit,
                        cursor_task_id: cursor,
                        delivery_visible,
                        task_kind_filter,
                    },
                )? {
                    WorkResponse::Tasks(page) => {
                        let tasks: Vec<Value> = page.items.iter().map(list_summary_dict).collect();
                        let mut payload = json!({"project_alias":project_alias,"tasks":tasks,"next_cursor":page.next_cursor.map(|c|c.to_string())});
                        if let Some(counts) = page.scope_counts {
                            payload["scope_counts"] = counts.to_value();
                        }
                        Ok((200, envelope("work_listed", correlation, payload)))
                    }
                    _ => Err(unavailable()),
                }
            }
            (
                WorkDestination::Events,
                WorkCommand::Events {
                    project_alias,
                    task_id,
                    after_sequence,
                    limit,
                },
            ) => {
                self.require_project(&project_alias)?;
                match self.call(
                    correlation,
                    WorkPayload::Events {
                        project_alias: project_alias.clone(),
                        task_id,
                        after_sequence,
                        limit,
                    },
                )? {
                    WorkResponse::Events(page) => {
                        let events: Vec<Value> = page.items.iter().map(event_dict).collect();
                        Ok((
                            200,
                            envelope(
                                "work_events",
                                correlation,
                                json!({
                                    "project_alias": project_alias,
                                    "task_id": task_id.to_string(),
                                    "events": events,
                                    "status": page.status,
                                    "revision": page.revision,
                                    "next_sequence": page.next_after,
                                }),
                            ),
                        ))
                    }
                    _ => Err(unavailable()),
                }
            }
            (WorkDestination::Cancel, WorkCommand::Cancel(command)) => {
                self.require_project(&command.project_alias)?;
                if let Some(external) = &self.external {
                    if let Some(receipt) = external.cancel(
                        &command.project_alias,
                        command.task_id,
                        command.expected_revision,
                        &command.idempotency_key,
                        &self.operator(),
                    )? {
                        return Ok((
                            200,
                            envelope(
                                "work_cancel_recorded",
                                correlation,
                                restrict_receipt(
                                    &receipt,
                                    &[
                                        "project_alias",
                                        "task_id",
                                        "base_revision",
                                        "revision",
                                        "status",
                                    ],
                                ),
                            ),
                        ));
                    }
                }
                match self.call(
                    correlation,
                    WorkPayload::Cancel(CancelRequest {
                        project_alias: command.project_alias.clone(),
                        task_id: command.task_id,
                        expected_revision: command.expected_revision,
                        idempotency_key: command.idempotency_key.clone(),
                        actor: self.operator(),
                        cause: Some(Cause::OperatorRequest),
                    }),
                )? {
                    WorkResponse::Control(outcome) => Ok((
                        200,
                        envelope(
                            "work_cancel_recorded",
                            correlation,
                            receipt_dict(&outcome, command.expected_revision, false)?,
                        ),
                    )),
                    _ => Err(unavailable()),
                }
            }
            (
                WorkDestination::Result,
                WorkCommand::Result {
                    project_alias,
                    task_id,
                    attempt_id,
                    cursor,
                    limit_bytes,
                },
            ) => {
                self.require_project(&project_alias)?;
                match self.call(
                    correlation,
                    WorkPayload::Result {
                        project_alias: project_alias.clone(),
                        task_id,
                        attempt_id,
                        cursor,
                        limit_bytes,
                    },
                )? {
                    WorkResponse::Result(chunk) => Ok((
                        200,
                        envelope(
                            "work_result_page",
                            correlation,
                            json!({
                                "project_alias": project_alias,
                                "task_id": task_id.to_string(),
                                "attempt_id": attempt_id.to_string(),
                                "result_digest":chunk.result_digest,
                                "content": chunk.content,
                                "offset_bytes":chunk.offset_bytes,
                                "total_bytes":chunk.total_bytes,
                                "next_cursor": chunk.next_cursor,
                                "complete": chunk.next_cursor.is_none(),
                            }),
                        ),
                    )),
                    _ => Err(unavailable()),
                }
            }
            (WorkDestination::Accept, WorkCommand::Accept(command)) => {
                self.require_project(&command.project_alias)?;
                self.external_guard(&command.project_alias, command.task_id)?;
                match self.call(
                    correlation,
                    WorkPayload::Accept(AcceptRequest {
                        project_alias: command.project_alias.clone(),
                        task_id: command.task_id,
                        expected_revision: command.expected_revision,
                        idempotency_key: command.idempotency_key.clone(),
                        review_note: command.review_note.clone(),
                        actor: self.operator(),
                    }),
                )? {
                    WorkResponse::Control(outcome) => Ok((
                        200,
                        envelope(
                            "work_accepted",
                            correlation,
                            receipt_dict(&outcome, command.expected_revision, false)?,
                        ),
                    )),
                    _ => Err(unavailable()),
                }
            }
            (WorkDestination::Resume, WorkCommand::Resume(command)) => {
                self.resume(correlation, &command)
            }
            (WorkDestination::PlanDecide, WorkCommand::PlanDecide(command)) => {
                self.plan_decide(correlation, &command)
            }
            (WorkDestination::ReviewDecide, WorkCommand::ReviewDecide(command)) => {
                self.review_decide(correlation, &command)
            }
            (WorkDestination::Repair, WorkCommand::Repair(command)) => {
                self.require_project(&command.project_alias)?;
                self.external_guard(&command.project_alias, command.task_id)?;
                if !self.config.allowed_modes.iter().any(|m| m == "implement")
                    || self.config.profile(&command.agent_profile).is_none()
                {
                    return Err(WorkError::rejected(403, "denied"));
                }
                let mut request = RepairRequest {
                    project_alias: command.project_alias.clone(),
                    task_id: command.task_id,
                    expected_revision: command.expected_revision,
                    idempotency_key: command.idempotency_key.clone(),
                    note: command.note.clone(),
                    candidate_commit: command.candidate_commit.clone(),
                    agent_profile: command.agent_profile.clone(),
                    findings: command.findings.clone(),
                    recipe_digest: None,
                    actor: self.operator(),
                };
                if let Some(outcome) =
                    self.replay_control(correlation, crate::control_replay::repair(&request))?
                {
                    return respond_repair(correlation, &command, &outcome);
                }
                let recipe = self.resolve_guarded(&command.agent_profile, "implement")?;
                request.recipe_digest = Some(recipe.digest);
                match self.call(correlation, WorkPayload::Repair(request))? {
                    WorkResponse::Control(outcome) => {
                        respond_repair(correlation, &command, &outcome)
                    }
                    _ => Err(unavailable()),
                }
            }
            (WorkDestination::PublicationRetry, WorkCommand::PublicationRetry(command)) => {
                self.require_project(&command.project_alias)?;
                match self.call(
                    correlation,
                    WorkPayload::PublicationRetry(PublicationRetryRequest {
                        project_alias: command.project_alias.clone(),
                        task_id: command.task_id,
                        expected_revision: command.expected_revision,
                        idempotency_key: command.idempotency_key.clone(),
                        note: command.note.clone(),
                        publication_id: command.publication_id,
                        candidate_commit: command.candidate_commit.clone(),
                        actor: self.operator(),
                    }),
                )? {
                    WorkResponse::Control(outcome) => Ok((
                        202,
                        envelope("work_publication_retry_queued", correlation, {
                            let mut value = receipt_with_extras(
                                &outcome,
                                command.expected_revision,
                                &["publication_id"],
                            )?;
                            if value.get("publication_id").is_none() {
                                value["publication_id"] = json!(command.publication_id.to_string());
                            }
                            value
                        }),
                    )),
                    _ => Err(unavailable()),
                }
            }
            (
                WorkDestination::CicdStageLog,
                WorkCommand::CicdStageLog {
                    project_alias,
                    task_id,
                    correlation_id,
                    action_id,
                    stage_id,
                    view,
                    cursor,
                    limit_bytes,
                },
            ) => {
                self.require_project(&project_alias)?;
                match self.call(
                    correlation,
                    WorkPayload::CicdStageLog {
                        project_alias: project_alias.clone(),
                        task_id,
                        correlation_id,
                        action_id,
                        stage_id,
                        view,
                        cursor_token: cursor,
                        delivery_enabled: self.config.delivery_enabled,
                        limit_bytes,
                    },
                )? {
                    WorkResponse::StageLog(view) => Ok((
                        200,
                        envelope(
                            "work_cicd_stage_log_page",
                            correlation,
                            json!({
                                "project_alias":view.project_alias,"task_id":view.task_id.to_string(),"correlation_id":view.correlation_id.to_string(),"action_id":view.action_id.to_string(),
                                "stage_id": view.stage_id,"view":view.view,
                                "content": view.content,"truncated":view.truncated,"total_bytes":view.total_bytes,"byte_offset":view.byte_offset,
                                "next_cursor": view.next_cursor,"prev_cursor":view.prev_cursor,
                                "tests_passed":view.tests_passed,"tests_failed":view.tests_failed,"tests_skipped":view.tests_skipped,"test_cases":view.test_cases,"error_excerpt":view.error_excerpt,
                            }),
                        ),
                    )),
                    _ => Err(unavailable()),
                }
            }
            _ => Err(invalid_request()),
        }
    }

    fn submit(&self, correlation: &str, command: &WorkSubmit) -> Result<(u16, Value), WorkError> {
        self.require_project(&command.project_alias)?;
        if !self.config.allowed_modes.iter().any(|m| m == &command.mode) {
            return Err(rejected_reason(403, "denied", "mode_not_granted"));
        }
        if self.config.profile(&command.agent_profile).is_none() {
            return Err(rejected_reason(403, "denied", "profile_not_granted"));
        }
        let actor = if command.auto_repair {
            Actor::new(ActorKind::Coordinator, "forge-coordinator")
        } else {
            self.operator()
        };
        let mut request = SubmitRequest {
            workflow_policy_id: command.workflow_policy_id,
            delivery_admission: command.delivery_admission.clone(),
            project_alias: command.project_alias.clone(),
            base_revision: command.base_revision.clone(),
            mode: command.mode.clone(),
            agent_profile: command.agent_profile.clone(),
            recipe_digest: String::new(),
            prompt: command.prompt.clone(),
            acceptance_criteria: command.acceptance_criteria.clone(),
            idempotency_key: command.idempotency_key.clone(),
            auto_repair: command.auto_repair,
            workflow_policy_digest: command.workflow_policy_digest.clone(),
            workflow_snapshot: None,
            actor,
            task_kind: command.task_kind.clone(),
            defect: command.defect.clone(),
        };
        match self.call(correlation, WorkPayload::SubmitReplay(request.clone()))? {
            WorkResponse::Replay(Some(outcome)) => {
                return submitted_response(correlation, &outcome)
            }
            WorkResponse::Replay(None) => {}
            _ => return Err(unavailable()),
        }
        let recipe = self.resolve_for_submit(command)?;
        let repair_config = command
            .delivery_admission
            .as_ref()
            .map(|_| {
                self.config.delivery_submission_config(
                    &command.project_alias,
                    &command.agent_profile,
                    command.workflow_policy_digest.as_deref(),
                )
            })
            .transpose()?;
        let selected_config = repair_config.as_ref().unwrap_or(&self.config);
        let snapshot = selected_config.workflow_snapshot(
            &command.project_alias,
            &command.mode,
            &command.agent_profile,
            command.workflow_policy_digest.as_deref(),
            command.workflow_policy_id,
            &|project, kind, snapshot| {
                self.policy_identity
                    .policy_identity(project, kind, snapshot)
            },
        )?;
        request.recipe_digest = recipe.digest;
        request.workflow_snapshot = snapshot;
        match self.call(correlation, WorkPayload::Submit(request))? {
            WorkResponse::Control(outcome) => submitted_response(correlation, &outcome),
            _ => Err(unavailable()),
        }
    }

    fn resume(&self, correlation: &str, command: &WorkResume) -> Result<(u16, Value), WorkError> {
        self.require_project(&command.project_alias)?;
        self.external_guard(&command.project_alias, command.task_id)?;
        if let Some(native) = &self.native_control {
            if let Some(receipt) = native.resume(command)? {
                return Ok((
                    202,
                    envelope(
                        "work_resumed",
                        correlation,
                        recorded_receipt(
                            &receipt,
                            (&command.project_alias, command.task_id),
                            Some(command.expected_revision),
                            true,
                        )?,
                    ),
                ));
            }
        }
        if self.config.profile(&command.agent_profile).is_none() {
            return Err(WorkError::rejected(403, "denied"));
        }
        // Python's store resolves the recipe for the task's current
        // mode inside its transaction; the adapter reads the task
        // first (the revision fence inside the store still decides).
        let mut request = ResumeRequest {
            project_alias: command.project_alias.clone(),
            task_id: command.task_id,
            expected_revision: command.expected_revision,
            idempotency_key: command.idempotency_key.clone(),
            agent_profile: command.agent_profile.clone(),
            reconciliation_receipt_id: command.reconciliation_receipt_id,
            note: command.note.clone(),
            allowed_modes: self.config.allowed_modes.clone(),
            recipe_digest: String::new(),
            actor: self.operator(),
        };
        if let Some(outcome) =
            self.replay_control(correlation, crate::control_replay::resume(&request))?
        {
            return respond_resume(correlation, command, &outcome);
        }
        let mode = self
            .read
            .get(&command.project_alias, command.task_id)?
            .summary
            .mode;
        let recipe = self.resolve_guarded(&command.agent_profile, &mode)?;
        request.recipe_digest = recipe.digest;
        match self.call(correlation, WorkPayload::Resume(request))? {
            WorkResponse::Control(outcome) => respond_resume(correlation, command, &outcome),
            _ => Err(unavailable()),
        }
    }

    fn plan_decide(
        &self,
        correlation: &str,
        command: &WorkPlanDecide,
    ) -> Result<(u16, Value), WorkError> {
        self.require_project(&command.project_alias)?;
        self.external_guard(&command.project_alias, command.task_id)?;
        let decision = match command.decision.as_str() {
            "resume" => PlanDecision::Resume,
            "revise" => PlanDecision::Revise,
            _ => PlanDecision::Cancel,
        };
        let actor = if command.auto_repair {
            Actor::new(ActorKind::Coordinator, "forge-coordinator")
        } else {
            self.operator()
        };
        let mut request = PlanDecideRequest {
            project_alias: command.project_alias.clone(),
            task_id: command.task_id,
            expected_revision: command.expected_revision,
            plan_attempt_id: command.plan_attempt_id,
            plan_sha256: command.plan_sha256.clone(),
            decision,
            agent_profile: command.agent_profile.clone(),
            note: command.note.clone(),
            idempotency_key: command.idempotency_key.clone(),
            recipe_digest: String::new(),
            auto_repair: command.auto_repair,
            actor,
            cause: None,
        };
        if let Some(outcome) =
            self.replay_control(correlation, crate::control_replay::plan(&request))?
        {
            return respond_plan(correlation, command, &outcome);
        }
        let recipe_digest = if command.decision == "cancel" {
            String::new()
        } else {
            let mode = if command.decision == "resume" {
                "implement"
            } else {
                "plan"
            };
            if !self.config.allowed_modes.iter().any(|m| m == mode) {
                return Err(WorkError::rejected(403, "denied"));
            }
            self.resolve_guarded(&command.agent_profile, mode)?.digest
        };
        request.recipe_digest = recipe_digest;
        match self.call(correlation, WorkPayload::PlanDecide(request))? {
            WorkResponse::Control(outcome) => respond_plan(correlation, command, &outcome),
            _ => Err(unavailable()),
        }
    }

    fn review_decide(
        &self,
        correlation: &str,
        command: &WorkReviewDecide,
    ) -> Result<(u16, Value), WorkError> {
        self.require_project(&command.project_alias)?;
        self.external_guard(&command.project_alias, command.task_id)?;
        if let Some(native) = &self.native_control {
            if let Some(receipt) = native.review_decide(command)? {
                let mut value = recorded_receipt(
                    &receipt,
                    (&command.project_alias, command.task_id),
                    Some(command.expected_revision),
                    false,
                )?;
                append_receipt_extras(&mut value, &receipt, &["review_id", "repair_task_id"])?;
                if value["review_id"].as_str().is_none() {
                    return Err(unavailable());
                }
                return Ok((202, envelope("work_review_decided", correlation, value)));
            }
        }
        let decision = match command.decision.as_str() {
            "approve" => ReviewDecision::Approve,
            "repair" => ReviewDecision::Repair,
            "escalate" => ReviewDecision::Escalate,
            "retry_infrastructure" => ReviewDecision::RetryInfrastructure,
            _ => ReviewDecision::Cancel,
        };
        let mut request = ReviewDecideRequest {
            project_alias: command.project_alias.clone(),
            task_id: command.task_id,
            expected_revision: command.expected_revision,
            review_id: command.review_id,
            decision,
            agent_profile: Some(command.agent_profile.clone()),
            note: command.note.clone(),
            idempotency_key: command.idempotency_key.clone(),
            findings: command.findings.clone(),
            verified_finding_ids: command.verified_finding_ids.clone(),
            recipe_digest: None,
            actor: self.operator(),
        };
        if let Some(outcome) =
            self.replay_control(correlation, crate::control_replay::review(&request))?
        {
            return respond_review(correlation, command, &outcome);
        }
        // Both verdicts can queue implementation. Replay keeps its recorded identity.
        let recipe_digest = if matches!(decision, ReviewDecision::Approve | ReviewDecision::Repair)
        {
            Some(
                self.resolve_guarded(&command.agent_profile, "implement")?
                    .digest,
            )
        } else {
            None
        };
        request.recipe_digest = recipe_digest;
        match self.call(correlation, WorkPayload::ReviewDecide(request))? {
            WorkResponse::Control(outcome) => respond_review(correlation, command, &outcome),
            _ => Err(unavailable()),
        }
    }
}
