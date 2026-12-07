use super::format::{
    branch_detail_facts, branch_trunk_meta, cache_badge, default_stage, empty_view_message,
    format_duration_ms, inline_stage_view, map_stage_state, owner_badge, run_summary_text,
    short_sha, stage_badge, stage_dot_detail, stage_glyph, stage_meta_summary, stage_metrics_label,
    stage_status_label, sync_badge,
};
use super::state::CicdState;
use crate::model::agents::cards::{badge, timestamp};
use crate::model::agents::{text, visible};
use crate::protocol::{PipelineStageState, WorkCicdStageView, WorkTaskDetail, MAX_CICD_STAGES};
use crate::view::{
    BadgeBinding, BadgeTone, ButtonBinding, FlowDiagramBinding, FlowStageNode, ListBinding,
    Property, RowAction, RowIcon, RowSummary, RowView, TableBinding, TimeView, ViewModel,
};

impl CicdState {
    pub(in crate::model::agents) fn project_reader(
        &self,
        view: &mut ViewModel,
        active: bool,
        reader: bool,
        task: Option<&WorkTaskDetail>,
        now_ms: u64,
    ) {
        let cicd = task.and_then(|t| t.correlation_cicd.as_ref());
        let show = active && reader && cicd.is_some();
        view.visibility.push(visible("agents-cicd-panel", show));

        let Some((task, cicd)) = task.zip(cicd) else {
            view.visibility
                .push(visible("agents-cicd-inspector", false));
            return;
        };

        // 1. Branch & trunk header
        let branch = cicd.branch_state.as_ref();
        let branch_label = branch
            .map(|b| b.branch_name.clone())
            .unwrap_or_else(|| format!("forge/agent/{}", task.agent_profile));
        view.texts.push(text("agents-cicd-branch", branch_label));
        view.badges.push(BadgeBinding {
            id: "agents-cicd-sync",
            badge: branch.map_or_else(|| badge("Sync unknown", BadgeTone::Neutral), sync_badge),
        });
        view.badges.push(BadgeBinding {
            id: "agents-cicd-cache",
            badge: branch.map_or_else(|| badge("Cache unknown", BadgeTone::Neutral), cache_badge),
        });
        view.badges.push(BadgeBinding {
            id: "agents-cicd-owner",
            badge: branch.map_or_else(
                || badge("Idle", BadgeTone::Neutral),
                |b| owner_badge(b, Some(&task.task_id), cicd.waiting_on_branch_owner),
            ),
        });
        view.texts.push(text(
            "agents-cicd-trunk-meta",
            branch_trunk_meta(branch, cicd.waiting_on_branch_owner, now_ms),
        ));
        view.tables.push(TableBinding {
            id: "agents-cicd-details-facts",
            rows: branch_detail_facts(branch, cicd),
        });

        // 2. Run selector list
        let selected_run = self
            .selected_run_id
            .as_deref()
            .and_then(|id| cicd.runs.iter().find(|r| r.run_id == id))
            .or_else(|| cicd.runs.last());
        let run_rows: Vec<RowView> = cicd
            .runs
            .iter()
            .map(|run| {
                let is_selected = selected_run.is_some_and(|sel| sel.run_id == run.run_id);
                let title = match run.build_number {
                    Some(n) => format!("{} #{n}", run.pipeline_scope.label()),
                    None => format!("{} · {}", run.pipeline_scope.label(), run.job_name),
                };
                let passed = run
                    .stages
                    .iter()
                    .filter(|s| s.status == PipelineStageState::Passed)
                    .count();
                let failed = run
                    .stages
                    .iter()
                    .filter(|s| s.status == PipelineStageState::Failed)
                    .count();
                let secondary = if failed > 0 {
                    format!("{passed}/{} passed · {failed} failed", run.stages.len())
                } else {
                    format!("{passed}/{} stages passed", run.stages.len())
                };
                let time_str = run.completed_at.as_deref().or(run.started_at.as_deref());
                RowView {
                    id: run.run_id.clone(),
                    label: title,
                    glyph: stage_glyph(run.status).into(),
                    icon: RowIcon::Symbol,
                    kind_label: run.pipeline_scope.label(),
                    parent: None,
                    secondary,
                    depth: 0,
                    selected: is_selected,
                    expanded: None,
                    action: RowAction::SelectCicdRun {
                        task_id: task.task_id.clone(),
                        correlation_id: cicd.correlation_id.clone(),
                        run_id: run.run_id.clone(),
                    },
                    toggle: None,
                    summary: Some(RowSummary {
                        badge: stage_badge(run.status),
                        tag: run
                            .commit_sha
                            .as_deref()
                            .map(short_sha)
                            .unwrap_or("pending")
                            .into(),
                        time: time_str.map_or_else(
                            || TimeView {
                                label: "pending".into(),
                                exact: None,
                            },
                            |ts| timestamp(ts, now_ms),
                        ),
                    }),
                }
            })
            .collect();
        view.lists.push(ListBinding {
            id: "agents-cicd-runs",
            context: Some(format!("{}:{}", task.task_id, cicd.correlation_id)),
            rows: run_rows,
            empty_message: "No Jenkins CI/CD runs recorded for this correlation yet.".into(),
        });

        // 3. Interactive stage dots (FlowDiagramBinding)
        let selected_stage = selected_run.and_then(|run| {
            self.selected_stage_id
                .as_deref()
                .and_then(|sid| run.stages.iter().find(|s| s.stage_id == sid))
                .or_else(|| default_stage(run))
        });
        if let Some(run) = selected_run {
            let nodes: Vec<FlowStageNode> = run
                .stages
                .iter()
                .take(MAX_CICD_STAGES)
                .map(|stage| {
                    let is_selected =
                        selected_stage.is_some_and(|sel| sel.stage_id == stage.stage_id);
                    FlowStageNode {
                        id: stage.stage_id.clone(),
                        label: stage.label.clone(),
                        state: map_stage_state(stage.status),
                        current: stage.status == PipelineStageState::Running,
                        selected: is_selected,
                        action: Some(RowAction::SelectCicdStage {
                            task_id: task.task_id.clone(),
                            correlation_id: cicd.correlation_id.clone(),
                            run_id: run.run_id.clone(),
                            stage_id: stage.stage_id.clone(),
                        }),
                        metrics_label: stage_metrics_label(stage),
                        count_label: stage.duration_ms.map(format_duration_ms),
                        detail: stage_dot_detail(stage),
                        time: None,
                    }
                })
                .collect();
            let run_title = match run.build_number {
                Some(n) => format!("{} #{n}", run.pipeline_scope.label()),
                None => run.pipeline_scope.label().into(),
            };
            view.flow_diagrams.push(FlowDiagramBinding {
                id: "agents-cicd-stages-diagram",
                track_label: format!("{run_title} stages"),
                current_badge: stage_badge(run.status),
                summary: run_summary_text(run),
                nodes,
                branches: Vec::new(),
                trace_label: String::new(),
                trace_hops: Vec::new(),
                empty_message: "Stage details will appear once Jenkins reports stage progress."
                    .into(),
            });
        } else {
            view.flow_diagrams.push(FlowDiagramBinding {
                id: "agents-cicd-stages-diagram",
                track_label: "CI/CD stages".into(),
                current_badge: badge("No runs yet", BadgeTone::Neutral),
                summary: "No Jenkins CI/CD run has started for this correlation yet.".into(),
                nodes: Vec::new(),
                branches: Vec::new(),
                trace_label: String::new(),
                trace_hops: Vec::new(),
                empty_message: "No Jenkins CI/CD run has started for this correlation yet.".into(),
            });
        }

        // 4. Stage inspector
        let Some((run, stage)) = selected_run.zip(selected_stage) else {
            view.visibility
                .push(visible("agents-cicd-inspector", false));
            return;
        };
        view.visibility.push(visible("agents-cicd-inspector", show));
        view.texts
            .push(text("agents-cicd-stage-heading", stage.label.clone()));
        view.badges.push(BadgeBinding {
            id: "agents-cicd-stage-status",
            badge: stage_badge(stage.status),
        });
        view.texts
            .push(text("agents-cicd-stage-meta", stage_meta_summary(stage)));

        // Sub-phases table
        let sub_rows: Vec<Property> = stage
            .sub_phases
            .iter()
            .map(|sp| {
                let mut parts = vec![stage_status_label(sp.status).to_string()];
                if let Some(d) = sp.duration_ms {
                    parts.push(format_duration_ms(d));
                }
                if let Some(rc) = sp.returncode {
                    parts.push(format!("exit {rc}"));
                }
                if let (Some(p), Some(f)) = (sp.tests_passed, sp.tests_failed) {
                    parts.push(format!("{p} passed, {f} failed"));
                }
                Property {
                    label: sp.label.clone(),
                    value: parts.join(" · "),
                }
            })
            .collect();
        view.visibility.push(visible(
            "agents-cicd-subphases-panel",
            show && !sub_rows.is_empty(),
        ));
        view.tables.push(TableBinding {
            id: "agents-cicd-subphases",
            rows: sub_rows,
        });

        // Mode toggles
        for (btn_id, mode) in [
            ("agents-cicd-tab-errors", WorkCicdStageView::Errors),
            ("agents-cicd-tab-tests", WorkCicdStageView::Tests),
            ("agents-cicd-tab-console", WorkCicdStageView::Console),
        ] {
            view.buttons.push(ButtonBinding {
                id: btn_id,
                disabled: false,
                pressed: Some(self.selected_view == mode),
                action: Some(RowAction::SelectCicdStageView {
                    task_id: task.task_id.clone(),
                    correlation_id: cicd.correlation_id.clone(),
                    run_id: run.run_id.clone(),
                    stage_id: stage.stage_id.clone(),
                    view: mode,
                }),
            });
        }

        // Inspector viewer status + content + paging
        let matching_page = self.log_page.as_ref().filter(|p| {
            p.stage_id == stage.stage_id
                && p.view == self.selected_view
                && run.action_id.as_deref() == Some(p.action_id.as_str())
        });
        let loading = self.pending_log.is_some();
        let (log_status, log_content, prev_cursor, next_cursor) = if loading {
            ("Loading stage details…".into(), String::new(), None, None)
        } else if let Some(err) = self.log_error.as_ref() {
            (err.clone(), String::new(), None, None)
        } else if let Some(page) = matching_page {
            let status = if page.total_bytes == 0 {
                empty_view_message(stage, self.selected_view)
            } else {
                let end = page.byte_offset.saturating_add(page.content.len() as u64);
                if page.truncated {
                    format!(
                        "Showing bytes {}–{} of {} (truncated page; use Next page).",
                        page.byte_offset, end, page.total_bytes
                    )
                } else {
                    format!(
                        "Showing bytes {}–{} of {}.",
                        page.byte_offset, end, page.total_bytes
                    )
                }
            };
            (
                status,
                page.content.clone(),
                page.prev_cursor.clone(),
                page.next_cursor.clone(),
            )
        } else {
            let (status, content) = inline_stage_view(stage, self.selected_view);
            (status, content, None, None)
        };
        view.texts.push(text("agents-cicd-log-status", log_status));
        view.texts
            .push(text("agents-cicd-log-content", log_content));
        view.buttons.push(ButtonBinding {
            id: "agents-cicd-log-prev",
            disabled: loading || prev_cursor.is_none(),
            pressed: None,
            action: prev_cursor.map(|cursor| RowAction::CicdStageLogPage {
                task_id: task.task_id.clone(),
                correlation_id: cicd.correlation_id.clone(),
                run_id: run.run_id.clone(),
                stage_id: stage.stage_id.clone(),
                view: self.selected_view,
                cursor: Some(cursor),
            }),
        });
        view.buttons.push(ButtonBinding {
            id: "agents-cicd-log-next",
            disabled: loading || next_cursor.is_none(),
            pressed: None,
            action: next_cursor.map(|cursor| RowAction::CicdStageLogPage {
                task_id: task.task_id.clone(),
                correlation_id: cicd.correlation_id.clone(),
                run_id: run.run_id.clone(),
                stage_id: stage.stage_id.clone(),
                view: self.selected_view,
                cursor: Some(cursor),
            }),
        });
    }
}
