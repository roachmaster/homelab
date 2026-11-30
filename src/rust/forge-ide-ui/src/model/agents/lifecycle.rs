use super::*;

impl Agents {
    pub(in crate::model) fn locked(&self) -> bool {
        self.retry.is_some() || self.pending.as_ref().is_some_and(WorkRequest::is_mutation)
    }
    pub(in crate::model) fn has_draft(&self) -> bool {
        !self.prompt.is_empty()
            || !self.criteria.is_empty()
            || !self.review_note.is_empty()
            || self.auto_repair
            || self.locked()
    }
    pub(in crate::model) fn has_work(&self) -> bool {
        self.active || self.has_draft()
    }
    pub(in crate::model) fn has_workspace_work(&self) -> bool {
        self.has_draft() || self.selected.is_some()
    }
    pub(in crate::model) fn snapshot(&self) -> Option<AgentsNavigationSnapshot> {
        self.has_work().then(|| AgentsNavigationSnapshot {
            active: self.active,
            project_alias: self.project.clone(),
            agent_profile: self.profile.clone(),
            mode: self.mode.unwrap_or(WorkMode::Plan),
            prompt: self.prompt.clone(),
            acceptance_criteria: self.criteria.clone(),
            review_note: self.review_note.clone(),
            auto_repair: self.auto_repair,
            task_id: self.selected.clone(),
            retry_intent: self
                .retry
                .clone()
                .or_else(|| self.pending.as_ref().filter(|r| r.is_mutation()).cloned()),
        })
    }
    pub(in crate::model) fn close(&mut self) {
        self.active = false;
        if self.presence_refresh_id.take().is_some() {
            self.pending = None;
        }
        self.watch = None;
        self.clock_watch = None;
        self.cicd.clear();
    }
    pub(in crate::model) fn open(
        &mut self,
        project: &str,
        work: bool,
        usage: bool,
        id: String,
        aux: String,
        effects: &mut Vec<UiEffect>,
    ) {
        self.active = true;
        if work || usage {
            self.clock_watch = Some(id.clone());
            effects.push(UiEffect::AgentsClock { watch: id.clone() });
        }
        self.usage_enabled = usage;
        if self.project.is_empty() {
            self.project = project.into();
        }
        self.pane = if self.selected.is_some() {
            Pane::Reader
        } else if !self.prompt.is_empty() || !self.criteria.is_empty() {
            Pane::Compose
        } else {
            Pane::List
        };
        if work && self.pending.is_none() {
            self.request(
                WorkRequest::WorkCatalog {
                    request_id: id,
                    workflow_options_version: Some(1),
                },
                effects,
            );
        } else if !work {
            self.status = "Task execution is not configured on this host.".into();
        }
        if usage && !self.project.is_empty() {
            self.usage_overview(aux, effects);
        }
    }
    pub(in crate::model) fn restore(
        &mut self,
        snapshot: AgentsNavigationSnapshot,
        work: bool,
        usage: bool,
        id: String,
        aux: String,
        effects: &mut Vec<UiEffect>,
    ) {
        // The portal may open the default view before its saved navigation is
        // delivered. Replace only that pristine, read-only bootstrap; genuine
        // drafts, selections and uncertain mutations retain the existing fence.
        let bootstrap = self.active
            && self.catalog.is_none()
            && self.pane == Pane::List
            && !self.has_workspace_work()
            && self
                .pending
                .as_ref()
                .is_none_or(|r| matches!(r, WorkRequest::WorkCatalog { .. }));
        if !snapshot.is_valid() || self.has_work() && !bootstrap {
            return;
        }
        if bootstrap {
            self.pending = None;
            self.pending_usage = None;
            self.watch = None;
            self.clock_watch = None;
            self.active = false;
        }
        self.project = snapshot.project_alias;
        self.profile = snapshot.agent_profile;
        self.mode = Some(snapshot.mode);
        self.prompt = snapshot.prompt;
        self.criteria = snapshot.acceptance_criteria;
        self.review_note = snapshot.review_note;
        self.auto_repair = snapshot.auto_repair;
        self.selected = snapshot.task_id;
        self.list_selected = self.selected.clone();
        self.retry = snapshot.retry_intent;
        if self.retry.is_some() {
            self.status =
                "The previous request outcome is unknown. Retry checks the same saved intent."
                    .into();
            self.warning = true;
        }
        if snapshot.active {
            let project = self.project.clone();
            self.open(&project, work, usage, id, aux, effects);
        }
    }
    pub(super) fn request(&mut self, request: WorkRequest, effects: &mut Vec<UiEffect>) {
        if request.is_valid() {
            self.pending = Some(request.clone());
            effects.push(UiEffect::Work(request));
            self.warning = false;
        }
    }
    pub(super) fn usage_overview(&mut self, id: String, effects: &mut Vec<UiEffect>) {
        if self.pending_usage.is_none() && valid_work_name(&self.project, 64) {
            let request = UsageRequest::UsageOverview {
                request_id: id,
                project_alias: self.project.clone(),
            };
            self.pending_usage = Some(request.clone());
            effects.push(UiEffect::Usage(request));
        }
    }
    pub(super) fn list(&mut self, id: String, direction: Direction, effects: &mut Vec<UiEffect>) {
        if self.pending.is_some() {
            return;
        }
        let cursor = match direction {
            Direction::Current => self.list_cursor.clone(),
            Direction::Next => {
                let Some(next) = self.list_next.clone() else {
                    return;
                };
                Some(next)
            }
            Direction::Previous => {
                let Some(previous) = self.list_history.last().cloned() else {
                    return;
                };
                previous
            }
        };
        self.direction = direction;
        self.request(
            WorkRequest::WorkList {
                defect_metadata_version: Some(1),
                request_id: id,
                project_alias: self.project.clone(),
                status_filter: Some(WorkListFilter::Scope(self.task_scope)),
                task_kind_filter: self.task_kind_filter,
                limit: 20,
                cursor,
            },
            effects,
        );
    }
    pub(super) fn get(&mut self, id: String, effects: &mut Vec<UiEffect>) {
        if let Some(task_id) = self.selected.clone() {
            self.request(
                WorkRequest::WorkGet {
                    defect_metadata_version: Some(1),
                    request_id: id,
                    project_alias: self.project.clone(),
                    task_id,
                },
                effects,
            );
        }
    }
    pub(super) fn result_page(
        &mut self,
        id: String,
        cursor: Option<String>,
        effects: &mut Vec<UiEffect>,
    ) {
        if let Some(result) = self.task.as_ref().and_then(|t| t.result.as_ref()) {
            self.request(
                WorkRequest::WorkResult {
                    request_id: id,
                    project_alias: self.project.clone(),
                    task_id: self.selected.clone().unwrap_or_default(),
                    attempt_id: result.attempt_id.clone(),
                    cursor,
                    limit_bytes: MAX_WORK_RESULT_PAGE_BYTES,
                },
                effects,
            );
        }
    }
    pub(super) fn schedule(&mut self, id: String, effects: &mut Vec<UiEffect>) {
        if self.active && self.pending.is_none() && self.task.is_some() && !self.history_loaded {
            self.history_page(id, Direction::Current, 0, effects);
            return;
        }
        if self.active
            && self.pending.is_none()
            && self.task.is_some()
            && (!self.events_loaded || self.events_more)
        {
            self.read_events(id, effects);
            return;
        }
        if self.active && (self.processing() || self.usage_waiting) {
            self.watch = Some(id.clone());
            effects.push(UiEffect::AgentsWatch { watch: id });
        }
    }
    pub(super) fn read_events(&mut self, id: String, effects: &mut Vec<UiEffect>) {
        if let Some(task_id) = self.selected.clone() {
            self.request(
                WorkRequest::WorkEvents {
                    request_id: id,
                    project_alias: self.project.clone(),
                    task_id,
                    after_sequence: self.event_sequence,
                    limit: 50,
                },
                effects,
            );
        }
    }
    pub(super) fn clear_progress(&mut self) {
        self.event_sequence = 0;
        self.events_loaded = false;
        self.events_more = false;
        self.progress.clear();
        self.clear_stage_trace();
        if self.task.is_none() {
            self.cicd.clear();
        }
    }
    pub(super) fn keep_progress(&mut self, events: Vec<WorkLogEvent>) {
        let attempt = self
            .task
            .as_ref()
            .filter(|t| t.status != WorkStatus::Queued)
            .and_then(|t| t.attempt.as_ref())
            .map(|a| a.attempt_id.as_str());
        for event in events {
            if event
                .progress
                .as_ref()
                .is_some_and(|p| Some(p.attempt_id.as_str()) == attempt)
            {
                self.progress.push(event);
            }
        }
        // Retain the plan and the latest20 public milestones; history stays in PostgreSQL.
        while self.progress.len() > 21 {
            self.progress.remove(1);
        }
    }
    pub(super) fn processing(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.status.is_processing())
            || self.publication_processing()
            || self.review_processing()
            || self.workflow_processing()
            || self
                .task
                .as_ref()
                .and_then(|t| t.delivery.as_ref())
                .is_some_and(WorkDelivery::is_processing)
            || self.pane == Pane::List
                && (self.project_delivery_processing()
                    || self.tasks.iter().any(|t| {
                        t.status.is_processing()
                            || t.delivery.as_ref().is_some_and(WorkDelivery::is_processing)
                            || t.workflow_phase
                                .is_some_and(WorkWorkflowPhase::is_processing)
                    }))
    }
    pub(in crate::model) fn network_failed(
        &mut self,
        id: &str,
        watch: String,
        effects: &mut Vec<UiEffect>,
    ) {
        if self.presence_refresh_id.as_deref() == Some(id) {
            self.presence_refresh_id = None;
            if self.pending.as_ref().is_some_and(|r| r.request_id() == id) {
                self.pending = None;
            }
            if let Some(catalog) = &mut self.catalog {
                catalog.mcp_presence = Some(McpPresence::Unavailable);
            }
            return;
        }
        if self.pending.as_ref().is_some_and(|r| r.request_id() == id) {
            let request = self.pending.take().expect("checked request");
            self.history_request = None;
            if request.is_mutation() {
                self.retry = Some(request);
                self.status =
                    "Request outcome unknown. Retry keeps the original operation identity.".into();
            } else {
                self.status="Could not refresh tasks. Your draft and previous result are kept. Try Refresh.".into();
            }
            self.warning = true;
            // Transport failures retry only after the normal polling delay.
            if self.active
                && (self.processing()
                    || self.usage_waiting
                    || self.task.is_some() && (!self.events_loaded || self.events_more))
            {
                self.watch = Some(watch.clone());
                effects.push(UiEffect::AgentsWatch { watch });
            }
        }
        if self.cicd.matches_request(id) {
            self.cicd.fail_network(id);
        }
        if self
            .pending_usage
            .as_ref()
            .is_some_and(|r| r.request_id() == id)
        {
            self.pending_usage = None;
            self.usage_waiting = false;
            self.usage_status =
                "Usage is unavailable. Previously observed values are kept; refresh to retry."
                    .into();
        }
    }
}
