use super::helpers::{
    append_recovery_branch, compact_note, downstream_node, infer_standalone_halt_stage, prior_node,
    standalone_stats, stats_count_label, stats_seq_suffix,
};
use super::trace::{
    is_linked_repair_task, is_linked_reviewer_task, status_exception, StageKey, StageStats,
    StageTrace,
};
use crate::model::agents::cards::{badge, review_stage, task_badge, timestamp};
use crate::protocol::{WorkMode, WorkPublicationStatus, WorkStatus, WorkTaskDetail};
use crate::view::{
    BadgeTone, FlowBranch, FlowBranchKind, FlowDiagramBinding, FlowStageNode, FlowStageState,
};

pub(super) fn build_standalone_implement_diagram(
    task: &WorkTaskDetail,
    trace: &StageTrace,
    events_loaded: bool,
    events_more: bool,
    now_ms: u64,
) -> FlowDiagramBinding {
    let include_publish = task.publication.is_some()
        || task.review.as_ref().is_some_and(|r| {
            matches!(
                r.stage.as_str(),
                "hosted_pending" | "waiting_hosted" | "hosted_failed" | "approved"
            )
        });
    let running_label = if task.external_result.is_some() && task.attempt.is_none() {
        "External runner"
    } else {
        "Running"
    };

    let mut stages: Vec<(StageKey, &'static str)> = vec![
        (StageKey::Queued, "Queued"),
        (StageKey::Running, running_label),
        (StageKey::ReviewAndChecks, "Review & checks"),
    ];
    if include_publish {
        stages.push((StageKey::Publish, "Publish"));
    }
    stages.push((StageKey::Accepted, "Accepted"));

    let exception = status_exception(task.status);
    let active_key = if exception.is_some() {
        infer_standalone_halt_stage(task, trace, include_publish, true)
    } else {
        match task.status {
            WorkStatus::Queued => StageKey::Queued,
            WorkStatus::Running => StageKey::Running,
            WorkStatus::AwaitingReview => {
                if include_publish
                    && (task.publication.is_some()
                        || task.review.as_ref().is_some_and(|r| {
                            matches!(
                                r.stage.as_str(),
                                "hosted_pending" | "waiting_hosted" | "hosted_failed" | "approved"
                            )
                        }))
                {
                    StageKey::Publish
                } else {
                    StageKey::ReviewAndChecks
                }
            }
            WorkStatus::Completed => StageKey::Accepted,
            _ => StageKey::Running,
        }
    };

    let current_idx = stages
        .iter()
        .position(|(k, _)| *k == active_key)
        .unwrap_or(0);

    let mut nodes = Vec::with_capacity(stages.len());
    for (idx, (key, label)) in stages.iter().enumerate() {
        let stats = standalone_stats(trace, *key);
        let node = if idx == current_idx {
            let (state, detail, count_label) = if let Some((ex_state, ex_label, ex_key)) = exception
            {
                (
                    ex_state,
                    format!(
                        "{ex_label}{}",
                        stats_seq_suffix(trace.stats(ex_key).or(stats))
                    ),
                    stats.and_then(stats_count_label),
                )
            } else {
                match *key {
                    StageKey::Accepted => (
                        FlowStageState::Completed,
                        stats.map_or_else(|| "Accepted".into(), StageStats::sequence_range),
                        stats.and_then(stats_count_label),
                    ),
                    StageKey::Publish => {
                        if let Some(pub_state) = task.publication.as_ref() {
                            let st = match pub_state.status {
                                WorkPublicationStatus::Failed => FlowStageState::Error,
                                WorkPublicationStatus::Published => FlowStageState::Current,
                                _ => FlowStageState::Current,
                            };
                            (st, pub_state.status.label().into(), None)
                        } else if let Some(r) = task.review.as_ref() {
                            let st = if r.stage == "hosted_failed" {
                                FlowStageState::Warning
                            } else {
                                FlowStageState::Current
                            };
                            (st, review_stage(&r.stage).into(), None)
                        } else {
                            (FlowStageState::Current, "Publishing".into(), None)
                        }
                    }
                    StageKey::ReviewAndChecks => {
                        if let Some(r) = task.review.as_ref() {
                            let st = match r.stage.as_str() {
                                "handoff"
                                | "escalated"
                                | "infrastructure_failed"
                                | "hosted_failed"
                                | "failed" => FlowStageState::Warning,
                                _ => FlowStageState::Current,
                            };
                            let count = (r.round > 0)
                                .then(|| format!("Round {}/{}", r.round, r.max_rounds));
                            let label_text = if r.can_accept {
                                "Ready for final review"
                            } else {
                                review_stage(&r.stage)
                            };
                            (
                                st,
                                format!("{label_text}{}", stats_seq_suffix(stats)),
                                count,
                            )
                        } else {
                            (
                                FlowStageState::Current,
                                format!("Ready for review{}", stats_seq_suffix(stats)),
                                stats.and_then(stats_count_label),
                            )
                        }
                    }
                    _ => (
                        FlowStageState::Current,
                        format!("{}{}", task.status.label(), stats_seq_suffix(stats)),
                        stats.and_then(stats_count_label),
                    ),
                }
            };
            let active_stats = exception
                .and_then(|(_, _, ex_key)| trace.stats(ex_key))
                .or(stats);
            FlowStageNode {
                id: key.id().into(),
                label: (*label).into(),
                state,
                current: true,
                selected: false,
                action: None,
                metrics_label: None,
                count_label,
                detail,
                time: active_stats.map(|s| timestamp(&s.last_at, now_ms)),
            }
        } else if idx < current_idx {
            // For standalone implement tasks, review/publish stages may be evidenced by
            // `WorkTaskDetail::review` or `WorkTaskDetail::publication` even when no dedicated
            // review event exists in `WorkEventKind`.
            if let Some(r) = task
                .review
                .as_ref()
                .filter(|_| *key == StageKey::ReviewAndChecks && stats.is_none())
            {
                FlowStageNode {
                    id: key.id().into(),
                    label: (*label).into(),
                    state: FlowStageState::Completed,
                    current: false,
                    selected: false,
                    action: None,
                    metrics_label: None,
                    count_label: (r.round > 0)
                        .then(|| format!("Round {}/{}", r.round, r.max_rounds)),
                    detail: review_stage(&r.stage).into(),
                    time: None,
                }
            } else if let Some(p) = task
                .publication
                .as_ref()
                .filter(|_| *key == StageKey::Publish && stats.is_none())
            {
                FlowStageNode {
                    id: key.id().into(),
                    label: (*label).into(),
                    state: if p.status == WorkPublicationStatus::Failed {
                        FlowStageState::Error
                    } else {
                        FlowStageState::Completed
                    },
                    current: false,
                    selected: false,
                    action: None,
                    metrics_label: None,
                    count_label: None,
                    detail: p.status.label().into(),
                    time: None,
                }
            } else {
                prior_node(*key, label, stats, events_loaded, events_more, now_ms)
            }
        } else {
            downstream_node(*key, label, stats, exception.is_some(), now_ms)
        };
        nodes.push(node);
    }

    let mut branches = Vec::new();
    if let Some(r) = task.review.as_ref().filter(|r| r.round > 0) {
        let state = if matches!(r.stage.as_str(), "repair" | "repair_queued" | "repairing") {
            FlowStageState::Current
        } else {
            FlowStageState::Completed
        };
        branches.push(FlowBranch {
            id: "branch-review-repair".into(),
            kind: FlowBranchKind::Loop,
            from_stage_label: "Review & checks".into(),
            label: "Repair round → Running".into(),
            state,
            detail: format!("Round {}/{}", r.round, r.max_rounds),
            time: None,
        });
    }
    if let Some((ex_state, ex_label, ex_key)) = exception {
        let from_label = stages.get(current_idx).map_or("Running", |(_, l)| *l);
        let ex_stats = trace.stats(ex_key);
        branches.push(FlowBranch {
            id: format!("branch-{}", ex_key.id()),
            kind: FlowBranchKind::Exception,
            from_stage_label: from_label.into(),
            label: ex_label.into(),
            state: ex_state,
            detail: format!("{ex_label}{}", stats_seq_suffix(ex_stats)),
            time: ex_stats.map(|s| timestamp(&s.last_at, now_ms)),
        });
    } else if let Some(p) = task
        .publication
        .as_ref()
        .filter(|p| p.status == WorkPublicationStatus::Failed)
    {
        branches.push(FlowBranch {
            id: "branch-publication-failed".into(),
            kind: FlowBranchKind::Exception,
            from_stage_label: "Publish".into(),
            label: "Publication failed".into(),
            state: FlowStageState::Error,
            detail: p
                .summary
                .as_deref()
                .map(compact_note)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Pull request publication failed".into()),
            time: None,
        });
    }
    append_recovery_branch(
        &mut branches,
        trace,
        task.status == WorkStatus::NeedsReconcile,
        now_ms,
    );

    let current_badge = if let Some(p) = task
        .publication
        .as_ref()
        .filter(|_| task.status == WorkStatus::AwaitingReview)
    {
        badge(
            p.status.label(),
            match p.status {
                WorkPublicationStatus::Failed => BadgeTone::Error,
                WorkPublicationStatus::Published => BadgeTone::Success,
                _ => BadgeTone::Accent,
            },
        )
    } else {
        task_badge(task.status)
    };

    FlowDiagramBinding {
        id: "agents-stage-diagram",
        track_label: if is_linked_repair_task(task) {
            "Linked repair task"
        } else {
            "Implement task"
        }
        .into(),
        current_badge,
        summary: String::new(),
        nodes,
        branches,
        trace_label: String::new(),
        trace_hops: Vec::new(),
        empty_message: String::new(),
    }
}

pub(super) fn build_standalone_simple_diagram(
    task: &WorkTaskDetail,
    trace: &StageTrace,
    events_loaded: bool,
    events_more: bool,
    now_ms: u64,
) -> FlowDiagramBinding {
    let external = task.external_result.is_some() && task.attempt.is_none();
    let linked_reviewer = is_linked_reviewer_task(task);
    let track_label = if external {
        "External Muse task"
    } else if linked_reviewer {
        "Linked review task"
    } else {
        match task.mode {
            WorkMode::Plan => "Plan task",
            WorkMode::Review => "Review task",
            WorkMode::Implement => "Implement task",
        }
    }
    .into();
    let running_label = if external {
        "External runner"
    } else {
        "Running"
    };
    let done_label = if (task.mode == WorkMode::Review || linked_reviewer)
        && task.status == WorkStatus::Completed
    {
        "Review complete"
    } else {
        "Accepted"
    };

    let stages = [
        (StageKey::Queued, "Queued"),
        (StageKey::Running, running_label),
        (StageKey::ReadyForReview, "Ready for review"),
        (StageKey::Accepted, done_label),
    ];

    let exception = status_exception(task.status);
    let active_key = if exception.is_some() {
        infer_standalone_halt_stage(task, trace, false, false)
    } else {
        match task.status {
            WorkStatus::Queued => StageKey::Queued,
            WorkStatus::Running => StageKey::Running,
            WorkStatus::AwaitingReview => StageKey::ReadyForReview,
            WorkStatus::Completed => StageKey::Accepted,
            _ => StageKey::Running,
        }
    };

    let current_idx = stages
        .iter()
        .position(|(k, _)| *k == active_key)
        .unwrap_or(0);

    let mut nodes = Vec::with_capacity(stages.len());
    for (idx, (key, label)) in stages.iter().enumerate() {
        let stats = trace.stats(*key);
        let node = if idx == current_idx {
            let (state, detail) = if let Some((ex_state, ex_label, ex_key)) = exception {
                (
                    ex_state,
                    format!(
                        "{ex_label}{}",
                        stats_seq_suffix(trace.stats(ex_key).or(stats))
                    ),
                )
            } else if *key == StageKey::Accepted {
                (
                    FlowStageState::Completed,
                    stats.map_or_else(|| (*label).into(), StageStats::sequence_range),
                )
            } else {
                (
                    FlowStageState::Current,
                    format!("{}{}", task.status.label(), stats_seq_suffix(stats)),
                )
            };
            let active_stats = exception
                .and_then(|(_, _, ex_key)| trace.stats(ex_key))
                .or(stats);
            FlowStageNode {
                id: key.id().into(),
                label: (*label).into(),
                state,
                current: true,
                selected: false,
                action: None,
                metrics_label: None,
                count_label: stats.and_then(stats_count_label),
                detail,
                time: active_stats.map(|s| timestamp(&s.last_at, now_ms)),
            }
        } else if idx < current_idx {
            prior_node(*key, label, stats, events_loaded, events_more, now_ms)
        } else {
            downstream_node(*key, label, stats, exception.is_some(), now_ms)
        };
        nodes.push(node);
    }

    let mut branches = Vec::new();
    if let Some((ex_state, ex_label, ex_key)) = exception {
        let from_label = stages.get(current_idx).map_or("Running", |(_, l)| *l);
        let ex_stats = trace.stats(ex_key);
        branches.push(FlowBranch {
            id: format!("branch-{}", ex_key.id()),
            kind: FlowBranchKind::Exception,
            from_stage_label: from_label.into(),
            label: ex_label.into(),
            state: ex_state,
            detail: format!("{ex_label}{}", stats_seq_suffix(ex_stats)),
            time: ex_stats.map(|s| timestamp(&s.last_at, now_ms)),
        });
    }

    let reconciled_recovered = append_recovery_branch(
        &mut branches,
        trace,
        task.status == WorkStatus::NeedsReconcile,
        now_ms,
    );
    if !reconciled_recovered {
        if let Some(resumed) = trace.stats(StageKey::Resumed) {
            let label = if task.mode == WorkMode::Plan {
                "Resumed / Revised"
            } else {
                "Resumed"
            };
            let visits = if resumed.visits > 1 {
                format!("{}× · ", resumed.visits)
            } else {
                String::new()
            };
            branches.push(FlowBranch {
                id: "branch-resumed".into(),
                kind: FlowBranchKind::Loop,
                from_stage_label: "Ready for review".into(),
                label: label.into(),
                state: FlowStageState::Completed,
                detail: format!("{visits}{}", resumed.sequence_range()),
                time: Some(timestamp(&resumed.last_at, now_ms)),
            });
        }
    }

    let current_badge = if (task.mode == WorkMode::Review || linked_reviewer)
        && task.status == WorkStatus::Completed
    {
        badge("Review complete", BadgeTone::Success)
    } else {
        task_badge(task.status)
    };

    FlowDiagramBinding {
        id: "agents-stage-diagram",
        track_label,
        current_badge,
        summary: String::new(),
        nodes,
        branches,
        trace_label: String::new(),
        trace_hops: Vec::new(),
        empty_message: String::new(),
    }
}
