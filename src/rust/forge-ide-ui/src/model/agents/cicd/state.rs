//! Correlation-scoped Jenkins CI/CD run state, stage log paging, and
//! branch overview projection.

use super::format::{branch_owner_summary, default_stage, default_view_for_stage, short_sha};
use crate::model::agents::presentation::relative_time;
use crate::model::agents::visible;
use crate::protocol::{
    AgentBranchState, UiEffect, WorkCatalog, WorkCicdRun, WorkCicdStage, WorkCicdStageView,
    WorkCicdTestCase, WorkFailure, WorkRequest, WorkResponse, WorkTaskDetail,
    MAX_CICD_STAGE_LOG_PAGE_BYTES,
};
use crate::view::{Property, TableBinding, ViewModel};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CicdLogPageState {
    pub(super) action_id: String,
    pub(super) stage_id: String,
    pub(super) view: WorkCicdStageView,
    pub(super) content: String,
    pub(super) truncated: bool,
    pub(super) total_bytes: u64,
    pub(super) byte_offset: u64,
    pub(super) next_cursor: Option<String>,
    pub(super) prev_cursor: Option<String>,
    tests_passed: Option<u64>,
    tests_failed: Option<u64>,
    tests_skipped: Option<u64>,
    test_cases: Vec<WorkCicdTestCase>,
    error_excerpt: Option<String>,
}

pub(in crate::model::agents) struct CicdStageRef<'a> {
    pub correlation_id: &'a str,
    pub run_id: &'a str,
    pub stage_id: &'a str,
}

#[derive(Debug, Default)]
pub(in crate::model::agents) struct CicdState {
    scope_key: Option<(String, String, String)>,
    pub(super) selected_run_id: Option<String>,
    pub(super) selected_stage_id: Option<String>,
    pub(super) selected_view: WorkCicdStageView,
    pub(super) pending_log: Option<WorkRequest>,
    pub(super) log_page: Option<CicdLogPageState>,
    pub(super) log_error: Option<String>,
}

impl CicdState {
    pub(in crate::model::agents) fn clear(&mut self) {
        self.scope_key = None;
        self.selected_run_id = None;
        self.selected_stage_id = None;
        self.selected_view = WorkCicdStageView::Errors;
        self.pending_log = None;
        self.log_page = None;
        self.log_error = None;
    }

    pub(in crate::model::agents) fn matches_request(&self, request_id: &str) -> bool {
        self.pending_log
            .as_ref()
            .is_some_and(|req| req.request_id() == request_id)
    }

    pub(in crate::model::agents) fn fail_network(&mut self, request_id: &str) {
        if self.matches_request(request_id) {
            self.pending_log = None;
            self.log_error = Some(
                "Could not load stage log page. Select the tab or retry to request it again."
                    .into(),
            );
        }
    }

    pub(in crate::model::agents) fn sync_task(&mut self, task: &WorkTaskDetail) {
        let key = (
            task.project_alias.clone(),
            task.task_id.clone(),
            task.correlation_id.clone(),
        );
        if self.scope_key.as_ref() != Some(&key) {
            self.clear();
            self.scope_key = Some(key);
        }
        let Some(cicd) = task.correlation_cicd.as_ref() else {
            self.selected_run_id = None;
            self.selected_stage_id = None;
            self.pending_log = None;
            self.log_page = None;
            self.log_error = None;
            return;
        };
        let run = self
            .selected_run_id
            .as_deref()
            .and_then(|id| cicd.runs.iter().find(|r| r.run_id == id))
            .or_else(|| cicd.runs.last());
        let Some(run) = run else {
            self.selected_run_id = None;
            self.selected_stage_id = None;
            return;
        };
        if self.selected_run_id.as_deref() != Some(run.run_id.as_str()) {
            self.selected_run_id = Some(run.run_id.clone());
            self.selected_stage_id = None;
            self.log_page = None;
            self.log_error = None;
            self.pending_log = None;
        }
        let stage = self
            .selected_stage_id
            .as_deref()
            .and_then(|sid| run.stages.iter().find(|s| s.stage_id == sid))
            .or_else(|| default_stage(run));
        if let Some(stage) = stage {
            if self.selected_stage_id.as_deref() != Some(stage.stage_id.as_str()) {
                self.selected_stage_id = Some(stage.stage_id.clone());
                self.selected_view = default_view_for_stage(stage);
                self.log_page = None;
                self.log_error = None;
                self.pending_log = None;
            }
        } else {
            self.selected_stage_id = None;
        }
    }

    pub(in crate::model::agents) fn select_run(
        &mut self,
        task: &WorkTaskDetail,
        correlation_id: &str,
        run_id: &str,
        req_id: String,
        effects: &mut Vec<UiEffect>,
    ) {
        if task.correlation_id != correlation_id {
            return;
        }
        let Some(cicd) = task.correlation_cicd.as_ref() else {
            return;
        };
        let Some(run) = cicd.runs.iter().find(|r| r.run_id == run_id) else {
            return;
        };
        self.selected_run_id = Some(run.run_id.clone());
        let stage = default_stage(run);
        self.selected_stage_id = stage.map(|s| s.stage_id.clone());
        self.selected_view = stage.map_or(WorkCicdStageView::Errors, default_view_for_stage);
        self.log_page = None;
        self.log_error = None;
        self.pending_log = None;
        if let Some(stage) = stage {
            if self.selected_view == WorkCicdStageView::Console && stage.has_console_log {
                self.maybe_fetch_log(task, run, stage, self.selected_view, None, req_id, effects);
            }
        }
    }

    pub(in crate::model::agents) fn select_stage(
        &mut self,
        task: &WorkTaskDetail,
        correlation_id: &str,
        run_id: &str,
        stage_id: &str,
        req_id: String,
        effects: &mut Vec<UiEffect>,
    ) {
        if task.correlation_id != correlation_id {
            return;
        }
        let Some(cicd) = task.correlation_cicd.as_ref() else {
            return;
        };
        let Some(run) = cicd.runs.iter().find(|r| r.run_id == run_id) else {
            return;
        };
        let Some(stage) = run.stages.iter().find(|s| s.stage_id == stage_id) else {
            return;
        };
        self.selected_run_id = Some(run.run_id.clone());
        self.selected_stage_id = Some(stage.stage_id.clone());
        self.selected_view = default_view_for_stage(stage);
        self.log_page = None;
        self.log_error = None;
        self.pending_log = None;
        if self.selected_view == WorkCicdStageView::Console && stage.has_console_log {
            self.maybe_fetch_log(task, run, stage, self.selected_view, None, req_id, effects);
        }
    }

    pub(in crate::model::agents) fn select_view(
        &mut self,
        task: &WorkTaskDetail,
        target: CicdStageRef<'_>,
        view: WorkCicdStageView,
        req_id: String,
        effects: &mut Vec<UiEffect>,
    ) {
        if task.correlation_id != target.correlation_id {
            return;
        }
        let Some(cicd) = task.correlation_cicd.as_ref() else {
            return;
        };
        let Some(run) = cicd.runs.iter().find(|r| r.run_id == target.run_id) else {
            return;
        };
        let Some(stage) = run.stages.iter().find(|s| s.stage_id == target.stage_id) else {
            return;
        };
        self.selected_run_id = Some(run.run_id.clone());
        self.selected_stage_id = Some(stage.stage_id.clone());
        self.selected_view = view;
        self.log_page = None;
        self.log_error = None;
        self.pending_log = None;
        if stage.has_console_log || view == WorkCicdStageView::Console {
            self.maybe_fetch_log(task, run, stage, view, None, req_id, effects);
        }
    }

    pub(in crate::model::agents) fn request_page(
        &mut self,
        task: &WorkTaskDetail,
        target: CicdStageRef<'_>,
        view: WorkCicdStageView,
        cursor: Option<String>,
        req_id: String,
        effects: &mut Vec<UiEffect>,
    ) {
        if task.correlation_id != target.correlation_id {
            return;
        }
        let Some(cicd) = task.correlation_cicd.as_ref() else {
            return;
        };
        let Some(run) = cicd.runs.iter().find(|r| r.run_id == target.run_id) else {
            return;
        };
        let Some(stage) = run.stages.iter().find(|s| s.stage_id == target.stage_id) else {
            return;
        };
        self.selected_run_id = Some(run.run_id.clone());
        self.selected_stage_id = Some(stage.stage_id.clone());
        self.selected_view = view;
        self.maybe_fetch_log(task, run, stage, view, cursor, req_id, effects);
    }

    #[allow(clippy::too_many_arguments)]
    fn maybe_fetch_log(
        &mut self,
        task: &WorkTaskDetail,
        run: &WorkCicdRun,
        stage: &WorkCicdStage,
        view: WorkCicdStageView,
        cursor: Option<String>,
        req_id: String,
        effects: &mut Vec<UiEffect>,
    ) {
        let Some(action_id) = run.action_id.as_ref() else {
            return;
        };
        if !stage.has_console_log && view == WorkCicdStageView::Console {
            return;
        }
        let request = WorkRequest::WorkCicdStageLog {
            request_id: req_id,
            project_alias: task.project_alias.clone(),
            task_id: task.task_id.clone(),
            correlation_id: task.correlation_id.clone(),
            action_id: action_id.clone(),
            stage_id: stage.stage_id.clone(),
            view,
            cursor,
            limit_bytes: MAX_CICD_STAGE_LOG_PAGE_BYTES,
        };
        if request.is_valid() {
            self.pending_log = Some(request.clone());
            self.log_error = None;
            effects.push(UiEffect::Work(request));
        }
    }

    pub(in crate::model::agents) fn complete(
        &mut self,
        response: WorkResponse,
        task: Option<&WorkTaskDetail>,
    ) {
        let Some(request) = self
            .pending_log
            .as_ref()
            .filter(|req| req.request_id() == response.request_id())
            .cloned()
        else {
            return;
        };
        let status = match &response {
            WorkResponse::WorkFailed { code, .. } => code.status(),
            _ => 200,
        };
        self.pending_log = None;
        if !response.valid_for(&request, status) {
            self.log_error = Some("Rejected an inconsistent stage log response.".into());
            return;
        }
        match response {
            WorkResponse::WorkCicdStageLogPage {
                project_alias,
                task_id,
                correlation_id,
                action_id,
                stage_id,
                view,
                content,
                truncated,
                total_bytes,
                byte_offset,
                next_cursor,
                prev_cursor,
                tests_passed,
                tests_failed,
                tests_skipped,
                test_cases,
                error_excerpt,
                ..
            } => {
                // Reject stale replies if task/correlation/stage/view moved on.
                let still_current = task.is_some_and(|t| {
                    t.project_alias == project_alias
                        && t.task_id == task_id
                        && t.correlation_id == correlation_id
                }) && self.selected_stage_id.as_deref()
                    == Some(stage_id.as_str())
                    && self.selected_view == view;
                if !still_current {
                    return;
                }
                self.log_error = None;
                self.log_page = Some(CicdLogPageState {
                    action_id,
                    stage_id,
                    view,
                    content,
                    truncated,
                    total_bytes,
                    byte_offset,
                    next_cursor,
                    prev_cursor,
                    tests_passed,
                    tests_failed,
                    tests_skipped,
                    test_cases,
                    error_excerpt,
                });
            }
            WorkResponse::WorkFailed { code, .. } => {
                self.log_error = Some(
                    match code {
                        WorkFailure::NotFound => {
                            "No persisted stage log is stored for this stage yet."
                        }
                        WorkFailure::Denied => "Stage log access was denied for this correlation.",
                        WorkFailure::ResultMismatch => {
                            "Stage log changed while paging. Select the stage again to refresh."
                        }
                        _ => "Stage log is temporarily unavailable.",
                    }
                    .into(),
                );
            }
            _ => {}
        }
    }

    pub(in crate::model::agents) fn project_overview(
        view: &mut ViewModel,
        active: bool,
        overview: bool,
        project: &str,
        catalog: Option<&WorkCatalog>,
        now_ms: u64,
    ) {
        let branches: Vec<&AgentBranchState> = catalog
            .map(|c| {
                c.agent_branches
                    .iter()
                    .filter(|b| project.is_empty() || b.project_alias == project)
                    .collect()
            })
            .unwrap_or_default();
        let show = active && overview && !branches.is_empty();
        view.visibility.push(visible("agents-branches-panel", show));
        let mut summary_rows = Vec::new();
        let mut exact_rows = Vec::new();
        for b in &branches {
            let main_part = match (&b.fetched_main_sha, &b.fetched_main_at) {
                (Some(sha), Some(at)) => {
                    format!("main {} ({})", short_sha(sha), relative_time(at, now_ms))
                }
                (Some(sha), None) => format!("main {}", short_sha(sha)),
                _ => "main not fetched yet".into(),
            };
            let owner_part = branch_owner_summary(b, None, false);
            summary_rows.push(Property {
                label: format!("{} · {}", b.agent_profile, b.branch_name),
                value: format!(
                    "{} · {} · {} · {}",
                    b.sync_status.label(),
                    main_part,
                    b.cache_status.label(),
                    owner_part
                ),
            });
            exact_rows.push(Property {
                label: format!("{} ({})", b.agent_profile, b.branch_name),
                value: format!(
                    "scope={} · fetched={} · head={} · cache={}",
                    b.branch_scope,
                    b.fetched_main_at.as_deref().unwrap_or("none"),
                    b.head_commit_sha
                        .as_deref()
                        .map(short_sha)
                        .unwrap_or("none"),
                    b.cache_updated_at.as_deref().unwrap_or("none"),
                ),
            });
        }
        view.tables.push(TableBinding {
            id: "agents-branches-list",
            rows: summary_rows,
        });
        view.tables.push(TableBinding {
            id: "agents-branches-exact",
            rows: exact_rows,
        });
    }
}
