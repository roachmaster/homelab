use super::{
    agents, edit,
    state::{failure_label, BoundedQuery, Output, Phase, RowWindow, UiModel, MAX_JS_INTEGER},
};
use crate::{protocol::*, validate::*, UiError};

impl UiModel {
    pub fn dispatch(&mut self, mut input: Input) -> Result<Output, UiError> {
        if input.now_ms > MAX_JS_INTEGER {
            return Err(UiError::InvalidClock);
        }
        self.agents.now_ms = input.now_ms;
        // Legacy entry links/actions resolve to Agents before normal
        // editor/lifecycle guards; no Chat or Mail intent is replayed.
        if matches!(input.event, UiEvent::OpenMail {} | UiEvent::OpenChat {}) {
            input.event = UiEvent::OpenAgents {};
        }
        let mut effects = Vec::new();
        if self.editor_blocks(&input.event) {
            return Ok(self.output(None));
        }
        if matches!(&input.event, UiEvent::OpenWorkbench {}) && self.agents.locked() {
            return Ok(self.output(None));
        }
        if matches!(input.event, UiEvent::OpenAgents {})
            && self.agents.active
            && self.agents.locked()
        {
            return Ok(self.output(None));
        }
        if matches!(
            &input.event,
            UiEvent::OpenAgents {}
                | UiEvent::AgentsNewTask {}
                | UiEvent::AgentsBack {}
                | UiEvent::AgentsRefresh {}
                | UiEvent::AgentsNext {}
                | UiEvent::AgentsPrevious {}
                | UiEvent::AgentHistoryFirst { .. }
                | UiEvent::AgentHistoryPrevious { .. }
                | UiEvent::AgentHistoryNext { .. }
                | UiEvent::AgentsDiscardDraft {}
                | UiEvent::SelectAgentProject { .. }
                | UiEvent::SelectAgentProfile { .. }
                | UiEvent::SelectAgentMode { .. }
                | UiEvent::SelectAgentTaskKind { .. }
                | UiEvent::SelectAgentTaskScope { .. }
                | UiEvent::SetAgentPrompt { .. }
                | UiEvent::SetAgentCriteria { .. }
                | UiEvent::SetAgentReviewNote { .. }
                | UiEvent::SetAgentAutoRepair { .. }
                | UiEvent::SetAgentFindingVerified { .. }
                | UiEvent::SendAgentTask { .. }
                | UiEvent::RetryAgentRequest {}
                | UiEvent::OpenAgentTask { .. }
                | UiEvent::CancelAgentTask { .. }
                | UiEvent::AcceptAgentTask { .. }
                | UiEvent::ResumeAgentTask { .. }
                | UiEvent::DecideAgentPlan { .. }
                | UiEvent::DecideAgentReview { .. }
                | UiEvent::RepairAgentTask { .. }
                | UiEvent::RetryAgentPublication { .. }
                | UiEvent::NextAgentResult {}
                | UiEvent::PreviousAgentResult {}
                | UiEvent::RefreshAgentUsage {}
                | UiEvent::RefreshAgentProfile { .. }
                | UiEvent::TickAgentTime { .. }
                | UiEvent::NextAgentUsage {}
                | UiEvent::PreviousAgentUsage {}
                | UiEvent::SelectAgentUsage { .. }
                | UiEvent::SelectCicdRun { .. }
                | UiEvent::SelectCicdStage { .. }
                | UiEvent::SelectCicdStageView { .. }
                | UiEvent::CicdStageLogPage { .. }
                | UiEvent::PollAgents { .. }
                | UiEvent::RestoreAgentsNavigation { .. }
                | UiEvent::Work(_)
                | UiEvent::Usage(_)
        ) {
            let catalog = self.catalog.as_ref().ok_or(UiError::NotConnected)?;
            let (work, usage) = (catalog.work_enabled, catalog.usage_enabled);
            let id = self.next_id(input.now_ms)?;
            let aux = self.next_id(input.now_ms)?;
            match input.event {
                UiEvent::OpenAgents {} => {
                    self.workbench = false;
                    self.agents
                        .open(&self.project, work, usage, id, aux, &mut effects);
                }
                UiEvent::RestoreAgentsNavigation { snapshot } => {
                    if snapshot.active && snapshot.is_valid() {
                        self.workbench = false;
                    }
                    self.agents
                        .restore(snapshot, work, usage, id, aux, &mut effects);
                }
                event => self
                    .agents
                    .dispatch(event, id, aux, work, usage, &mut effects)?,
            }
            let mut output = self.output(None);
            output.effects = effects;
            return Ok(output);
        }
        match input.event {
            UiEvent::OpenWorkbench {}
            | UiEvent::OpenDocument { .. }
            | UiEvent::SetDocument { .. }
            | UiEvent::SaveDocument { .. }
            | UiEvent::CloseDocument { .. }
            | UiEvent::UndoEdit { .. }
            | UiEvent::CheckEditWrite {}
                if self.catalog.is_none() =>
            {
                return Err(UiError::NotConnected)
            }
            UiEvent::OpenWorkbench {} => {
                self.agents.close();
                self.workbench = true;
                self.workbench_seen = true;
            }
            UiEvent::RestoreMailNavigation { mut snapshot } => {
                if snapshot.is_valid() && self.legacy_mail_navigation.is_none() {
                    // Keep valid draft/thread hints for a later handoff only.
                    // They never activate a view or acquire a backend request.
                    snapshot.active = false;
                    self.legacy_mail_navigation = Some(snapshot);
                }
            }
            UiEvent::OpenChat {} | UiEvent::OpenMail {} => {}
            UiEvent::OpenDocument { report, entry } => {
                self.open_document(report, entry, input.now_ms)?;
            }
            UiEvent::SetDocument { editor_id, value } => self.set_document(&editor_id, value),
            UiEvent::SaveDocument { editor_id } => {
                self.save_document(&editor_id, input.now_ms, &mut effects)?;
            }
            UiEvent::CloseDocument { editor_id } => self.close_document(&editor_id),
            UiEvent::UndoEdit { applied_operation } => {
                self.undo_edit(applied_operation, input.now_ms, &mut effects)?
            }
            UiEvent::CheckEditWrite {} => self.check_edit_write(input.now_ms, &mut effects)?,
            UiEvent::EditWriteResult {
                request_id,
                operation,
                outcome,
            } => {
                self.complete_write(&request_id, &operation, outcome, input.now_ms, &mut effects);
            }
            UiEvent::NetworkFailed {
                request_id,
                category,
            } => {
                let watch = self.next_id(input.now_ms)?;
                self.agents.network_failed(&request_id, watch, &mut effects);
                self.write_failed(&request_id);
                if self.pairing.as_ref() == Some(&request_id) {
                    self.pairing = None;
                    self.phase = Phase::Unpaired;
                    self.pairing_required = category == FailureKind::Denied;
                    self.message = if self.pairing_required {
                        "Access denied. This host requires a pairing code to connect.".into()
                    } else {
                        format!(
                            "{}. Refresh this page to reconnect.",
                            failure_label(category)
                        )
                    };
                } else if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.token.request_id == request_id)
                {
                    self.pending = None;
                    self.phase = Phase::Failed;
                    self.message = format!(
                        "{}. Retry is a new request; remote completion may be unknown.",
                        failure_label(category)
                    );
                } else if self
                    .pending_source
                    .as_ref()
                    .is_some_and(|p| p.token.request_id == request_id)
                {
                    self.pending_source = None;
                    self.source_message = format!(
                        "{}. Select the file again to retry.",
                        failure_label(category)
                    );
                }
            }
            UiEvent::Resume {} | UiEvent::Pair { .. }
                if self.catalog.is_some() || self.pairing.is_some() =>
            {
                return Err(UiError::Busy)
            }
            UiEvent::Resume {} => {
                let request_id = self.next_id(input.now_ms)?;
                self.pairing = Some(request_id.clone());
                self.pairing_required = false;
                self.phase = Phase::Pairing;
                self.message = "Checking the local host session…".into();
                effects.push(UiEffect::Resume { request_id });
            }
            UiEvent::Pair { value } => {
                if value.is_empty()
                    || value.len() > 256
                    || !value.bytes().all(|b| b.is_ascii_graphic())
                {
                    return Err(UiError::InvalidAction);
                }
                let request_id = self.next_id(input.now_ms)?;
                self.pairing_required = true;
                self.pairing = Some(request_id.clone());
                self.phase = Phase::Pairing;
                self.message = "Pairing with the local host…".into();
                effects.push(UiEffect::Pair {
                    request_id,
                    code: value,
                });
            }
            UiEvent::Paired {
                request_id,
                catalog,
            } => {
                if self.pairing.as_ref() != Some(&request_id) {
                    return Ok(self.output(None));
                }
                if let Err(e) = validate_catalog(&catalog) {
                    self.pairing = None;
                    self.phase = Phase::Unpaired;
                    self.message = format!("Rejected host catalog: {e}");
                    return Ok(self.output(None));
                }
                if self
                    .catalog
                    .as_ref()
                    .is_some_and(|previous| previous.session_epoch != catalog.session_epoch)
                {
                    self.invalidate(&mut effects)?;
                    self.workbench = false;
                    self.dormant_chat = None;
                    self.write = edit::WriteState::default();
                    self.legacy_mail_navigation = None;
                    self.agents = agents::Agents::default();
                    self.workbench_seen = false;
                    self.workspace_restored = false;
                }
                self.node = catalog.nodes[0].key.clone();
                self.project = catalog.nodes[0]
                    .projects
                    .first()
                    .map(|p| p.alias.clone())
                    .unwrap_or_default();
                let sole = catalog
                    .nodes
                    .iter()
                    .flat_map(|n| {
                        n.projects
                            .iter()
                            .map(move |p| (n.key.clone(), p.alias.clone()))
                    })
                    .collect::<Vec<_>>();
                if sole.len() == 1 {
                    self.node = sole[0].0.clone();
                    self.project = sole[0].1.clone();
                }
                let mut catalog = catalog;
                let recent_write = catalog.recent_write.take();
                self.catalog = Some(catalog);
                if let Some(recent) = recent_write {
                    self.restore_write(recent);
                }
                self.pairing = None;
                self.pairing_required = false;
                self.phase = Phase::Idle;
                self.message = if self
                    .catalog
                    .as_ref()
                    .is_some_and(|c| c.nodes.iter().any(|n| !n.projects.is_empty()))
                {
                    "Connected. Choose an allowed project, then Refresh project."
                } else {
                    "Connected. No projects are available for this session."
                }
                .into();
                if sole.len() == 1 {
                    self.begin_inspection(input.now_ms, &mut effects)?;
                }
                let catalog = self.catalog.as_ref().expect("paired catalog");
                let (work, usage) = (catalog.work_enabled, catalog.usage_enabled);
                let id = self.next_id(input.now_ms)?;
                let aux = self.next_id(input.now_ms)?;
                self.agents
                    .open(&self.project, work, usage, id, aux, &mut effects);
            }
            UiEvent::RestoreWorkspace { snapshot } => {
                if self.catalog.is_none() || self.workspace_restored || !snapshot.is_valid() {
                    return Ok(self.output(None));
                }
                self.dormant_chat = Some(snapshot.chat);
                if snapshot.workbench_open {
                    self.agents.close();
                }
                self.workspace_restored = true;
                self.restore_workbench(
                    snapshot.workbench,
                    snapshot.workbench_open,
                    input.now_ms,
                    &mut effects,
                );
            }
            UiEvent::OpenAgents {}
            | UiEvent::AgentsNewTask {}
            | UiEvent::AgentsBack {}
            | UiEvent::AgentsRefresh {}
            | UiEvent::AgentsNext {}
            | UiEvent::AgentsPrevious {}
            | UiEvent::AgentHistoryFirst { .. }
            | UiEvent::AgentHistoryPrevious { .. }
            | UiEvent::AgentHistoryNext { .. }
            | UiEvent::AgentsDiscardDraft {}
            | UiEvent::SelectAgentProject { .. }
            | UiEvent::SelectAgentProfile { .. }
            | UiEvent::SelectAgentMode { .. }
            | UiEvent::SelectAgentTaskKind { .. }
            | UiEvent::SelectAgentTaskScope { .. }
            | UiEvent::SetAgentPrompt { .. }
            | UiEvent::SetAgentCriteria { .. }
            | UiEvent::SetAgentReviewNote { .. }
            | UiEvent::SetAgentAutoRepair { .. }
            | UiEvent::SetAgentFindingVerified { .. }
            | UiEvent::SendAgentTask { .. }
            | UiEvent::RetryAgentRequest {}
            | UiEvent::OpenAgentTask { .. }
            | UiEvent::CancelAgentTask { .. }
            | UiEvent::AcceptAgentTask { .. }
            | UiEvent::ResumeAgentTask { .. }
            | UiEvent::DecideAgentPlan { .. }
            | UiEvent::DecideAgentReview { .. }
            | UiEvent::RepairAgentTask { .. }
            | UiEvent::RetryAgentPublication { .. }
            | UiEvent::NextAgentResult {}
            | UiEvent::PreviousAgentResult {}
            | UiEvent::RefreshAgentUsage {}
            | UiEvent::RefreshAgentProfile { .. }
            | UiEvent::TickAgentTime { .. }
            | UiEvent::NextAgentUsage {}
            | UiEvent::PreviousAgentUsage {}
            | UiEvent::SelectAgentUsage { .. }
            | UiEvent::SelectCicdRun { .. }
            | UiEvent::SelectCicdStage { .. }
            | UiEvent::SelectCicdStageView { .. }
            | UiEvent::CicdStageLogPage { .. }
            | UiEvent::PollAgents { .. }
            | UiEvent::RestoreAgentsNavigation { .. }
            | UiEvent::Work(_)
            | UiEvent::Usage(_) => {}
            UiEvent::PairFailed {
                request_id,
                message,
            } => {
                if self.pairing.as_ref() != Some(&request_id) {
                    return Ok(self.output(None));
                }
                self.pairing = None;
                self.phase = Phase::Unpaired;
                self.message = if message.len() <= MAX_TEXT_BYTES {
                    message
                } else {
                    "Rejected oversized pairing error.".into()
                };
            }
            UiEvent::SelectNode { value } => {
                let c = self.catalog.as_ref().ok_or(UiError::NotConnected)?;
                let n = c
                    .nodes
                    .iter()
                    .find(|n| n.key == value)
                    .ok_or(UiError::InvalidSelection)?;
                let project = n
                    .projects
                    .first()
                    .map(|p| p.alias.clone())
                    .unwrap_or_default();
                self.invalidate(&mut effects)?;
                self.node = value;
                self.project = project;
                self.phase = Phase::Idle;
                self.message = "Selection changed. Inspect to load this project.".into();
            }
            UiEvent::SelectProject { value } => {
                let n = self.selected_node().ok_or(UiError::NotConnected)?;
                if !n.projects.iter().any(|p| p.alias == value) {
                    return Err(UiError::InvalidSelection);
                }
                self.invalidate(&mut effects)?;
                self.project = value;
                self.phase = Phase::Idle;
                self.message = "Selection changed. Inspect to load this project.".into();
            }
            UiEvent::Inspect {} => {
                self.begin_inspection(input.now_ms, &mut effects)?;
            }
            UiEvent::RefreshInspection {} => {
                if self.pending.is_some() {
                    self.issue_inspection(input.now_ms, &mut effects)?;
                }
            }
            UiEvent::Cancel {} => {
                if self.pending.is_none() {
                    if let Some(p) = self.pending_source.take() {
                        effects.push(UiEffect::Abort { token: p.token });
                        self.source_message =
                            "Stopped waiting for source. Select the file to retry.".into();
                    }
                    return Ok(Output {
                        effects,
                        ..self.output(None)
                    });
                }
                self.invalidate(&mut effects)?;
                self.phase = Phase::Cancelled;
                self.message =
                    "Stopped waiting locally. Remote inspection may still complete.".into();
            }
            UiEvent::Result { result } => {
                let Some(pending) = &self.pending else {
                    return Ok(self.output(None));
                };
                if result.token != pending.token {
                    return Ok(self.output(None));
                }
                let invalid = result.protocol_version != PROTOCOL_VERSION
                    || result.node_key != pending.node_key
                    || result.project != pending.project;
                let expired = input.now_ms >= pending.expires_unix_ms;
                if invalid || expired {
                    self.pending = None;
                    self.phase = Phase::Failed;
                    self.message = if expired {
                        "Deadline expired; remote inspection may have occurred."
                    } else {
                        "Rejected a mismatched response."
                    }
                    .into();
                } else {
                    match result.outcome {
                        Outcome::Report { report } => {
                            if let Err(e) = validate_report(&report) {
                                self.pending = None;
                                self.phase = Phase::Failed;
                                self.message = format!("Rejected report: {e}");
                            } else {
                                self.phase = if report.complete {
                                    Phase::Ready
                                } else {
                                    Phase::Partial
                                };
                                self.message = if report.complete { "Project ready. Find a file or function to read its source." } else { "Partial inspection: some files or syntax could not be inspected. Review diagnostics." }.into();
                                self.accepted_report = Some(result.token);
                                self.selected_entry = Some(0);
                                self.navigation_revision =
                                    self.navigation_revision.saturating_add(1);
                                self.expanded.insert(0);
                                self.report = Some(report);
                                self.pending = None;
                                self.reopen_written_file(input.now_ms, &mut effects);
                                if self.selected_entry == Some(0) {
                                    self.resolve_workbench_recovery(input.now_ms, &mut effects);
                                } else {
                                    self.workbench_recovery = None;
                                }
                            }
                        }
                        Outcome::Error { category, message } => {
                            self.pending = None;
                            self.phase = Phase::Failed;
                            self.message = if message.len() <= MAX_TEXT_BYTES {
                                format!("{}: {message}", failure_label(category))
                            } else {
                                "Rejected oversized error response.".into()
                            };
                        }
                    }
                }
            }
            // A stale DOM intent is a no-op, including reused numeric IDs and
            // queued controls from a previously selected file. Never repair its key.
            UiEvent::SelectEntry { report, value } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.navigate_entry(value, input.now_ms, &mut effects)?;
            }
            UiEvent::ToggleEntry { report, value } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                let e = self
                    .report
                    .as_ref()
                    .and_then(|r| r.entries.get(value as usize))
                    .ok_or(UiError::InvalidAction)?;
                if e.kind != EntryKind::Directory {
                    return Err(UiError::InvalidAction);
                }
                if !self.expanded.remove(&value) {
                    self.expanded.insert(value);
                }
                self.tree_window = RowWindow::default();
            }
            UiEvent::SelectDeclaration {
                report,
                entry,
                value,
            } => {
                if !self.matches_entry(&report, entry) {
                    return Ok(self.output(None));
                }
                let e = self.current_entry().ok_or(UiError::InvalidAction)?;
                if value as usize >= e.declarations.len() {
                    return Err(UiError::InvalidAction);
                }
                self.selected_declaration = Some(value);
                self.selected_problem = None;
                self.navigation_revision = self.navigation_revision.saturating_add(1);
                self.reveal_declaration();
            }
            UiEvent::SelectProblem {
                report,
                entry,
                value,
            } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                let e = self
                    .report
                    .as_ref()
                    .and_then(|r| r.entries.get(entry as usize))
                    .ok_or(UiError::InvalidAction)?;
                if value as usize >= e.diagnostics.len() {
                    return Err(UiError::InvalidAction);
                }
                self.navigate_entry(entry, input.now_ms, &mut effects)?;
                self.selected_problem = Some((entry, value));
            }
            UiEvent::SourceResult { result } => self.accept_source(result, input.now_ms),
            UiEvent::ToggleExplorerFilter { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.explorer_filter = !self.explorer_filter;
                if self.explorer_filter {
                    self.file_filter = std::mem::take(&mut self.project_query);
                } else {
                    self.project_query = std::mem::take(&mut self.file_filter);
                }
                self.tree_window = RowWindow::default();
                self.search_window = RowWindow::default();
            }
            UiEvent::SetExplorerQuery {
                report,
                entry_names,
                value,
            } => {
                if !self.matches_report(&report) || entry_names != self.explorer_filter {
                    return Ok(self.output(None));
                }
                let value = BoundedQuery::new(value)?;
                if entry_names {
                    self.file_filter = value;
                    self.project_query = BoundedQuery::default();
                    self.tree_window = RowWindow::default();
                } else {
                    self.project_query = value;
                    self.file_filter = BoundedQuery::default();
                    self.search_window = RowWindow::default();
                }
            }
            UiEvent::SetProjectQuery { report, value } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.project_query = BoundedQuery::new(value)?;
                self.search_window = RowWindow::default();
            }
            UiEvent::SelectSearchResult {
                report,
                entry,
                declaration,
            } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                let selected = self
                    .report
                    .as_ref()
                    .and_then(|r| r.entries.get(entry as usize))
                    .ok_or(UiError::InvalidAction)?;
                if declaration.is_some_and(|d| d as usize >= selected.declarations.len()) {
                    return Err(UiError::InvalidAction);
                }
                self.navigate_entry(entry, input.now_ms, &mut effects)?;
                self.selected_declaration = declaration;
                self.reveal_declaration();
            }
            UiEvent::MoreSearch { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                let page = self.search_page();
                self.search_window
                    .more(&page, MAX_ENTRIES + MAX_DECLARATIONS);
            }
            UiEvent::PreviousSearch { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.search_window.previous();
            }
            UiEvent::MoreSource { report, entry } => {
                if !self.matches_entry(&report, entry) {
                    return Ok(self.output(None));
                }
                if let Some(source) = &mut self.source {
                    source.next();
                }
            }
            UiEvent::PreviousSource { report, entry } => {
                if !self.matches_entry(&report, entry) {
                    return Ok(self.output(None));
                }
                if let Some(source) = &mut self.source {
                    source.previous();
                }
            }
            UiEvent::SetFileFilter { report, value } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.file_filter = BoundedQuery::new(value)?;
                self.tree_window = RowWindow::default();
            }
            UiEvent::SetSymbolFilter {
                report,
                entry,
                value,
            } => {
                if !self.matches_entry(&report, entry) {
                    return Ok(self.output(None));
                }
                self.symbol_filter = BoundedQuery::new(value)?;
                self.outline_window = RowWindow::default();
            }
            UiEvent::MoreTree { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                let page = self.tree_page();
                self.tree_window.more(&page, MAX_ENTRIES);
            }
            UiEvent::MoreOutline { report, entry } => {
                if !self.matches_entry(&report, entry) {
                    return Ok(self.output(None));
                }
                let page = self.outline_page();
                self.outline_window.more(&page, MAX_DECLARATIONS);
            }
            UiEvent::MoreShape { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                let page = self.shape_page();
                self.shape_window.more(&page, page.total);
            }
            UiEvent::PreviousShape { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.shape_window.previous();
            }
            UiEvent::MoreProblems { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                let page = self.problems_page();
                self.problems_window.more(&page, MAX_PROBLEMS);
            }
            UiEvent::PreviousTree { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.tree_window.previous();
            }
            UiEvent::PreviousOutline { report, entry } => {
                if !self.matches_entry(&report, entry) {
                    return Ok(self.output(None));
                }
                self.outline_window.previous();
            }
            UiEvent::PreviousProblems { report } => {
                if !self.matches_report(&report) {
                    return Ok(self.output(None));
                }
                self.problems_window.previous();
            }
        }
        self.expire_undo(input.now_ms);
        Ok(Output {
            protocol_version: PROTOCOL_VERSION,
            view: self.render(),
            effects,
            error: None,
            workspace: self.workspace_snapshot(),
            has_workspace_work: self.has_workspace_work(),
            mail_navigation: self.legacy_mail_navigation.clone(),
            agents_navigation: self.agents.snapshot(),
            agents_navigation_locked: self.agents.locked().then_some(true),
        })
    }
}
