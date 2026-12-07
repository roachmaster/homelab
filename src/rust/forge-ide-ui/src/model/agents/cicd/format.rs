use crate::model::agents::cards::badge;
use crate::model::agents::presentation::relative_time;
use crate::protocol::{
    AgentBranchBlocker, AgentBranchCacheStatus, AgentBranchReservationStatus, AgentBranchState,
    AgentBranchSyncStatus, PipelineAvailability, PipelinePhase, PipelineStageState, WorkCicdRun,
    WorkCicdScope, WorkCicdStage, WorkCicdStageView, WorkCorrelationCicd, MAX_CICD_STAGES,
};
use crate::view::{BadgeTone, BadgeView, FlowStageState, Property};

pub(super) fn default_stage(run: &WorkCicdRun) -> Option<&WorkCicdStage> {
    run.stages
        .iter()
        .find(|s| s.status == PipelineStageState::Failed)
        .or_else(|| {
            run.stages
                .iter()
                .find(|s| s.status == PipelineStageState::Running)
        })
        .or_else(|| run.stages.first())
}

pub(super) fn default_view_for_stage(stage: &WorkCicdStage) -> WorkCicdStageView {
    if stage.status == PipelineStageState::Failed || stage.error_excerpt.is_some() {
        WorkCicdStageView::Errors
    } else if stage.tests_passed.is_some()
        || stage.tests_failed.is_some()
        || !stage.test_cases.is_empty()
    {
        WorkCicdStageView::Tests
    } else {
        WorkCicdStageView::Errors
    }
}

pub(super) fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

pub(super) fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

pub(super) fn format_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else {
        let secs = ms / 1000;
        format!("{}m {}s", secs / 60, secs % 60)
    }
}

pub(super) fn stage_glyph(status: PipelineStageState) -> &'static str {
    match status {
        PipelineStageState::Passed => "✓",
        PipelineStageState::Running => "●",
        PipelineStageState::Failed => "✕",
        PipelineStageState::Waiting => "○",
        PipelineStageState::Skipped | PipelineStageState::NotRun => "–",
        PipelineStageState::Unknown => "?",
    }
}

pub(super) fn stage_status_label(status: PipelineStageState) -> &'static str {
    match status {
        PipelineStageState::Passed => "Passed",
        PipelineStageState::Running => "Running",
        PipelineStageState::Failed => "Failed",
        PipelineStageState::Waiting => "Waiting",
        PipelineStageState::Skipped => "Skipped",
        PipelineStageState::NotRun => "Not run",
        PipelineStageState::Unknown => "Unknown",
    }
}

pub(super) fn stage_badge(status: PipelineStageState) -> BadgeView {
    let tone = match status {
        PipelineStageState::Passed => BadgeTone::Success,
        PipelineStageState::Running => BadgeTone::Accent,
        PipelineStageState::Failed => BadgeTone::Error,
        PipelineStageState::Waiting
        | PipelineStageState::Skipped
        | PipelineStageState::NotRun
        | PipelineStageState::Unknown => BadgeTone::Neutral,
    };
    badge(
        format!("{} {}", stage_glyph(status), stage_status_label(status)),
        tone,
    )
}

pub(super) fn map_stage_state(status: PipelineStageState) -> FlowStageState {
    match status {
        PipelineStageState::Passed => FlowStageState::Completed,
        PipelineStageState::Running => FlowStageState::Current,
        PipelineStageState::Failed => FlowStageState::Error,
        PipelineStageState::Skipped | PipelineStageState::NotRun => FlowStageState::Skipped,
        PipelineStageState::Waiting | PipelineStageState::Unknown => FlowStageState::Upcoming,
    }
}

pub(super) fn stage_metrics_label(stage: &WorkCicdStage) -> Option<String> {
    if let Some(failed) = stage.tests_failed.filter(|n| *n > 0) {
        let passed = stage.tests_passed.unwrap_or(0);
        return Some(format!("{failed} failed · {passed} passed"));
    }
    if let Some(passed) = stage.tests_passed {
        let total = passed
            .saturating_add(stage.tests_failed.unwrap_or(0))
            .saturating_add(stage.tests_skipped.unwrap_or(0));
        return Some(format!("{passed}/{total} tests"));
    }
    if stage.error_count > 0 {
        return Some(if stage.error_count == 1 {
            "1 error".into()
        } else {
            format!("{} errors", stage.error_count)
        });
    }
    None
}

pub(super) fn stage_dot_detail(stage: &WorkCicdStage) -> String {
    match stage.status {
        PipelineStageState::Failed => stage
            .returncode
            .map_or_else(|| "Failed".into(), |rc| format!("Failed (exit {rc})")),
        PipelineStageState::Running => "Running".into(),
        PipelineStageState::Passed => "Passed".into(),
        PipelineStageState::NotRun => "Not run".into(),
        PipelineStageState::Skipped => "Skipped".into(),
        PipelineStageState::Waiting => "Waiting".into(),
        PipelineStageState::Unknown => "Unknown".into(),
    }
}

pub(super) fn stage_meta_summary(stage: &WorkCicdStage) -> String {
    let mut parts = vec![stage_status_label(stage.status).to_string()];
    if let Some(d) = stage.duration_ms {
        parts.push(format_duration_ms(d));
    }
    if let Some(rc) = stage.returncode {
        parts.push(format!("exit {rc}"));
    }
    if let Some(passed) = stage.tests_passed {
        let failed = stage.tests_failed.unwrap_or(0);
        let skipped = stage.tests_skipped.unwrap_or(0);
        let fw = stage
            .test_framework
            .as_deref()
            .map(|f| format!(" ({f})"))
            .unwrap_or_default();
        parts.push(format!(
            "{passed} passed, {failed} failed, {skipped} skipped{fw}"
        ));
    }
    if stage.has_console_log {
        parts.push(format!("{} bytes log", stage.log_byte_count));
    }
    parts.join(" · ")
}

pub(super) fn run_summary_text(run: &WorkCicdRun) -> String {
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
    let total = run.stages.len().min(MAX_CICD_STAGES);
    let scope = match run.pipeline_scope {
        WorkCicdScope::Branch => "Branch CI",
        WorkCicdScope::Main => "Post-merge Main CI",
    };
    let phase = match run.phase {
        PipelinePhase::Preparing => "preparing",
        PipelinePhase::Running => "running",
        PipelinePhase::Finalizing => "finalizing",
        PipelinePhase::Complete => "complete",
        PipelinePhase::Unknown => "status unknown",
    };
    if run.availability == PipelineAvailability::NoRun || total == 0 {
        format!("{scope}: no stage progress recorded yet.")
    } else if failed > 0 {
        format!("{scope} ({phase}): {passed} of {total} stages passed, {failed} failed. Select any stage dot to inspect errors, tests, or console logs.")
    } else {
        format!("{scope} ({phase}): {passed} of {total} stages passed. Select any stage dot to inspect tests or console logs.")
    }
}

pub(super) fn empty_view_message(stage: &WorkCicdStage, view: WorkCicdStageView) -> String {
    if stage.status == PipelineStageState::Running || stage.status == PipelineStageState::Waiting {
        return "Stage is still running or waiting; diagnostics publish when the stage finishes."
            .into();
    }
    match view {
        WorkCicdStageView::Errors => {
            if stage.status == PipelineStageState::Failed {
                "Stage failed without a captured error excerpt; open Console to inspect raw output."
                    .into()
            } else {
                "0 errors recorded for this stage.".into()
            }
        }
        WorkCicdStageView::Tests => {
            if stage.tests_passed.is_none()
                && stage.tests_failed.is_none()
                && stage.test_cases.is_empty()
            {
                "Non-test stage (formatting, imports, compilation, or lint).".into()
            } else {
                "No individual test cases recorded.".into()
            }
        }
        WorkCicdStageView::Console => "No persisted console log is stored for this stage.".into(),
    }
}

pub(super) fn inline_stage_view(
    stage: &WorkCicdStage,
    view: WorkCicdStageView,
) -> (String, String) {
    match view {
        WorkCicdStageView::Errors => {
            if let Some(excerpt) = stage.error_excerpt.as_ref().filter(|e| !e.is_empty()) {
                (
                    "Redacted error excerpt from protected verification receipt.".into(),
                    excerpt.clone(),
                )
            } else {
                (empty_view_message(stage, view), String::new())
            }
        }
        WorkCicdStageView::Tests => {
            let mut lines = Vec::new();
            if stage.tests_passed.is_some()
                || stage.tests_failed.is_some()
                || stage.tests_skipped.is_some()
            {
                lines.push(format!(
                    "Tests{}: {} passed, {} failed, {} skipped",
                    stage
                        .test_framework
                        .as_deref()
                        .map(|f| format!(" ({f})"))
                        .unwrap_or_default(),
                    stage.tests_passed.unwrap_or(0),
                    stage.tests_failed.unwrap_or(0),
                    stage.tests_skipped.unwrap_or(0),
                ));
            }
            for case in &stage.test_cases {
                lines.push(format!("[{}] {}", case.status, case.name));
            }
            if lines.is_empty() {
                (empty_view_message(stage, view), String::new())
            } else {
                (
                    "Structured test summary from protected verification receipt.".into(),
                    lines.join("\n"),
                )
            }
        }
        WorkCicdStageView::Console => {
            if stage.has_console_log {
                (
                    format!(
                        "Console log available ({} bytes). Select Console to load bounded pages.",
                        stage.log_byte_count
                    ),
                    String::new(),
                )
            } else {
                (empty_view_message(stage, view), String::new())
            }
        }
    }
}

pub(super) fn sync_badge(b: &AgentBranchState) -> BadgeView {
    let tone = match b.sync_status {
        AgentBranchSyncStatus::SyncedWithMain => BadgeTone::Success,
        AgentBranchSyncStatus::Rebasing => BadgeTone::Accent,
        AgentBranchSyncStatus::BehindMain => BadgeTone::Warning,
        AgentBranchSyncStatus::Conflict => BadgeTone::Error,
        AgentBranchSyncStatus::Unknown => BadgeTone::Neutral,
    };
    badge(b.sync_status.label(), tone)
}

pub(super) fn cache_badge(b: &AgentBranchState) -> BadgeView {
    let tone = match b.cache_status {
        AgentBranchCacheStatus::HitBranch => BadgeTone::Success,
        AgentBranchCacheStatus::HitMain => BadgeTone::Accent,
        AgentBranchCacheStatus::Miss => BadgeTone::Warning,
        AgentBranchCacheStatus::Disabled | AgentBranchCacheStatus::Unknown => BadgeTone::Neutral,
    };
    badge(b.cache_status.label(), tone)
}

pub(super) fn branch_owner_summary(
    b: &AgentBranchState,
    current_task_id: Option<&str>,
    waiting_on_owner: bool,
) -> String {
    if b.reservation_blocker == Some(AgentBranchBlocker::OpenPrAwaitingClosure) {
        return "Waiting on open PR closure".into();
    }
    if waiting_on_owner {
        return match b.active_task_id.as_deref() {
            Some(tid) => format!("Waiting on task {}", short_id(tid)),
            None => "Waiting on branch owner".into(),
        };
    }
    match b.reservation_status {
        AgentBranchReservationStatus::Idle => "Idle".into(),
        AgentBranchReservationStatus::Active => match b.active_task_id.as_deref() {
            Some(tid) if current_task_id == Some(tid) => "Owned by this task".into(),
            Some(tid) => format!("Owned by task {}", short_id(tid)),
            None => "Active".into(),
        },
    }
}

pub(super) fn owner_badge(
    b: &AgentBranchState,
    current_task_id: Option<&str>,
    waiting_on_owner: bool,
) -> BadgeView {
    let label = branch_owner_summary(b, current_task_id, waiting_on_owner);
    let tone = if b.reservation_blocker == Some(AgentBranchBlocker::OpenPrAwaitingClosure)
        || waiting_on_owner
    {
        BadgeTone::Warning
    } else if b.reservation_status == AgentBranchReservationStatus::Active {
        BadgeTone::Accent
    } else {
        BadgeTone::Neutral
    };
    badge(label, tone)
}

pub(super) fn branch_trunk_meta(
    branch: Option<&AgentBranchState>,
    waiting_on_owner: bool,
    now_ms: u64,
) -> String {
    let Some(b) = branch else {
        return "Persistent branch metadata not recorded yet.".into();
    };
    let mut parts = Vec::new();
    match (&b.fetched_main_sha, &b.fetched_main_at) {
        (Some(sha), Some(at)) => parts.push(format!(
            "Fetched main {} ({})",
            short_sha(sha),
            relative_time(at, now_ms)
        )),
        (Some(sha), None) => parts.push(format!("Fetched main {}", short_sha(sha))),
        _ => parts.push("main not fetched yet".into()),
    }
    if let Some(head) = b.head_commit_sha.as_deref() {
        parts.push(format!("branch head {}", short_sha(head)));
    }
    if !b.conflict_paths.is_empty() {
        parts.push(format!("conflicts: {}", b.conflict_paths.join(", ")));
    }
    if b.reservation_blocker == Some(AgentBranchBlocker::OpenPrAwaitingClosure) {
        parts.push("Branch remains reserved until its open PR closes on GitHub.".into());
    } else if waiting_on_owner {
        parts.push(
            "Queued cleanly until the active workflow releases this persistent branch.".into(),
        );
    }
    parts.join(" · ")
}

pub(super) fn branch_detail_facts(
    branch: Option<&AgentBranchState>,
    cicd: &WorkCorrelationCicd,
) -> Vec<Property> {
    let mut rows = vec![Property {
        label: "Correlation ID".into(),
        value: cicd.correlation_id.clone(),
    }];
    if let Some(b) = branch {
        rows.push(Property {
            label: "Persistent branch".into(),
            value: b.branch_name.clone(),
        });
        rows.push(Property {
            label: "Jenkins cache scope".into(),
            value: b.branch_scope.clone(),
        });
        if let Some(sha) = b.fetched_main_sha.as_deref() {
            rows.push(Property {
                label: "Fetched main SHA".into(),
                value: sha.into(),
            });
        }
        if let Some(at) = b.fetched_main_at.as_deref() {
            rows.push(Property {
                label: "Fetched main at (UTC)".into(),
                value: at.into(),
            });
        }
        if let Some(at) = b.cache_updated_at.as_deref() {
            rows.push(Property {
                label: "Cache updated (UTC)".into(),
                value: at.into(),
            });
        }
        if let Some(pr) = b.active_pr_url.as_deref() {
            rows.push(Property {
                label: "Active pull request".into(),
                value: pr.into(),
            });
        }
    }
    rows
}
