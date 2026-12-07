use super::helpers::{
    append_recovery_branch, compact_note, downstream_node, prior_node, short_sha,
    stats_count_label, stats_seq_suffix,
};
use super::standalone::build_standalone_simple_diagram;
use super::trace::{status_exception, workflow_phase_badge, StageKey, StageTrace, MAX_STAGE_NODES};
use crate::model::agents::cards::{badge, task_badge, timestamp};
use crate::protocol::{
    WorkStatus, WorkTaskDetail, WorkWorkflowKind, WorkWorkflowPhase, WorkWorkflowSummary,
};
use crate::view::{
    BadgeTone, FlowBranch, FlowBranchKind, FlowDiagramBinding, FlowStageNode, FlowStageState,
};

pub(super) fn build_workflow_diagram(
    task: &WorkTaskDetail,
    workflow: &WorkWorkflowSummary,
    trace: &StageTrace,
    events_loaded: bool,
    events_more: bool,
    now_ms: u64,
) -> FlowDiagramBinding {
    let external = workflow.kind == WorkWorkflowKind::ExternalDatabase;
    let track_label = if external {
        "Autonomous workflow · External Muse"
    } else {
        "Autonomous workflow · Native"
    }
    .into();

    let mut stage_keys: Vec<(StageKey, &'static str)> = if external {
        let mut keys = vec![
            (StageKey::WorkflowPlan, "Plan"),
            (StageKey::WorkflowPlanReview, "Plan review"),
            (StageKey::WorkflowImplement, "Implement"),
            (StageKey::WorkflowCodeReview, "Code review"),
            (StageKey::WorkflowChecks, "Checks"),
        ];
        if trace.has(StageKey::WorkflowPublishing)
            || workflow.phase == WorkWorkflowPhase::Publishing
        {
            keys.push((StageKey::WorkflowPublishing, "Publish"));
        }
        if trace.has(StageKey::WorkflowHosted) || workflow.phase == WorkWorkflowPhase::Hosted {
            keys.push((StageKey::WorkflowHosted, "Hosted"));
        }
        keys.push((StageKey::WorkflowMerging, "Merge"));
        keys.push((StageKey::WorkflowCompleted, "Merged"));
        keys
    } else {
        vec![
            (StageKey::WorkflowPlan, "Plan"),
            (StageKey::WorkflowPlanReview, "Plan review"),
            (StageKey::WorkflowImplement, "Implement"),
            (StageKey::WorkflowChecks, "Checks"),
            (StageKey::WorkflowCodeReview, "Code review"),
            (StageKey::WorkflowPublishing, "Publish"),
            (StageKey::WorkflowHosted, "Hosted"),
            (StageKey::WorkflowMerging, "Merge"),
            (StageKey::WorkflowCompleted, "Merged"),
        ]
    };

    let task_exception = workflow
        .phase
        .is_processing()
        .then(|| status_exception(task.status))
        .flatten();

    let halted_state = match workflow.phase {
        WorkWorkflowPhase::Escalated => Some(FlowStageState::Warning),
        WorkWorkflowPhase::Cancelled => Some(FlowStageState::Cancelled),
        _ => task_exception.map(|(state, _, _)| state),
    };

    let active_key = match workflow.phase {
        WorkWorkflowPhase::Plan | WorkWorkflowPhase::PlanRevision => StageKey::WorkflowPlan,
        WorkWorkflowPhase::PlanReview => StageKey::WorkflowPlanReview,
        WorkWorkflowPhase::Implement | WorkWorkflowPhase::Repair => StageKey::WorkflowImplement,
        WorkWorkflowPhase::Checks => StageKey::WorkflowChecks,
        WorkWorkflowPhase::CodeReview => StageKey::WorkflowCodeReview,
        WorkWorkflowPhase::Publishing => StageKey::WorkflowPublishing,
        WorkWorkflowPhase::Hosted => StageKey::WorkflowHosted,
        WorkWorkflowPhase::Merging => StageKey::WorkflowMerging,
        WorkWorkflowPhase::Completed => StageKey::WorkflowCompleted,
        WorkWorkflowPhase::Escalated | WorkWorkflowPhase::Cancelled => {
            infer_workflow_halt_stage(workflow, trace, &stage_keys)
        }
    };

    let current_idx = stage_keys
        .iter()
        .position(|(k, _)| *k == active_key)
        .unwrap_or(0);

    // Ensure stage_keys never exceeds MAX_STAGE_NODES.
    stage_keys.truncate(MAX_STAGE_NODES);

    let mut nodes = Vec::with_capacity(stage_keys.len());
    for (idx, (key, label)) in stage_keys.iter().enumerate() {
        let stats = trace.stats(*key);
        let node = if idx == current_idx {
            let state = if let Some(halted) = halted_state {
                halted
            } else if workflow.phase == WorkWorkflowPhase::Completed {
                FlowStageState::Completed
            } else {
                FlowStageState::Current
            };
            let count_label = match workflow.phase {
                WorkWorkflowPhase::PlanRevision => {
                    Some(format!("Plan revisions {}", workflow.plan_revisions))
                }
                WorkWorkflowPhase::Repair => {
                    Some(format!("Code revisions {}", workflow.code_revisions))
                }
                _ => stats.and_then(stats_count_label),
            };
            let phase_stats = match workflow.phase {
                WorkWorkflowPhase::PlanRevision => {
                    trace.stats(StageKey::WorkflowPlanRevision).or(stats)
                }
                WorkWorkflowPhase::Repair => trace.stats(StageKey::WorkflowRepair).or(stats),
                WorkWorkflowPhase::Escalated => trace.stats(StageKey::Escalated).or(stats),
                WorkWorkflowPhase::Cancelled => trace.stats(StageKey::Cancelled).or(stats),
                _ => stats,
            };
            let active_stats = task_exception
                .and_then(|(_, _, ex_key)| trace.stats(ex_key))
                .or(phase_stats);
            let detail = if let Some((_, ex_label, _)) = task_exception {
                if task.status == WorkStatus::CancelRequested {
                    format!("{ex_label}{}", stats_seq_suffix(active_stats))
                } else {
                    format!("Halted · {ex_label}{}", stats_seq_suffix(active_stats))
                }
            } else {
                match workflow.phase {
                    WorkWorkflowPhase::PlanRevision => {
                        format!("Revising plan{}", stats_seq_suffix(active_stats))
                    }
                    WorkWorkflowPhase::Repair => {
                        format!("Repairing{}", stats_seq_suffix(active_stats))
                    }
                    WorkWorkflowPhase::Escalated => {
                        format!("Halted · Needs attention{}", stats_seq_suffix(active_stats))
                    }
                    WorkWorkflowPhase::Cancelled => {
                        format!("Halted · Cancelled{}", stats_seq_suffix(active_stats))
                    }
                    WorkWorkflowPhase::Completed => {
                        if let Some(s) = active_stats {
                            s.sequence_range()
                        } else if let Some(commit) = workflow.merge_commit.as_deref() {
                            format!("Merged · {}", short_sha(commit))
                        } else {
                            "Merged".into()
                        }
                    }
                    _ => active_stats.map_or_else(
                        || workflow.phase.label().into(),
                        |s| format!("{} · {}", workflow.phase.label(), s.sequence_range()),
                    ),
                }
            };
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
            prior_node(*key, label, stats, events_loaded, events_more, now_ms)
        } else {
            downstream_node(*key, label, stats, halted_state.is_some(), now_ms)
        };
        nodes.push(node);
    }

    let mut branches = Vec::new();
    if workflow.plan_revisions > 0
        || workflow.phase == WorkWorkflowPhase::PlanRevision
        || trace.has(StageKey::WorkflowPlanRevision)
    {
        let rev_stats = trace.stats(StageKey::WorkflowPlanRevision);
        let state = if workflow.phase == WorkWorkflowPhase::PlanRevision {
            task_exception.map_or(FlowStageState::Current, |(state, _, _)| state)
        } else {
            FlowStageState::Completed
        };
        branches.push(FlowBranch {
            id: "branch-plan-revision".into(),
            kind: FlowBranchKind::Loop,
            from_stage_label: "Plan review".into(),
            label: "Plan revision → Plan".into(),
            state,
            detail: format!(
                "Plan revisions {}{}",
                workflow.plan_revisions,
                stats_seq_suffix(rev_stats)
            ),
            time: rev_stats.map(|s| timestamp(&s.last_at, now_ms)),
        });
    }

    if workflow.code_revisions > 0
        || workflow.phase == WorkWorkflowPhase::Repair
        || trace.has(StageKey::WorkflowRepair)
    {
        let rep_stats = trace.stats(StageKey::WorkflowRepair);
        let state = if workflow.phase == WorkWorkflowPhase::Repair {
            task_exception.map_or(FlowStageState::Current, |(state, _, _)| state)
        } else {
            FlowStageState::Completed
        };
        let origin = if external {
            "Code review / Checks"
        } else {
            "Checks / Code review"
        };
        branches.push(FlowBranch {
            id: "branch-code-repair".into(),
            kind: FlowBranchKind::Loop,
            from_stage_label: origin.into(),
            label: "Repair → Implement".into(),
            state,
            detail: format!(
                "Code revisions {}{}",
                workflow.code_revisions,
                stats_seq_suffix(rep_stats)
            ),
            time: rep_stats.map(|s| timestamp(&s.last_at, now_ms)),
        });
    }

    if let Some(halted) = halted_state {
        let from_label = stage_keys
            .get(current_idx)
            .map_or("Plan", |(_, label)| *label);
        if let Some((ex_state, ex_label, ex_key)) = task_exception {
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
        } else {
            let ex_stats = if workflow.phase == WorkWorkflowPhase::Escalated {
                trace.stats(StageKey::Escalated)
            } else {
                trace.stats(StageKey::Cancelled)
            };
            let detail = if workflow.phase == WorkWorkflowPhase::Escalated {
                let reason = workflow
                    .escalation_reason
                    .as_deref()
                    .map(compact_note)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Operator attention required".into());
                format!("{reason}{}", stats_seq_suffix(ex_stats))
            } else {
                format!("Workflow cancelled{}", stats_seq_suffix(ex_stats))
            };
            branches.push(FlowBranch {
                id: if workflow.phase == WorkWorkflowPhase::Escalated {
                    "branch-escalated".into()
                } else {
                    "branch-cancelled".into()
                },
                kind: FlowBranchKind::Exception,
                from_stage_label: from_label.into(),
                label: workflow.phase.label().into(),
                state: halted,
                detail,
                time: ex_stats.map(|s| timestamp(&s.last_at, now_ms)),
            });
        }
    }

    append_recovery_branch(
        &mut branches,
        trace,
        task.status == WorkStatus::NeedsReconcile,
        now_ms,
    );

    FlowDiagramBinding {
        id: "agents-stage-diagram",
        track_label,
        current_badge: if task_exception.is_some() {
            task_badge(task.status)
        } else {
            workflow_phase_badge(workflow.phase)
        },
        summary: String::new(),
        nodes,
        branches,
        trace_label: String::new(),
        trace_hops: Vec::new(),
        empty_message: String::new(),
    }
}

pub(super) fn infer_workflow_halt_stage(
    workflow: &WorkWorkflowSummary,
    trace: &StageTrace,
    stage_keys: &[(StageKey, &'static str)],
) -> StageKey {
    if let Some(last) = trace
        .last_workflow_stage
        .filter(|k| stage_keys.iter().any(|(sk, _)| sk == k))
    {
        return last;
    }
    if workflow.merge_commit.is_some() {
        return StageKey::WorkflowMerging;
    }
    if workflow.candidate_commit.is_some() || workflow.code_revisions > 0 {
        return StageKey::WorkflowCodeReview;
    }
    if workflow.plan_revisions > 0 {
        return StageKey::WorkflowPlanReview;
    }
    StageKey::WorkflowPlan
}

pub(super) fn build_degraded_workflow_diagram(
    task: &WorkTaskDetail,
    trace: &StageTrace,
    events_loaded: bool,
    events_more: bool,
    now_ms: u64,
) -> FlowDiagramBinding {
    let mut binding =
        build_standalone_simple_diagram(task, trace, events_loaded, events_more, now_ms);
    binding.track_label = "Autonomous workflow · Unavailable".into();
    binding.current_badge = badge("Workflow state unavailable", BadgeTone::Warning);
    if let Some(current) = binding.nodes.iter_mut().find(|n| n.current) {
        current.state = FlowStageState::Warning;
    }
    let from_label = binding
        .nodes
        .iter()
        .find(|n| n.current)
        .map_or_else(|| "Queued".into(), |n| n.label.clone());
    binding.branches.insert(
        0,
        FlowBranch {
            id: "branch-workflow-unavailable".into(),
            kind: FlowBranchKind::Exception,
            from_stage_label: from_label,
            label: "Workflow state unavailable".into(),
            state: FlowStageState::Warning,
            detail: "Authoritative workflow phase was not returned. Refresh to recover.".into(),
            time: None,
        },
    );
    binding
}
