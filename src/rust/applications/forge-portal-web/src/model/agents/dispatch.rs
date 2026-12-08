use super::cards::{draft_text, rekey};
use super::cicd;
use super::state::{Agents, Direction, Pane, USAGE_PAGE};
use crate::{protocol::*, UiError};

impl Agents {
    pub fn dispatch(
        &mut self,
        event: UiEvent,
        id: String,
        aux: String,
        work: bool,
        usage: bool,
        effects: &mut Vec<UiEffect>,
    ) -> Result<(), UiError> {
        if self.blocks_manual_event(&event) {
            return Ok(());
        }
        if let UiEvent::SendAgentTask { idempotency_key }
        | UiEvent::CancelAgentTask { idempotency_key }
        | UiEvent::AcceptAgentTask { idempotency_key }
        | UiEvent::ResumeAgentTask { idempotency_key }
        | UiEvent::DecideAgentPlan {
            idempotency_key, ..
        }
        | UiEvent::DecideAgentReview {
            idempotency_key, ..
        }
        | UiEvent::RepairAgentTask {
            idempotency_key, ..
        }
        | UiEvent::RetryAgentPublication {
            idempotency_key, ..
        } = &event
        {
            if !valid_work_name(idempotency_key, 128) {
                return Err(UiError::InvalidAction);
            }
        }
        match event {
            UiEvent::TickAgentTime { watch } => {
                if self.active && self.clock_watch.as_ref() == Some(&watch) {
                    self.clock_watch = Some(id.clone());
                    effects.push(UiEffect::AgentsClock { watch: id.clone() });
                    if work
                        && self.pending.is_none()
                        && self.retry.is_none()
                        && self
                            .catalog
                            .as_ref()
                            .is_some_and(|c| c.mcp_presence.is_some())
                        && self.now_ms.saturating_sub(self.presence_refresh_ms) >= 60_000
                    {
                        self.presence_refresh_ms = self.now_ms;
                        self.presence_refresh_id = Some(id.clone());
                        self.request(
                            WorkRequest::WorkCatalog {
                                request_id: id,
                                workflow_options_version: Some(1),
                            },
                            effects,
                        );
                    }
                }
            }
            UiEvent::Work(response) => self.complete_work(response, id, aux, effects),
            UiEvent::Usage(response) => self.complete_usage(response, id, effects),
            UiEvent::PollAgents { watch } => {
                if !self.active || self.watch.as_ref() != Some(&watch) {
                    return Ok(());
                }
                self.watch = None;
                if work
                    && self.pending.is_none()
                    && (self.publication_processing()
                        || self.review_processing()
                        || self
                            .task
                            .as_ref()
                            .and_then(|t| t.delivery.as_ref())
                            .is_some_and(WorkDelivery::is_processing)
                        || self.workflow_processing())
                {
                    // Publication can advance without changing the task revision.
                    // Read its authoritative detail instead of waiting for task events.
                    self.get(id, effects);
                } else if work
                    && self.pending.is_none()
                    && self.task.as_ref().is_some_and(|t| {
                        t.status.is_processing() || !self.events_loaded || self.events_more
                    })
                {
                    self.request(
                        WorkRequest::WorkEvents {
                            request_id: id,
                            project_alias: self.project.clone(),
                            task_id: self.selected.clone().unwrap_or_default(),
                            after_sequence: self.event_sequence,
                            limit: 50,
                        },
                        effects,
                    );
                } else if work
                    && self.pending.is_none()
                    && self.pane == Pane::List
                    && self.processing()
                {
                    if self.project_delivery_processing() {
                        self.request(
                            WorkRequest::WorkCatalog {
                                request_id: id,
                                workflow_options_version: Some(1),
                            },
                            effects,
                        );
                    } else {
                        self.list(id, Direction::Current, effects);
                    }
                }
                if usage && (self.usage_waiting || self.processing()) {
                    self.usage_overview(aux, effects);
                }
            }
            _ if !self.active => {}
            UiEvent::RetryAgentRequest {} => {
                if self.pending.is_none() {
                    if let Some(request) = self.retry.take() {
                        self.request(rekey(request, id), effects);
                        self.status = "Checking the saved request…".into();
                    }
                }
            }
            _ if self.locked() => {
                self.status = "Finish checking the saved request before changing this task.".into();
                self.warning = true;
            }
            UiEvent::AgentsNewTask {} if work && self.assignment_catalog_ready() => {
                if self.task_scope != WorkListScope::Active {
                    self.tasks.clear();
                    self.list_loaded = false;
                    self.list_selected = None;
                }
                self.task_scope = WorkListScope::Active;
                self.list_cursor = None;
                self.list_next = None;
                self.list_history.clear();
                self.scope_counts = None;
                self.auto_repair = false;
                self.pending = None;
                self.choose_mode();
                self.selected = None;
                self.task = None;
                self.clear_progress();
                self.clear_result();
                self.pane = Pane::Compose;
                self.status = if self.workflow_policy().is_some() {
                    "New assignment. Plan review, implementation and required checks advance automatically."
                } else {
                    "New task. Work runs in the background; review the result before accepting."
                }
                .into();
            }
            UiEvent::AgentsBack {} => {
                self.pane = Pane::List;
                self.selected = None;
                self.task = None;
                self.clear_progress();
                self.watch = None;
                if work {
                    self.pending = None;
                    // A restored draft may be closed before its catalog reply.
                    // Keep bootstrap available for the next assignment.
                    if self.catalog.is_none() {
                        self.request(
                            WorkRequest::WorkCatalog {
                                request_id: id,
                                workflow_options_version: Some(1),
                            },
                            effects,
                        );
                    } else {
                        self.list(id, Direction::Current, effects);
                    }
                }
            }
            UiEvent::AgentsDiscardDraft {} => {
                self.prompt.clear();
                self.criteria.clear();
                self.review_note.clear();
                self.auto_repair = false;
                self.retry = None;
                self.pane = Pane::List;
                self.status = "Draft discarded.".into();
            }
            UiEvent::AgentsRefresh {} => {
                if work && self.pending.is_none() {
                    if self.pane == Pane::Reader && self.catalog.is_some() {
                        self.events_loaded = false;
                        self.get(id, effects);
                    } else {
                        self.request(
                            WorkRequest::WorkCatalog {
                                request_id: id,
                                workflow_options_version: Some(1),
                            },
                            effects,
                        );
                    }
                }
                if usage {
                    self.usage_overview(aux, effects);
                }
            }
            UiEvent::AgentsNext {} if work => self.list(id, Direction::Next, effects),
            UiEvent::AgentsPrevious {} if work => self.list(id, Direction::Previous, effects),
            UiEvent::SelectAgentTaskKind { value } if work && self.pane == Pane::List => {
                if self.pending.is_none() {
                    let kind = match value.as_str() {
                        "all" => Some(None),
                        "feature" => Some(Some(WorkTaskKind::Feature)),
                        "defect" => Some(Some(WorkTaskKind::Defect)),
                        _ => None,
                    };
                    if let Some(kind) = kind.filter(|kind| *kind != self.task_kind_filter) {
                        self.task_kind_filter = kind;
                        self.tasks.clear();
                        self.list_loaded = false;
                        self.list_selected = None;
                        self.list_cursor = None;
                        self.list_next = None;
                        self.list_history.clear();
                        self.list(id, Direction::Current, effects);
                    }
                }
            }
            UiEvent::SelectAgentTaskScope { value } if work && self.pane == Pane::List => {
                if self.pending.is_none() {
                    if let Some(scope) =
                        WorkListScope::parse(&value).filter(|scope| *scope != self.task_scope)
                    {
                        self.task_scope = scope;
                        self.tasks.clear();
                        self.list_loaded = false;
                        self.list_selected = None;
                        self.list_cursor = None;
                        self.list_next = None;
                        self.list_history.clear();
                        self.list(id, Direction::Current, effects);
                    }
                }
            }
            UiEvent::AgentHistoryFirst {
                task_id,
                correlation_id,
                after_sequence,
            } if work => {
                if self.history_action_valid(&task_id, &correlation_id, after_sequence) {
                    self.history_page(id, Direction::Current, 0, effects);
                }
            }
            UiEvent::AgentHistoryPrevious {
                task_id,
                correlation_id,
                after_sequence,
            } if work => {
                if self.history_action_valid(&task_id, &correlation_id, after_sequence) {
                    if let Some(cursor) = self.history_bookmarks.last().copied() {
                        self.history_page(id, Direction::Previous, cursor, effects);
                    }
                }
            }
            UiEvent::AgentHistoryNext {
                task_id,
                correlation_id,
                after_sequence,
            } if work => {
                if self.history_action_valid(&task_id, &correlation_id, after_sequence) {
                    if let Some(cursor) = self.history_next {
                        self.history_page(id, Direction::Next, cursor, effects);
                    }
                }
            }
            UiEvent::SelectAgentProject { value } => {
                if self
                    .catalog
                    .as_ref()
                    .is_some_and(|c| c.projects.iter().any(|p| p.alias == value))
                    && value != self.project
                {
                    self.project = value;
                    self.choose_mode();
                    self.pending = None;
                    self.pending_usage = None;
                    self.providers.clear();
                    self.tasks.clear();
                    self.list_loaded = false;
                    self.list_selected = None;
                    self.selected = None;
                    self.task = None;
                    self.clear_progress();
                    self.list_cursor = None;
                    self.list_next = None;
                    self.list_history.clear();
                    self.scope_counts = None;
                    self.clear_result();
                    if work {
                        self.list(id, Direction::Current, effects);
                    }
                    if usage {
                        self.usage_overview(aux, effects);
                    }
                }
            }
            UiEvent::SelectAgentProfile { value } => {
                if self
                    .catalog
                    .as_ref()
                    .is_some_and(|c| c.profiles.iter().any(|p| p.alias == value))
                {
                    self.profile = value;
                    self.choose_mode();
                }
            }
            UiEvent::SelectAgentMode { value } => {
                let mode = match value.as_str() {
                    "plan" => Some(WorkMode::Plan),
                    "review" => Some(WorkMode::Review),
                    "implement" => Some(WorkMode::Implement),
                    _ => None,
                };
                if mode.is_some_and(|m| self.profile().is_some_and(|p| p.modes.contains(&m))) {
                    self.mode = mode;
                }
            }
            UiEvent::SetAgentPrompt { value } => {
                if draft_text(&value, MAX_WORK_PROMPT_BYTES) {
                    self.prompt = value;
                } else {
                    return Err(UiError::Limit);
                }
            }
            UiEvent::SetAgentCriteria { value } => {
                if draft_text(&value, MAX_WORK_CRITERIA_BYTES) {
                    self.criteria = value;
                } else {
                    return Err(UiError::Limit);
                }
            }
            UiEvent::SetAgentReviewNote { value } => {
                if draft_text(&value, 2048) {
                    self.review_note = value;
                } else {
                    return Err(UiError::Limit);
                }
            }
            UiEvent::SendAgentTask { idempotency_key } if work => {
                if self.pending.is_none() && self.can_submit() {
                    let base_revision = self.base().unwrap_or_default().to_owned();
                    self.request(
                        WorkRequest::WorkSubmit {
                            defect_metadata_version: Some(1),
                            task_kind: WorkTaskKind::Feature,
                            defect: None,
                            request_id: id,
                            project_alias: self.project.clone(),
                            base_revision,
                            mode: self.mode.unwrap_or(WorkMode::Plan),
                            agent_profile: self.profile.clone(),
                            prompt: self.prompt.clone(),
                            acceptance_criteria: self.criteria.clone(),
                            idempotency_key,
                            auto_repair: self.workflow_policy().is_none()
                                && self.auto_repair
                                && self.mode == Some(WorkMode::Implement),
                            workflow_policy_digest: self
                                .workflow_policy()
                                .map(|p| p.policy_digest.clone()),
                            workflow_policy_id: self
                                .workflow_policy()
                                .and_then(|p| p.policy_id.clone()),
                        },
                        effects,
                    );
                    self.status = "Saving task…".into();
                }
            }
            UiEvent::OpenAgentTask { task_id } if work => {
                if self.tasks.iter().any(|t| t.task_id == task_id)
                    || self.task.as_ref().is_some_and(|task| {
                        task.defect.as_ref().is_some_and(|defect| {
                            defect.discovering_task_id.as_ref() == Some(&task_id)
                        }) || task
                            .filed_defects
                            .iter()
                            .any(|link| link.task_id == task_id)
                    })
                    || self
                        .task
                        .as_ref()
                        .and_then(|t| t.review.as_ref())
                        .is_some_and(|r| {
                            r.parent_task_id.as_ref() == Some(&task_id)
                                || r.repair_task_id.as_ref() == Some(&task_id)
                        })
                    || self
                        .task
                        .as_ref()
                        .and_then(|t| t.workflow.as_ref())
                        .and_then(|w| w.reviewer_task_id.as_ref())
                        == Some(&task_id)
                    || self
                        .history
                        .iter()
                        .filter_map(|e| e.workflow_progress.as_ref())
                        .any(|p| {
                            p.related_task_id.as_ref() == Some(&task_id)
                                && self
                                    .task
                                    .as_ref()
                                    .and_then(|t| t.workflow.as_ref())
                                    .is_some_and(|w| w.workflow_id == p.workflow_id)
                        })
                {
                    self.pending = None;
                    if self.pane == Pane::List {
                        self.list_selected = Some(task_id.clone());
                    }
                    self.selected = Some(task_id);
                    self.task = None;
                    self.clear_progress();
                    self.clear_result();
                    self.pane = Pane::Reader;
                    self.get(id, effects);
                }
            }
            UiEvent::CancelAgentTask { idempotency_key } if work => {
                if self.pending.is_none() {
                    if let Some(t) = self.task.as_ref().filter(|_| self.can_cancel()) {
                        self.request(
                            WorkRequest::WorkCancel {
                                request_id: id,
                                project_alias: self.project.clone(),
                                task_id: t.task_id.clone(),
                                expected_revision: t.revision,
                                idempotency_key,
                            },
                            effects,
                        );
                    }
                }
            }
            UiEvent::AcceptAgentTask { idempotency_key } if work => {
                if self.pending.is_none() && self.can_accept() {
                    let t = self.task.as_ref().expect("reviewable task");
                    self.request(
                        WorkRequest::WorkAccept {
                            request_id: id,
                            project_alias: self.project.clone(),
                            task_id: t.task_id.clone(),
                            expected_revision: t.revision,
                            idempotency_key,
                            review_note: self.review_note.clone(),
                        },
                        effects,
                    );
                }
            }
            UiEvent::DecideAgentPlan {
                task_id,
                expected_revision,
                plan_attempt_id,
                plan_sha256,
                decision,
                idempotency_key,
            } if work => {
                let current = self.task.as_ref().is_some_and(|t| {
                    t.task_id == task_id
                        && t.revision == expected_revision
                        && t.result.as_ref().is_some_and(|r| {
                            r.attempt_id == plan_attempt_id && r.sha256 == plan_sha256
                        })
                });
                if self.pending.is_none() && current && self.can_decide_plan(decision) {
                    let agent_profile = self
                        .task
                        .as_ref()
                        .expect("finished plan")
                        .agent_profile
                        .clone();
                    self.request(
                        WorkRequest::WorkPlanDecide {
                            request_id: id,
                            project_alias: self.project.clone(),
                            task_id,
                            expected_revision,
                            plan_attempt_id,
                            plan_sha256,
                            decision,
                            agent_profile,
                            idempotency_key,
                            note: self.review_note.clone(),
                            auto_repair: self.auto_repair && decision == WorkPlanDecision::Resume,
                        },
                        effects,
                    );
                    self.status = "Saving your plan decision…".into();
                }
            }
            UiEvent::ResumeAgentTask { idempotency_key } if work => {
                if self.pending.is_none() && self.can_resume() {
                    let t = self.task.as_ref().expect("stopped task");
                    self.request(
                        WorkRequest::WorkResume {
                            request_id: id,
                            project_alias: self.project.clone(),
                            task_id: t.task_id.clone(),
                            expected_revision: t.revision,
                            idempotency_key,
                            agent_profile: t.agent_profile.clone(),
                            reconciliation_receipt_id: t
                                .reconciliation_receipt_id
                                .clone()
                                .unwrap_or_default(),
                            note: self.review_note.clone(),
                        },
                        effects,
                    );
                }
            }
            UiEvent::SetAgentAutoRepair {
                value,
                task_id,
                expected_revision,
            } if work => {
                let current = match (task_id, expected_revision) {
                    (None, None) => {
                        self.pane == Pane::Compose && self.mode == Some(WorkMode::Implement)
                    }
                    (Some(task_id), Some(revision)) => {
                        self.finished_plan()
                            && self
                                .task
                                .as_ref()
                                .is_some_and(|t| t.task_id == task_id && t.revision == revision)
                    }
                    _ => false,
                };
                if self.pending.is_none() && current {
                    self.auto_repair = value;
                }
            }
            UiEvent::SetAgentFindingVerified {
                value,
                task_id,
                expected_revision,
                review_id,
                candidate_commit,
                finding_id,
            } if work => {
                let current = self.task.as_ref().is_some_and(|t| {
                    t.task_id == task_id
                        && t.revision == expected_revision
                        && t.review.as_ref().is_some_and(|r| {
                            r.review_id.as_deref() == Some(&review_id)
                                && r.candidate_commit.as_deref() == Some(&candidate_commit)
                                && r.stage == "awaiting_decision"
                                && r.latest_check_status.as_deref() == Some("passed")
                                && r.findings.iter().any(|f| {
                                    f.finding_id == finding_id
                                        && f.status == WorkFindingStatus::Open
                                })
                        })
                });
                if current && self.pending.is_none() {
                    if value {
                        self.verified_finding_ids.insert(finding_id);
                    } else {
                        self.verified_finding_ids.remove(&finding_id);
                    }
                }
            }
            UiEvent::DecideAgentReview {
                task_id,
                expected_revision,
                review_id,
                candidate_commit,
                decision,
                idempotency_key,
            } if work => {
                let current = self.task.as_ref().is_some_and(|task| {
                    task.task_id == task_id
                        && task.revision == expected_revision
                        && task.review.as_ref().is_some_and(|review| {
                            review.review_id.as_deref() == Some(&review_id)
                                && review.candidate_commit == candidate_commit
                        })
                });
                if self.pending.is_none() && current && self.can_decide_review(decision) {
                    let profile = self
                        .task
                        .as_ref()
                        .expect("review source")
                        .agent_profile
                        .clone();
                    self.request(
                        WorkRequest::WorkReviewDecide {
                            request_id: id,
                            project_alias: self.project.clone(),
                            task_id,
                            expected_revision,
                            review_id,
                            decision,
                            agent_profile: profile,
                            note: self.review_note.clone(),
                            findings: vec![],
                            verified_finding_ids: if decision == WorkReviewDecision::Approve {
                                self.verified_finding_ids.iter().cloned().collect()
                            } else {
                                vec![]
                            },
                            idempotency_key,
                        },
                        effects,
                    );
                }
            }
            UiEvent::RepairAgentTask {
                task_id,
                expected_revision,
                candidate_commit,
                idempotency_key,
            } if work => {
                let current = self.task.as_ref().is_some_and(|task| {
                    task.task_id == task_id
                        && task.revision == expected_revision
                        && task
                            .review
                            .as_ref()
                            .and_then(|r| r.candidate_commit.as_ref())
                            == Some(&candidate_commit)
                });
                if self.pending.is_none() && current && self.can_start_repair() {
                    let profile = self
                        .task
                        .as_ref()
                        .expect("completed parent")
                        .agent_profile
                        .clone();
                    self.request(
                        WorkRequest::WorkRepair {
                            request_id: id,
                            project_alias: self.project.clone(),
                            task_id,
                            expected_revision,
                            candidate_commit,
                            agent_profile: profile,
                            note: self.review_note.clone(),
                            findings: vec![],
                            idempotency_key,
                        },
                        effects,
                    );
                }
            }
            UiEvent::RetryAgentPublication {
                task_id,
                expected_revision,
                publication_id,
                candidate_commit,
                idempotency_key,
            } if work => {
                let current = self.task.as_ref().is_some_and(|task| {
                    task.task_id == task_id
                        && task.revision == expected_revision
                        && task
                            .publication
                            .as_ref()
                            .and_then(|p| p.publication_id.as_deref())
                            == Some(&publication_id)
                        && task
                            .review
                            .as_ref()
                            .and_then(|r| r.candidate_commit.as_ref())
                            == Some(&candidate_commit)
                });
                if self.pending.is_none() && current && self.can_retry_publication() {
                    self.request(
                        WorkRequest::WorkPublicationRetry {
                            request_id: id,
                            project_alias: self.project.clone(),
                            task_id,
                            expected_revision,
                            publication_id,
                            candidate_commit,
                            note: self.review_note.clone(),
                            idempotency_key,
                        },
                        effects,
                    );
                }
            }
            UiEvent::NextAgentResult {} if work => {
                if self.pending.is_none() {
                    if let Some(next) = self.result_next.clone() {
                        if self.result_history.len() < 2048 {
                            self.result_page(id, Some(next), effects);
                        }
                    }
                }
            }
            UiEvent::PreviousAgentResult {} if work => {
                if self.pending.is_none() {
                    if let Some(previous) = self.result_history.last().cloned() {
                        self.result_page(id, previous, effects);
                    }
                }
            }
            UiEvent::NextAgentUsage {} if usage => {
                if self.usage_page + USAGE_PAGE < self.providers.len() {
                    self.usage_page += USAGE_PAGE;
                    self.selected_usage = Some(self.providers[self.usage_page].alias.clone());
                }
            }
            UiEvent::PreviousAgentUsage {} if usage => {
                self.usage_page = self.usage_page.saturating_sub(USAGE_PAGE);
                self.selected_usage = self.providers.get(self.usage_page).map(|p| p.alias.clone());
            }
            UiEvent::RefreshAgentProfile {
                agent_profile,
                project_alias,
            } if usage => {
                if project_alias == self.project
                    && self.providers.iter().any(|p| p.alias == agent_profile)
                    && self.pending_usage.is_none()
                {
                    self.selected_usage = Some(agent_profile);
                    self.dispatch(UiEvent::RefreshAgentUsage {}, id, aux, work, usage, effects)?;
                }
            }
            UiEvent::RefreshAgentUsage {} if usage => {
                if self.pending_usage.is_none()
                    && valid_work_name(&self.project, 64)
                    && self.selected_usage.is_some()
                {
                    let request = UsageRequest::UsageRefresh {
                        request_id: id,
                        project_alias: self.project.clone(),
                        agent_profile: self.selected_usage.clone(),
                    };
                    self.pending_usage = Some(request.clone());
                    effects.push(UiEffect::Usage(request));
                    self.usage_status =
                        "Requesting provider metadata; no model turn is started.".into();
                }
            }
            UiEvent::SelectAgentUsage { agent_profile }
                if self.providers.iter().any(|p| p.alias == agent_profile) =>
            {
                self.selected_usage = Some(agent_profile);
            }
            UiEvent::SelectCicdRun {
                task_id,
                correlation_id,
                run_id,
            } if work => {
                if let Some(task) = self.task.as_ref().filter(|t| t.task_id == task_id) {
                    self.cicd
                        .select_run(task, &correlation_id, &run_id, id, effects);
                }
            }
            UiEvent::SelectCicdStage {
                task_id,
                correlation_id,
                run_id,
                stage_id,
            } if work => {
                if let Some(task) = self.task.as_ref().filter(|t| t.task_id == task_id) {
                    self.cicd
                        .select_stage(task, &correlation_id, &run_id, &stage_id, id, effects);
                }
            }
            UiEvent::SelectCicdStageView {
                task_id,
                correlation_id,
                run_id,
                stage_id,
                view,
            } if work => {
                if let Some(task) = self.task.as_ref().filter(|t| t.task_id == task_id) {
                    self.cicd.select_view(
                        task,
                        cicd::CicdStageRef {
                            correlation_id: &correlation_id,
                            run_id: &run_id,
                            stage_id: &stage_id,
                        },
                        view,
                        id,
                        effects,
                    );
                }
            }
            UiEvent::CicdStageLogPage {
                task_id,
                correlation_id,
                run_id,
                stage_id,
                view,
                cursor,
            } if work => {
                if let Some(task) = self.task.as_ref().filter(|t| t.task_id == task_id) {
                    self.cicd.request_page(
                        task,
                        cicd::CicdStageRef {
                            correlation_id: &correlation_id,
                            run_id: &run_id,
                            stage_id: &stage_id,
                        },
                        view,
                        cursor,
                        id,
                        effects,
                    );
                }
            }
            _ => {}
        }
        Ok(())
    }
}
