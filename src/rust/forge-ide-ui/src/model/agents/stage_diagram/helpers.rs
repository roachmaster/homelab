use super::*;

pub(super) fn append_delivery_stages(
    binding: &mut FlowDiagramBinding,
    delivery: &WorkDelivery,
    now_ms: u64,
) {
    // Task completion node is now completed; current execution lives in post-merge delivery.
    for node in &mut binding.nodes {
        if node.current {
            node.current = false;
            node.state = FlowStageState::Completed;
        }
    }

    let repair_active = matches!(
        delivery.repair.status,
        WorkRepairStatus::Queued | WorkRepairStatus::Running | WorkRepairStatus::NeedsAttention
    );
    let release_started = delivery.release.status != WorkReleaseStatus::None;

    let (verify_state, verify_current, verify_detail) = match delivery.verification.status {
        WorkVerificationStatus::Queued => (
            FlowStageState::Current,
            !repair_active && !release_started,
            "Main verification queued",
        ),
        WorkVerificationStatus::Running => (
            FlowStageState::Current,
            !repair_active && !release_started,
            "Verifying main",
        ),
        WorkVerificationStatus::Passed => (FlowStageState::Completed, false, "Main verified"),
        WorkVerificationStatus::Failed => (
            FlowStageState::Error,
            !repair_active && !release_started,
            "Main checks failed",
        ),
        WorkVerificationStatus::Superseded => (
            FlowStageState::Skipped,
            !repair_active && !release_started,
            "Main superseded",
        ),
    };

    let verify_count = if repair_active {
        Some(format!(
            "Repair {}/{}",
            delivery.repair.round, delivery.repair.max_rounds
        ))
    } else {
        delivery
            .verification
            .build_number
            .map(|n| format!("Build {n}"))
    };

    let verify_node_current = verify_current || repair_active;
    let verify_node_state = if repair_active {
        if delivery.repair.status == WorkRepairStatus::NeedsAttention {
            FlowStageState::Warning
        } else {
            FlowStageState::Current
        }
    } else {
        verify_state
    };

    binding.nodes.push(FlowStageNode {
        id: StageKey::DeliveryVerify.id().into(),
        label: "Verify main".into(),
        state: verify_node_state,
        current: verify_node_current,
        selected: false,
        action: None,
        metrics_label: None,
        count_label: verify_count,
        detail: verify_detail.into(),
        time: Some(timestamp(&delivery.verification.updated_at, now_ms)),
    });

    if delivery.repair.status != WorkRepairStatus::None || delivery.repair.round > 0 {
        let (rep_kind, rep_state, rep_label) = match delivery.repair.status {
            WorkRepairStatus::Queued => (FlowBranchKind::Loop, FlowStageState::Current, "Queued"),
            WorkRepairStatus::Running => (FlowBranchKind::Loop, FlowStageState::Current, "Running"),
            WorkRepairStatus::Completed => {
                (FlowBranchKind::Loop, FlowStageState::Completed, "Completed")
            }
            WorkRepairStatus::NeedsAttention => (
                FlowBranchKind::Exception,
                FlowStageState::Warning,
                "Needs attention",
            ),
            WorkRepairStatus::None => (FlowBranchKind::Loop, FlowStageState::Completed, "Recorded"),
        };
        binding.branches.push(FlowBranch {
            id: StageKey::DeliveryRepair.id().into(),
            kind: rep_kind,
            from_stage_label: "Verify main".into(),
            label: "Main repair".into(),
            state: rep_state,
            detail: format!(
                "Round {}/{} · {rep_label}",
                delivery.repair.round, delivery.repair.max_rounds
            ),
            time: Some(timestamp(&delivery.repair.updated_at, now_ms)),
        });
    }

    let (deploy_state, deploy_current, deploy_detail) = match delivery.release.status {
        WorkReleaseStatus::None => {
            if matches!(
                delivery.verification.status,
                WorkVerificationStatus::Failed | WorkVerificationStatus::Superseded
            ) && !repair_active
            {
                (FlowStageState::Skipped, false, "Skipped")
            } else {
                (FlowStageState::Upcoming, false, "Awaiting main checks")
            }
        }
        WorkReleaseStatus::Queued => (FlowStageState::Current, !repair_active, "Release queued"),
        WorkReleaseStatus::Building => {
            (FlowStageState::Current, !repair_active, "Building release")
        }
        WorkReleaseStatus::Deploying => (FlowStageState::Current, !repair_active, "Deploying"),
        WorkReleaseStatus::Deployed if delivery.release.receipt_sha256.is_some() => (
            FlowStageState::Completed,
            !repair_active,
            "Deployed · receipt verified",
        ),
        WorkReleaseStatus::Deployed => (
            FlowStageState::Warning,
            !repair_active,
            "Deployment unverified",
        ),
        WorkReleaseStatus::Failed => (FlowStageState::Error, !repair_active, "Deployment failed"),
        WorkReleaseStatus::Superseded => (
            FlowStageState::Skipped,
            !repair_active,
            "Release superseded",
        ),
    };

    binding.nodes.push(FlowStageNode {
        id: StageKey::DeliveryDeploy.id().into(),
        label: "Deploy".into(),
        state: deploy_state,
        current: deploy_current,
        selected: false,
        action: None,
        metrics_label: None,
        count_label: None,
        detail: deploy_detail.into(),
        time: release_started.then(|| timestamp(&delivery.release.updated_at, now_ms)),
    });

    // If verification passed and release is still None, keep Verify main as current step.
    if !binding.nodes.iter().any(|n| n.current) {
        if let Some(verify) = binding
            .nodes
            .iter_mut()
            .find(|n| n.id == StageKey::DeliveryVerify.id())
        {
            verify.current = true;
        }
    }

    binding.current_badge = delivery::delivery_badge(delivery);
}

pub(super) fn append_recovery_branch(
    branches: &mut Vec<FlowBranch>,
    trace: &StageTrace,
    currently_needs_reconcile: bool,
    now_ms: u64,
) -> bool {
    if currently_needs_reconcile {
        return false;
    }
    let Some(reconcile) = trace.stats(StageKey::NeedsReconcile) else {
        return false;
    };
    let Some(resumed) = trace.stats(StageKey::Resumed) else {
        return false;
    };
    if resumed.last_sequence <= reconcile.last_sequence {
        return false;
    }
    branches.push(FlowBranch {
        id: "branch-reconcile-recovered".into(),
        kind: FlowBranchKind::Loop,
        from_stage_label: "Running".into(),
        label: "Reconciled & resumed".into(),
        state: FlowStageState::Completed,
        detail: format!(
            "Reconcile {} → Resumed {}",
            reconcile.sequence_range(),
            resumed.sequence_range()
        ),
        time: Some(timestamp(&resumed.last_at, now_ms)),
    });
    true
}

pub(super) fn prior_node(
    key: StageKey,
    label: &'static str,
    stats: Option<&StageStats>,
    events_loaded: bool,
    events_more: bool,
    now_ms: u64,
) -> FlowStageNode {
    if let Some(s) = stats {
        FlowStageNode {
            id: key.id().into(),
            label: label.into(),
            state: FlowStageState::Completed,
            current: false,
            selected: false,
            action: None,
            metrics_label: None,
            count_label: stats_count_label(s),
            detail: s.sequence_range(),
            time: Some(timestamp(&s.last_at, now_ms)),
        }
    } else if !events_loaded || events_more {
        FlowStageNode {
            id: key.id().into(),
            label: label.into(),
            state: FlowStageState::Upcoming,
            current: false,
            selected: false,
            action: None,
            metrics_label: None,
            count_label: None,
            detail: "Stream loading…".into(),
            time: None,
        }
    } else {
        FlowStageNode {
            id: key.id().into(),
            label: label.into(),
            state: FlowStageState::Skipped,
            current: false,
            selected: false,
            action: None,
            metrics_label: None,
            count_label: None,
            detail: "Not recorded".into(),
            time: None,
        }
    }
}

pub(super) fn downstream_node(
    key: StageKey,
    label: &'static str,
    stats: Option<&StageStats>,
    halted: bool,
    now_ms: u64,
) -> FlowStageNode {
    if halted {
        return FlowStageNode {
            id: key.id().into(),
            label: label.into(),
            state: FlowStageState::Skipped,
            current: false,
            selected: false,
            action: None,
            metrics_label: None,
            count_label: None,
            detail: "Skipped".into(),
            time: None,
        };
    }
    if let Some(s) = stats {
        FlowStageNode {
            id: key.id().into(),
            label: label.into(),
            state: FlowStageState::Upcoming,
            current: false,
            selected: false,
            action: None,
            metrics_label: None,
            count_label: stats_count_label(s),
            detail: format!("Prior pass · {}", s.sequence_range()),
            time: Some(timestamp(&s.last_at, now_ms)),
        }
    } else {
        FlowStageNode {
            id: key.id().into(),
            label: label.into(),
            state: FlowStageState::Upcoming,
            current: false,
            selected: false,
            action: None,
            metrics_label: None,
            count_label: None,
            detail: String::new(),
            time: None,
        }
    }
}

pub(super) fn standalone_stats(trace: &StageTrace, key: StageKey) -> Option<&StageStats> {
    match key {
        StageKey::ReviewAndChecks => trace
            .stats(StageKey::ReviewAndChecks)
            .or_else(|| trace.stats(StageKey::ReadyForReview)),
        _ => trace.stats(key),
    }
}

pub(super) fn infer_standalone_halt_stage(
    task: &WorkTaskDetail,
    trace: &StageTrace,
    include_publish: bool,
    implement_track: bool,
) -> StageKey {
    if include_publish && task.publication.is_some() {
        return StageKey::Publish;
    }
    if let Some(last) = trace.last_standalone_stage {
        return match last {
            StageKey::ReadyForReview if implement_track => StageKey::ReviewAndChecks,
            StageKey::Accepted => {
                if implement_track {
                    StageKey::ReviewAndChecks
                } else {
                    StageKey::ReadyForReview
                }
            }
            other => other,
        };
    }
    if task.review.is_some() && implement_track {
        StageKey::ReviewAndChecks
    } else if task.attempt.is_some() || task.external_result.is_some() {
        StageKey::Running
    } else {
        StageKey::Queued
    }
}

pub(super) fn status_exception(
    status: WorkStatus,
) -> Option<(FlowStageState, &'static str, StageKey)> {
    match status {
        WorkStatus::CancelRequested => Some((
            FlowStageState::Warning,
            status.label(),
            StageKey::CancelRequested,
        )),
        WorkStatus::Cancelled => Some((
            FlowStageState::Cancelled,
            status.label(),
            StageKey::Cancelled,
        )),
        WorkStatus::Failed => Some((FlowStageState::Error, status.label(), StageKey::Failed)),
        WorkStatus::QuotaBlocked => Some((
            FlowStageState::Warning,
            status.label(),
            StageKey::QuotaBlocked,
        )),
        WorkStatus::BlockedAuth => Some((
            FlowStageState::Warning,
            status.label(),
            StageKey::BlockedAuth,
        )),
        WorkStatus::BlockedPermission => Some((
            FlowStageState::Warning,
            status.label(),
            StageKey::BlockedPermission,
        )),
        WorkStatus::NeedsReconcile => Some((
            FlowStageState::Warning,
            status.label(),
            StageKey::NeedsReconcile,
        )),
        WorkStatus::Queued
        | WorkStatus::Running
        | WorkStatus::AwaitingReview
        | WorkStatus::Completed => None,
    }
}

pub(super) fn completeness_label(
    trace: &StageTrace,
    events_loaded: bool,
    events_more: bool,
) -> String {
    if !events_loaded {
        "Loading event stream…".into()
    } else if events_more {
        if trace.observed_events > 0 {
            format!(
                "Partial stream · events {}–{} loaded",
                trace.first_sequence, trace.last_sequence
            )
        } else {
            "Partial stream loaded".into()
        }
    } else if trace.observed_events == 0 {
        "No events recorded".into()
    } else if trace.first_sequence == trace.last_sequence {
        format!("Event {}", trace.first_sequence)
    } else {
        format!("Events {}–{}", trace.first_sequence, trace.last_sequence)
    }
}

pub(super) fn build_trace_hops(
    trace: &StageTrace,
    events_loaded: bool,
    now_ms: u64,
) -> (String, Vec<FlowTraceHop>) {
    let total = trace.hops.len() as u32 + trace.omitted_hops;
    let label = if !events_loaded && trace.hops.is_empty() {
        "Observed event path (loading…)".into()
    } else if trace.omitted_hops > 0 {
        format!(
            "Observed event path ({total} transitions · {} earlier omitted)",
            trace.omitted_hops
        )
    } else if total == 1 {
        "Observed event path (1 transition)".into()
    } else {
        format!("Observed event path ({total} transitions)")
    };

    let hops = trace
        .hops
        .iter()
        .map(|hop| {
            let sequence_label = if hop.first_sequence == hop.last_sequence {
                format!("#{}", hop.first_sequence)
            } else {
                format!("#{}–#{}", hop.first_sequence, hop.last_sequence)
            };
            let detail = match (hop.event_count > 1, hop.note.is_empty()) {
                (true, true) => format!("{} events", hop.event_count),
                (true, false) => format!("{} events · {}", hop.event_count, hop.note),
                (false, true) => String::new(),
                (false, false) => hop.note.clone(),
            };
            FlowTraceHop {
                id: format!("hop-{}-{}", hop.first_sequence, hop.last_sequence),
                sequence_label,
                badge: hop.badge.clone(),
                time: timestamp(&hop.last_at, now_ms),
                detail,
            }
        })
        .collect();
    (label, hops)
}

pub(super) fn stats_count_label(stats: &StageStats) -> Option<String> {
    if stats.visits > 1 {
        Some(format!("{}×", stats.visits))
    } else if stats.checkpoint_count > 1 {
        Some(format!("{} checkpoints", stats.checkpoint_count))
    } else {
        None
    }
}

pub(super) fn stats_seq_suffix(stats: Option<&StageStats>) -> String {
    stats.map_or_else(String::new, |s| format!(" · {}", s.sequence_range()))
}

pub(super) fn short_sha(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

pub(super) fn compact_note(raw: &str) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut chars = line.chars();
    let taken: String = chars.by_ref().take(MAX_HOP_DETAIL_CHARS).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

pub(super) fn workflow_phase_key(phase: WorkWorkflowPhase) -> StageKey {
    match phase {
        WorkWorkflowPhase::Plan => StageKey::WorkflowPlan,
        WorkWorkflowPhase::PlanReview => StageKey::WorkflowPlanReview,
        WorkWorkflowPhase::PlanRevision => StageKey::WorkflowPlanRevision,
        WorkWorkflowPhase::Implement => StageKey::WorkflowImplement,
        WorkWorkflowPhase::Checks => StageKey::WorkflowChecks,
        WorkWorkflowPhase::CodeReview => StageKey::WorkflowCodeReview,
        WorkWorkflowPhase::Repair => StageKey::WorkflowRepair,
        WorkWorkflowPhase::Publishing => StageKey::WorkflowPublishing,
        WorkWorkflowPhase::Hosted => StageKey::WorkflowHosted,
        WorkWorkflowPhase::Merging => StageKey::WorkflowMerging,
        WorkWorkflowPhase::Completed => StageKey::WorkflowCompleted,
        WorkWorkflowPhase::Cancelled => StageKey::Cancelled,
        WorkWorkflowPhase::Escalated => StageKey::Escalated,
    }
}

pub(super) fn workflow_phase_badge(phase: WorkWorkflowPhase) -> BadgeView {
    badge(
        phase.label(),
        match phase {
            WorkWorkflowPhase::Completed => BadgeTone::Success,
            WorkWorkflowPhase::Escalated => BadgeTone::Warning,
            WorkWorkflowPhase::Cancelled => BadgeTone::Neutral,
            _ => BadgeTone::Accent,
        },
    )
}

pub(super) fn workflow_stage_badge(stage: StageKey) -> BadgeView {
    let phase = match stage {
        StageKey::WorkflowPlan => WorkWorkflowPhase::Plan,
        StageKey::WorkflowPlanReview => WorkWorkflowPhase::PlanReview,
        StageKey::WorkflowPlanRevision => WorkWorkflowPhase::PlanRevision,
        StageKey::WorkflowImplement => WorkWorkflowPhase::Implement,
        StageKey::WorkflowChecks => WorkWorkflowPhase::Checks,
        StageKey::WorkflowCodeReview => WorkWorkflowPhase::CodeReview,
        StageKey::WorkflowRepair => WorkWorkflowPhase::Repair,
        StageKey::WorkflowPublishing => WorkWorkflowPhase::Publishing,
        StageKey::WorkflowHosted => WorkWorkflowPhase::Hosted,
        StageKey::WorkflowMerging => WorkWorkflowPhase::Merging,
        StageKey::WorkflowCompleted => WorkWorkflowPhase::Completed,
        StageKey::Cancelled => WorkWorkflowPhase::Cancelled,
        StageKey::Escalated => WorkWorkflowPhase::Escalated,
        _ => return badge("Progress", BadgeTone::Neutral),
    };
    workflow_phase_badge(phase)
}

pub(super) fn raw_event_badge(kind: WorkEventKind) -> BadgeView {
    let (label, tone) = match kind {
        WorkEventKind::Queued => ("Queued", BadgeTone::Neutral),
        WorkEventKind::Started => ("Started", BadgeTone::Accent),
        WorkEventKind::Checkpoint => ("Progress", BadgeTone::Neutral),
        WorkEventKind::CancelRequested => ("Cancellation requested", BadgeTone::Warning),
        WorkEventKind::Cancelled => ("Cancelled", BadgeTone::Neutral),
        WorkEventKind::AwaitingReview => ("Result received", BadgeTone::Accent),
        WorkEventKind::Completed => ("Completed", BadgeTone::Success),
        WorkEventKind::Failed => ("Failed", BadgeTone::Error),
        WorkEventKind::QuotaBlocked => ("Quota blocked", BadgeTone::Warning),
        WorkEventKind::BlockedAuth => ("Authentication required", BadgeTone::Warning),
        WorkEventKind::BlockedPermission => ("Permission required", BadgeTone::Warning),
        WorkEventKind::NeedsReconcile => ("Reconciliation required", BadgeTone::Warning),
        WorkEventKind::Resumed => ("Resumed", BadgeTone::Accent),
    };
    badge(label, tone)
}
