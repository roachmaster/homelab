use super::cards::{work_failure, work_failure_reason};
use super::state::{Agents, Direction, Pane, USAGE_PAGE};
use crate::protocol::*;

impl Agents {
    pub(super) fn complete_work(
        &mut self,
        response: WorkResponse,
        id: String,
        aux: String,
        effects: &mut Vec<UiEffect>,
    ) {
        if self.cicd.matches_request(response.request_id()) {
            self.cicd.complete(response, self.task.as_ref());
            return;
        }
        let Some(request) = self
            .pending
            .as_ref()
            .filter(|r| r.request_id() == response.request_id())
            .cloned()
        else {
            return;
        };
        let status = match &response {
            WorkResponse::WorkSubmitted { .. }
            | WorkResponse::WorkResumed { .. }
            | WorkResponse::WorkRepairSubmitted { .. }
            | WorkResponse::WorkPublicationRetryQueued { .. }
            | WorkResponse::WorkPlanDecided {
                status: WorkStatus::Queued,
                ..
            } => 202,
            WorkResponse::WorkFailed { code, .. } => code.status(),
            _ => 200,
        };
        if !response.valid_for(&request, status) {
            let presence_refresh =
                self.presence_refresh_id.as_deref() == Some(request.request_id());
            self.network_failed(request.request_id(), id, effects);
            if !presence_refresh {
                self.status =
                    "Rejected an inconsistent agent response. Refresh or retry the saved request."
                        .into();
            }
            return;
        }
        self.pending = None;
        if self.presence_refresh_id.as_deref() == Some(response.request_id()) {
            self.presence_refresh_id = None;
            if let Some(catalog) = &mut self.catalog {
                catalog.mcp_presence = match response {
                    WorkResponse::WorkCatalog { mcp_presence, .. } => mcp_presence,
                    _ => Some(McpPresence::Unavailable),
                };
            }
            return;
        }
        if matches!(&response, WorkResponse::WorkFailed { .. }) {
            self.history_request = None;
        }
        match response {
            WorkResponse::WorkCatalog {
                projects,
                profiles,
                worker_status,
                observed_at,
                agent_branches,
                mcp_presence,
                ..
            } => {
                self.presence_refresh_ms = self.now_ms;
                let previous_profile = self.profile.clone();
                let initial_catalog = self.catalog.is_none();
                self.catalog = Some(WorkCatalog {
                    projects,
                    profiles,
                    worker_status,
                    observed_at,
                    agent_branches,
                    mcp_presence,
                });
                let c = self.catalog.as_ref().expect("stored catalog");
                if !c.projects.iter().any(|p| p.alias == self.project) {
                    self.project = c
                        .projects
                        .first()
                        .map_or_else(String::new, |p| p.alias.clone());
                }
                if initial_catalog && !c.profiles.iter().any(|p| p.alias == self.profile) {
                    self.profile = c
                        .profiles
                        .first()
                        .map_or_else(String::new, |p| p.alias.clone());
                }
                if initial_catalog && previous_profile.is_empty() {
                    if let Some(policy) = self
                        .catalog
                        .as_ref()
                        .and_then(|catalog| {
                            catalog
                                .projects
                                .iter()
                                .find(|project| project.alias == self.project)
                        })
                        .and_then(|project| project.workflow.as_ref())
                    {
                        self.profile = policy.author_profile.clone();
                    }
                }
                if !previous_profile.is_empty()
                    && !self.catalog.as_ref().is_some_and(|catalog| {
                        catalog.profiles.iter().any(|profile| {
                            profile.alias == previous_profile && self.profile_selectable(profile)
                        })
                    })
                    && self.retry.is_none()
                    && self.pending.is_none()
                {
                    // Catalog refresh must not silently change an already selected author.
                    self.profile = previous_profile;
                    self.mode = None;
                } else {
                    self.choose_mode();
                }
                self.status = match worker_status {
                    WorkWorkerStatus::Ready => "Agent worker ready.",
                    WorkWorkerStatus::Offline => {
                        "Agent worker offline. Saved tasks remain in the queue."
                    }
                    WorkWorkerStatus::Unknown => "Agent worker status is unknown.",
                }
                .into();
                if !self.project.is_empty() {
                    if self.selected.is_some() {
                        self.get(id, effects);
                    } else {
                        self.list(id, Direction::Current, effects);
                    }
                    if self.usage_enabled {
                        self.usage_overview(aux, effects);
                    }
                }
            }
            WorkResponse::WorkSubmitted { task_id, .. } => {
                self.retry = None;
                self.prompt.clear();
                self.criteria.clear();
                self.list_selected = Some(task_id.clone());
                self.selected = Some(task_id);
                self.task = None;
                self.clear_progress();
                self.pane = Pane::Reader;
                self.clear_result();
                self.status = "Task saved. The agent works in the background.".into();
                self.get(id, effects);
            }
            WorkResponse::WorkOpened { task, .. } => {
                if self.task.as_ref().is_some_and(|old| {
                    old.task_id == task.task_id
                        && old.project_alias == task.project_alias
                        && old.correlation_id != task.correlation_id
                }) {
                    self.warning = true;
                    self.status="The task correlation changed unexpectedly. Refresh to recover the authoritative task.".into();
                    return;
                }
                if self.history_task.as_deref() != Some(task.task_id.as_str())
                    || self.history_correlation.as_deref() != Some(task.correlation_id.as_str())
                {
                    self.clear_history();
                    self.history_task = Some(task.task_id.clone());
                    self.history_correlation = Some(task.correlation_id.clone());
                }
                let manifest = task.result.clone();
                let changed = self.task.as_ref().is_none_or(|t| {
                    t.task_id != task.task_id
                        || t.mode != task.mode
                        || (t.status != WorkStatus::Queued && task.status == WorkStatus::Queued)
                        || t.attempt.as_ref().map(|a| &a.attempt_id)
                            != task.attempt.as_ref().map(|a| &a.attempt_id)
                });
                if self.task.as_ref().is_none_or(|t| {
                    t.task_id != task.task_id
                        || t.revision != task.revision
                        || t.review
                            .as_ref()
                            .map(|r| (&r.review_id, &r.candidate_commit, &r.findings))
                            != task
                                .review
                                .as_ref()
                                .map(|r| (&r.review_id, &r.candidate_commit, &r.findings))
                }) {
                    self.verified_finding_ids.clear();
                }
                if changed {
                    self.auto_repair = task.review.as_ref().is_some_and(|r| r.auto_repair);
                    self.clear_progress();
                }
                self.status = task.status.label().into();
                self.cicd.sync_task(&task);
                self.task = Some(*task);
                if let Some(manifest) = manifest {
                    if self.result_digest.as_ref() != Some(&manifest.sha256)
                        || self.result_attempt.as_ref() != Some(&manifest.attempt_id)
                    {
                        self.clear_result();
                        self.result_page(id, None, effects);
                    } else {
                        self.schedule(id, effects);
                    }
                } else {
                    self.clear_result();
                    self.schedule(id, effects);
                }
            }
            WorkResponse::WorkListed {
                tasks,
                next_cursor,
                scope_counts,
                ..
            } => {
                if let WorkRequest::WorkList { cursor, .. } = request {
                    match self.direction {
                        Direction::Current => {}
                        Direction::Next => {
                            if self.list_history.len() == 64 {
                                self.list_history.remove(0);
                            }
                            self.list_history.push(self.list_cursor.clone());
                        }
                        Direction::Previous => {
                            self.list_history.pop();
                        }
                    }
                    self.list_cursor = cursor;
                }
                self.tasks = tasks;
                self.list_loaded = true;
                self.list_next = next_cursor;
                self.scope_counts = scope_counts;
                self.status.clear();
                self.schedule(id, effects);
            }
            WorkResponse::WorkEvents {
                revision,
                status,
                next_sequence,
                events,
                ..
            } => {
                if self.task.as_ref().is_none_or(|task| {
                    events
                        .iter()
                        .any(|event| event.correlation_id != task.correlation_id)
                }) {
                    self.history_request = None;
                    self.warning = true;
                    self.status="Event history did not match the selected task correlation. Refresh to retry.".into();
                    return;
                }
                if let Some(page) = self.history_request.take() {
                    let updates = !events.is_empty();
                    self.accept_history(page, events, next_sequence);
                    if self
                        .task
                        .as_ref()
                        .is_some_and(|t| t.revision != revision || t.status != status || updates)
                    {
                        self.get(id, effects);
                    } else {
                        self.schedule(id, effects);
                    }
                    return;
                }
                self.event_sequence = next_sequence;
                self.events_loaded = true;
                self.events_more = events.len() == 50;
                let updates = !events.is_empty();
                self.update_history(&events);
                self.fold_stage_events(&events);
                self.keep_progress(events);
                if self
                    .task
                    .as_ref()
                    .is_some_and(|t| t.revision != revision || t.status != status || updates)
                {
                    self.get(id, effects);
                } else {
                    self.schedule(id, effects);
                }
            }
            WorkResponse::WorkCancelRecorded { status, .. } => {
                self.retry = None;
                self.status = if status == WorkStatus::CancelRequested {
                    "Stop requested. Waiting for confirmed process cleanup."
                } else {
                    "Task cancelled."
                }
                .into();
                self.get(id, effects);
            }
            WorkResponse::WorkAccepted { .. } => {
                self.retry = None;
                self.review_note.clear();
                self.status = "Result accepted. No code is merged or pushed automatically.".into();
                self.get(id, effects);
            }
            WorkResponse::WorkPlanDecided { status, mode, .. } => {
                self.retry = None;
                self.review_note.clear();
                self.mode = Some(mode);
                self.task = None;
                self.clear_progress();
                self.clear_result();
                self.status = if status == WorkStatus::Cancelled {
                    "Plan cancelled."
                } else if mode == WorkMode::Implement {
                    "Plan approved. Implementation is queued."
                } else {
                    "Plan revision queued with your feedback."
                }
                .into();
                self.get(id, effects);
            }
            WorkResponse::WorkResumed { .. } => {
                self.retry = None;
                self.review_note.clear();
                self.clear_progress();
                self.clear_result();
                self.status = "Task queued after trusted reconciliation.".into();
                self.get(id, effects);
            }
            WorkResponse::WorkReviewDecided { repair_task_id, .. } => {
                self.retry = None;
                self.review_note.clear();
                if let Some(child) = repair_task_id {
                    self.selected = Some(child);
                    self.task = None;
                    self.clear_progress();
                    self.clear_result();
                }
                self.status = "Review decision saved against the verified candidate.".into();
                self.get(id, effects);
            }
            WorkResponse::WorkRepairSubmitted { repair_task_id, .. } => {
                self.retry = None;
                self.review_note.clear();
                if let Some(child) = repair_task_id {
                    self.selected = Some(child);
                    self.task = None;
                    self.clear_progress();
                    self.clear_result();
                    self.status = "Linked repair saved. The completed parent is preserved.".into();
                } else {
                    self.status = "Verifying the source before creating the linked repair.".into();
                }
                self.get(id, effects);
            }
            WorkResponse::WorkPublicationRetryQueued { .. } => {
                self.retry = None;
                self.review_note.clear();
                self.status = "A new verification and publication run is queued.".into();
                self.get(id, effects);
            }
            WorkResponse::WorkResultPage {
                attempt_id,
                result_digest,
                content,
                offset_bytes,
                next_cursor,
                complete,
                total_bytes,
                ..
            } => {
                let matches = self
                    .task
                    .as_ref()
                    .and_then(|t| t.result.as_ref())
                    .is_some_and(|m| {
                        m.attempt_id == attempt_id
                            && m.sha256 == result_digest
                            && m.byte_count == total_bytes
                    });
                if !matches {
                    self.status =
                        "Result manifest changed. Refresh this task to read its accepted result."
                            .into();
                    self.warning = true;
                    return;
                }
                if let WorkRequest::WorkResult { cursor, .. } = request {
                    if cursor != self.result_cursor {
                        if self.result_history.last() == Some(&cursor) {
                            self.result_history.pop();
                        } else if self.result_history.len() < 2048 {
                            self.result_history.push(self.result_cursor.clone());
                        }
                    }
                    self.result_cursor = cursor;
                }
                self.result = content;
                self.result_digest = Some(result_digest);
                self.result_attempt = Some(attempt_id);
                self.result_offset = offset_bytes;
                self.result_total = total_bytes;
                self.result_next = next_cursor;
                self.result_complete = complete;
                self.schedule(id, effects);
            }
            WorkResponse::WorkFailed { code, reason, .. } => {
                self.retry = if code == WorkFailure::Unavailable && request.is_mutation() {
                    Some(request)
                } else {
                    None
                };
                self.warning = true;
                self.status = if self.retry.is_some() {
                    "Request outcome unknown. Retry checks the same saved intent.".into()
                } else {
                    reason
                        .map_or_else(|| work_failure(code), work_failure_reason)
                        .into()
                };
                if matches!(
                    code,
                    WorkFailure::RevisionConflict
                        | WorkFailure::NotCancellable
                        | WorkFailure::NotReviewable
                        | WorkFailure::StaleReconciliation
                ) && self.selected.is_some()
                {
                    self.get(id, effects);
                }
            }
            WorkResponse::WorkCicdStageLogPage { .. } => {}
        }
    }
    pub(super) fn complete_usage(
        &mut self,
        response: UsageResponse,
        id: String,
        effects: &mut Vec<UiEffect>,
    ) {
        let Some(request) = self
            .pending_usage
            .as_ref()
            .filter(|r| r.request_id() == response.request_id())
            .cloned()
        else {
            return;
        };
        let status = match &response {
            UsageResponse::UsageRefreshQueued { .. } => 202,
            UsageResponse::UsageFailed { code, .. } => code.status(),
            _ => 200,
        };
        if !response.valid_for(&request, status) {
            self.pending_usage = None;
            self.usage_status =
                "Rejected inconsistent usage data. Previous observations are kept.".into();
            self.usage_waiting = false;
            return;
        }
        self.pending_usage = None;
        match response {
            UsageResponse::UsageOverview { providers, .. }
            | UsageResponse::UsageDetail { providers, .. } => {
                self.usage_waiting = providers.iter().any(|p| p.refresh_pending);
                self.providers = providers;
                if !self
                    .providers
                    .iter()
                    .any(|p| Some(&p.alias) == self.selected_usage.as_ref())
                {
                    self.selected_usage = self.providers.first().map(|p| p.alias.clone());
                }
                self.usage_page = self
                    .providers
                    .iter()
                    .position(|p| Some(&p.alias) == self.selected_usage.as_ref())
                    .map_or(0, |i| i / USAGE_PAGE * USAGE_PAGE);
                self.usage_status.clear();
                self.schedule(id, effects);
            }
            UsageResponse::UsageRefreshQueued { .. } => {
                self.usage_waiting = true;
                self.usage_status =
                    "Metadata refresh queued. No generation request was made.".into();
                self.usage_overview(id, effects);
            }
            UsageResponse::UsageFailed { .. } => {
                self.usage_waiting = false;
                self.usage_status =
                    "Usage unavailable. Refresh to retry; existing observations are kept.".into();
            }
        }
    }
}
