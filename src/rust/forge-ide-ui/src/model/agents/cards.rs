use super::presentation::{
    compact_counter, group_counter, model_title, relative_time, short_time,
};
use crate::{protocol::*, view::*};

pub(super) fn mode_value(mode: WorkMode) -> &'static str {
    match mode {
        WorkMode::Plan => "plan",
        WorkMode::Review => "review",
        WorkMode::Implement => "implement",
    }
}
pub(super) fn review_stage(stage: &str) -> &str {
    match stage {
        "waiting_for_result" => "Waiting for agent result",
        "queued" | "pending" => "Review queued",
        "checking" | "running" | "verifying" | "verification_pending" => "Verifying candidate",
        "repair_queued" | "repair" => "Repair queued",
        "retry_infrastructure" => "Verification retry queued",
        "repairing" => "Agent repairing",
        "awaiting_decision" => "Awaiting independent review",
        "hosted_pending" | "waiting_hosted" => "Hosted checks pending",
        "hosted_failed" => "Hosted checks failed",
        "approved" => "Local review approved",
        "passed" | "ready" | "complete" => "Passed",
        "failed" => "Failed",
        "handoff" | "escalated" => "Coordinator handoff",
        "infrastructure_failed" => "Verification infrastructure needs attention",
        "unavailable" => "Unavailable",
        "needs_reconcile" => "Reconciliation required",
        "revise_plan" => "Plan revision required",
        "cancelled" => "Cancelled",
        _ => stage,
    }
}
pub(super) fn draft_text(value: &str, max: usize) -> bool {
    value.len() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !"\r\n\t".contains(c))
}
pub(super) fn json_text_size(value: &str) -> usize {
    2 + value
        .bytes()
        .map(|b| match b {
            b'"' | b'\\' | b'\t' | b'\r' | b'\n' => 2,
            _ => 1,
        })
        .sum::<usize>()
}
pub(super) fn rekey(mut request: WorkRequest, id: String) -> WorkRequest {
    match &mut request {
        WorkRequest::WorkCatalog { request_id, .. }
        | WorkRequest::WorkSubmit { request_id, .. }
        | WorkRequest::WorkGet { request_id, .. }
        | WorkRequest::WorkList { request_id, .. }
        | WorkRequest::WorkEvents { request_id, .. }
        | WorkRequest::WorkCancel { request_id, .. }
        | WorkRequest::WorkResult { request_id, .. }
        | WorkRequest::WorkAccept { request_id, .. }
        | WorkRequest::WorkResume { request_id, .. }
        | WorkRequest::WorkPlanDecide { request_id, .. }
        | WorkRequest::WorkReviewDecide { request_id, .. }
        | WorkRequest::WorkRepair { request_id, .. }
        | WorkRequest::WorkPublicationRetry { request_id, .. }
        | WorkRequest::WorkCicdStageLog { request_id, .. } => *request_id = id,
    };
    request
}
pub(super) fn badge(label: impl Into<String>, tone: BadgeTone) -> BadgeView {
    BadgeView {
        label: label.into(),
        tone,
    }
}
pub(super) fn task_badge(status: WorkStatus) -> BadgeView {
    badge(
        status.label(),
        match status {
            WorkStatus::Completed => BadgeTone::Success,
            WorkStatus::Running | WorkStatus::AwaitingReview => BadgeTone::Accent,
            WorkStatus::Failed => BadgeTone::Error,
            WorkStatus::CancelRequested
            | WorkStatus::QuotaBlocked
            | WorkStatus::BlockedAuth
            | WorkStatus::BlockedPermission
            | WorkStatus::NeedsReconcile => BadgeTone::Warning,
            _ => BadgeTone::Neutral,
        },
    )
}
pub(super) fn timestamp(value: &str, now: u64) -> TimeView {
    TimeView {
        label: relative_time(value, now),
        exact: Some(value.into()),
    }
}
pub(super) fn provider_card(
    p: &ProviderUsage,
    selected: bool,
    now: u64,
    refresh_disabled: bool,
    project: &str,
) -> MetricCard {
    let state = if matches!(
        p.worker_state,
        UsageWorkerState::Offline | UsageWorkerState::Unknown
    ) && p.last_error.as_deref() == Some("setup_required")
    {
        badge("Setup required", BadgeTone::Warning)
    } else {
        match p.worker_state {
            UsageWorkerState::Idle => badge("Idle", BadgeTone::Neutral),
            UsageWorkerState::Running => badge("Running", BadgeTone::Accent),
            UsageWorkerState::Offline => badge("Offline", BadgeTone::Warning),
            UsageWorkerState::Unknown => badge("Unknown", BadgeTone::Neutral),
        }
    };
    let observation = badge(
        p.snapshot_state.label(),
        match p.snapshot_state {
            UsageSnapshotState::Fresh => BadgeTone::Success,
            UsageSnapshotState::Stale | UsageSnapshotState::AuthRequired => BadgeTone::Warning,
            UsageSnapshotState::Unavailable => BadgeTone::Error,
            UsageSnapshotState::Unknown => BadgeTone::Neutral,
        },
    );
    let quota_state = match p.allowance.state {
        UsageAllowanceState::Available => None,
        UsageAllowanceState::Unsupported | UsageAllowanceState::Unknown => {
            Some(badge("Not reported", BadgeTone::Neutral))
        }
        UsageAllowanceState::AuthRequired => Some(badge("Sign in required", BadgeTone::Warning)),
        UsageAllowanceState::Unavailable => Some(badge("Unavailable", BadgeTone::Warning)),
    };
    let metrics = [
        ("Total", &p.jobs.total_tokens),
        ("In", &p.jobs.input_tokens),
        ("Out", &p.jobs.output_tokens),
        ("Cached", &p.jobs.cached_input_tokens),
    ]
    .into_iter()
    .map(|(label, value)| MetricView {
        label: label.into(),
        value: compact_counter(value),
        exact: group_counter(value),
    })
    .collect();
    let mut details = vec![
        MetricProperty {
            label: "Provider / source".into(),
            value: format!("{} / {}", p.provider.label(), p.source),
            code: true,
        },
        MetricProperty {
            label: "Model".into(),
            value: p.model.clone(),
            code: true,
        },
        MetricProperty {
            label: "Version".into(),
            value: p.version.clone(),
            code: true,
        },
        MetricProperty {
            label: "Observed".into(),
            value: p
                .observed_at
                .as_deref()
                .map_or_else(|| "Unknown".into(), short_time),
            code: false,
        },
        MetricProperty {
            label: "Exact observation (UTC)".into(),
            value: p.observed_at.clone().unwrap_or_else(|| "Unknown".into()),
            code: true,
        },
        MetricProperty {
            label: "Accounting coverage".into(),
            value: format!(
                "{} known attempts · {} unknown attempts",
                p.jobs.known_attempts, p.jobs.unknown_attempts
            ),
            code: false,
        },
        MetricProperty {
            label: "Account activity (separate scope)".into(),
            value: format!(
                "Lifetime tokens: {} · {} daily observations",
                group_counter(&p.account_activity.lifetime_tokens),
                p.account_activity.daily.len()
            ),
            code: false,
        },
        MetricProperty {
            label: "Provider permission to use".into(),
            value: match p.allowance.ordinary_usage_allowed {
                Some(true) => "Allowed",
                Some(false) => "Not allowed",
                None => "Unknown",
            }
            .into(),
            code: false,
        },
        MetricProperty {
            label: "Last refresh error".into(),
            value: p
                .last_error
                .clone()
                .unwrap_or_else(|| "None reported".into()),
            code: true,
        },
    ];
    for (label, value) in [
        ("Total tokens", &p.jobs.total_tokens),
        ("Input tokens", &p.jobs.input_tokens),
        ("Output tokens", &p.jobs.output_tokens),
        ("Cached input tokens", &p.jobs.cached_input_tokens),
    ] {
        details.push(MetricProperty {
            label: label.into(),
            value: value.clone().unwrap_or_else(|| "Unknown".into()),
            code: true,
        });
    }
    MetricCard {
        id: p.alias.clone(),
        title: model_title(&p.label, &p.model),
        slug: p.alias.clone(),
        selected,
        state,
        observation,
        observed: p.observed_at.as_deref().map_or(
            TimeView {
                label: "Not observed".into(),
                exact: None,
            },
            |v| {
                let mut t = timestamp(v, now);
                t.label = format!("Updated {}", t.label);
                t
            },
        ),
        quota_state,
        quota_message: match p.allowance.state {
            UsageAllowanceState::Unsupported => {
                "This provider does not expose account allowance.".into()
            }
            UsageAllowanceState::Unknown => "No verified allowance observation.".into(),
            UsageAllowanceState::AuthRequired => "Sign in to view provider allowance.".into(),
            UsageAllowanceState::Unavailable => "Allowance could not be refreshed.".into(),
            UsageAllowanceState::Available if p.allowance.buckets.is_empty() => {
                "No quota windows reported.".into()
            }
            _ => String::new(),
        },
        quotas: p
            .allowance
            .buckets
            .iter()
            .map(|b| QuotaView {
                label: b.label.clone(),
                accessible_label: format!("{} quota used", b.label),
                percent: b.used_percent.map(|v| format!("{:.1}", v.value())),
                used_label: b.used_percent.map_or_else(
                    || "Usage unknown".into(),
                    |v| format!("{:.1}% used", v.value()),
                ),
                reset: b.resets_at.as_deref().map_or(
                    TimeView {
                        label: "Reset unknown".into(),
                        exact: None,
                    },
                    |v| TimeView {
                        label: format!("Resets {}", short_time(v)),
                        exact: Some(v.into()),
                    },
                ),
            })
            .collect(),
        select_label: format!("Select {} usage", model_title(&p.label, &p.model)),
        refresh_label: format!("Refresh {} usage", model_title(&p.label, &p.model)),
        details_label: "Accounting & source details".into(),
        scope_label: "Forge project tokens".into(),
        metrics,
        details,
        select: RowAction::SelectAgentUsage {
            agent_profile: p.alias.clone(),
        },
        refresh: RowAction::RefreshAgentProfile {
            agent_profile: p.alias.clone(),
            project_alias: project.into(),
        },
        refresh_disabled,
    }
}
pub(super) fn work_failure(code: WorkFailure) -> &'static str {
    match code {
        WorkFailure::InvalidRequest => "The task request was rejected. Check its fields.",
        WorkFailure::Denied => "This project, profile or mode is not authorized.",
        WorkFailure::NotFound => "This task is not available in the selected project.",
        WorkFailure::IdempotencyConflict => {
            "The saved request identity conflicts with another intent."
        }
        WorkFailure::RevisionConflict => {
            "Task changed. Refresh its current revision before trying again."
        }
        WorkFailure::NotCancellable => "The task cannot be cancelled in its current state.",
        WorkFailure::QueueFull => {
            "The project queue is full. Wait for a task to finish, then retry."
        }
        WorkFailure::Unavailable => "The agent service is unavailable. Your draft is kept.",
        WorkFailure::ReconcileRequired => {
            "Trusted reconciliation is required before this task can continue."
        }
        WorkFailure::NotReviewable => "The result is not ready for acceptance.",
        WorkFailure::StaleReconciliation => {
            "The stop/workspace proof changed. Refresh before resuming."
        }
        WorkFailure::ResultMismatch => {
            "The accepted result changed. Refresh before reading another page."
        }
    }
}

pub(super) fn work_failure_reason(reason: WorkFailureReason) -> &'static str {
    match reason {
        WorkFailureReason::DefectTaskKind => "Task kind must be feature or defect.",
        WorkFailureReason::DefectTaskKindFilter => "Choose All kinds, Features, or Defects.",
        WorkFailureReason::DefectUnexpectedPayload => "Select defect when supplying defect fields.",
        WorkFailureReason::DefectFields => {
            "Supply the required defect fields and remove unknown fields."
        }
        WorkFailureReason::DefectSummary => "Supply a malfunction summary of at most 512 bytes.",
        WorkFailureReason::DefectLocation => {
            "Supply the repository path, function, and commit where the malfunction was observed."
        }
        WorkFailureReason::DefectLocationRepoPath => {
            "Supply a relative repository path without traversal, at most 1024 bytes."
        }
        WorkFailureReason::DefectLocationFunction => {
            "Supply the observed function, at most 512 bytes."
        }
        WorkFailureReason::DefectLocationCommit => {
            "Supply the full 40-character lowercase commit SHA."
        }
        WorkFailureReason::DefectObservedBehavior => {
            "Describe the observed behavior, at most 4096 bytes."
        }
        WorkFailureReason::DefectExpectedBehavior => {
            "Describe the expected behavior, at most 4096 bytes."
        }
        WorkFailureReason::DefectSeverity => {
            "Defect severity must be low, medium, high, or critical."
        }
        WorkFailureReason::DefectEvidence => "Supply evidence for the defect, at most 8192 bytes.",
        WorkFailureReason::DefectDiscoveringTaskId => {
            "The discovering task must exist in this authorized project."
        }
        WorkFailureReason::DefectDiscoveringWorkflowId => {
            "The discovering workflow must exist in this authorized project."
        }
        WorkFailureReason::BaseStale => {
            "The project base moved. Refresh the catalog and resubmit on the current base."
        }
        WorkFailureReason::PolicyStale => {
            "The workflow policy changed. Refresh the catalog and resubmit."
        }
        WorkFailureReason::PolicyMissing => {
            "This project requires its workflow policy. Refresh the catalog and resubmit."
        }
        WorkFailureReason::PolicyNotApplicable => {
            "No workflow policy applies to this project. Resubmit without one."
        }
        WorkFailureReason::WorkflowMode => "This project's workflow does not accept this mode.",
        WorkFailureReason::WorkflowProfile => {
            "This project's workflow requires its configured author profile."
        }
        WorkFailureReason::ModeNotGranted => "This mode is not authorized.",
        WorkFailureReason::ProfileNotGranted => "This agent profile is not authorized.",
        WorkFailureReason::ProfileDisabled => "This agent profile is disabled for execution.",
        WorkFailureReason::ProfileModeNotAllowed => {
            "This agent profile cannot run tasks in this mode."
        }
    }
}
