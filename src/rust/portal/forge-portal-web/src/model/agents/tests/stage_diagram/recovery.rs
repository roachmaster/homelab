use super::*;

#[test]
fn adverse_states_recovery_and_degraded_workflow_are_explicit() {
    for (status, expected_state) in [
        (WorkStatus::Failed, FlowStageState::Error),
        (WorkStatus::QuotaBlocked, FlowStageState::Warning),
        (WorkStatus::BlockedAuth, FlowStageState::Warning),
        (WorkStatus::BlockedPermission, FlowStageState::Warning),
        (WorkStatus::NeedsReconcile, FlowStageState::Warning),
        (WorkStatus::CancelRequested, FlowStageState::Warning),
        (WorkStatus::Cancelled, FlowStageState::Cancelled),
    ] {
        let task = detail(status);
        let mut agents = reader_with(task);
        agents.events_loaded = true;
        agents.fold_stage_events(&[
            raw_event(1, WorkEventKind::Queued),
            raw_event(2, WorkEventKind::Started),
        ]);
        let diagram = project_diagram(&agents);
        let halt = diagram.nodes.iter().find(|n| n.current).unwrap();
        assert_eq!(halt.label, "Running");
        assert_eq!(halt.state, expected_state);
        assert!(diagram
            .branches
            .iter()
            .any(|b| b.kind == FlowBranchKind::Exception && b.label == status.label()));
        assert!(diagram.nodes[2..]
            .iter()
            .all(|n| n.state == FlowStageState::Skipped));
    }

    // NeedsReconcile followed by Resumed -> resolved recovery loop, not active block
    let task = detail(WorkStatus::Running);
    let mut agents = reader_with(task);
    agents.events_loaded = true;
    agents.fold_stage_events(&[
        raw_event(1, WorkEventKind::Queued),
        raw_event(2, WorkEventKind::Started),
        raw_event(3, WorkEventKind::NeedsReconcile),
        raw_event(4, WorkEventKind::Resumed),
        raw_event(5, WorkEventKind::Started),
    ]);
    let diagram = project_diagram(&agents);
    assert!(diagram
        .branches
        .iter()
        .any(|b| b.id == "branch-reconcile-recovered"
            && b.kind == FlowBranchKind::Loop
            && b.state == FlowStageState::Completed));
    assert!(!diagram
        .branches
        .iter()
        .any(|b| b.kind == FlowBranchKind::Exception));

    // workflow_required && workflow.is_none() -> honest degraded warning diagram
    let mut degraded = detail(WorkStatus::Running);
    degraded.workflow_required = true;
    degraded.workflow = None;
    let mut agents = reader_with(degraded);
    agents.events_loaded = true;
    let diagram = project_diagram(&agents);
    assert_eq!(diagram.track_label, "Autonomous workflow · Unavailable");
    assert_eq!(diagram.current_badge.label, "Workflow state unavailable");
    assert_eq!(diagram.current_badge.tone, BadgeTone::Warning);
    assert!(diagram
        .branches
        .iter()
        .any(|b| b.id == "branch-workflow-unavailable"));
}

#[test]
fn repair_checkpoints_stay_attributed_to_repair_and_refresh_active_timestamp() {
    let mut task = detail(WorkStatus::Running);
    let mut wf = workflow_summary(WorkWorkflowKind::Native, WorkWorkflowPhase::Repair);
    wf.code_revisions = 1;
    task.workflow = Some(wf);
    let mut agents = reader_with(task);
    agents.events_loaded = true;
    let repair_time = "2026-11-19T19:30:00Z";
    let mut repair_ev = wf_event(3, WorkWorkflowPhase::Repair, "Starting repair");
    repair_ev.created_at = repair_time.into();
    let mut checkpoint_ev = raw_event(4, WorkEventKind::Checkpoint);
    checkpoint_ev.created_at = repair_time.into();
    checkpoint_ev.progress = Some(WorkProgress {
        attempt_id: ATTEMPT.into(),
        sequence: 1,
        stage: WorkProgressStage::Progress,
        summary: "Fixing failing unit test".into(),
    });
    checkpoint_ev.progress_verified = true;
    agents.fold_stage_events(&[
        wf_event(1, WorkWorkflowPhase::Implement, "Implementing"),
        wf_event(2, WorkWorkflowPhase::Checks, "Checks failed"),
        repair_ev,
        checkpoint_ev,
    ]);
    let diagram = project_diagram(&agents);
    // Repair + its checkpoint collapse into a single #3–#4 hop without bouncing back to Checks.
    assert_eq!(diagram.trace_hops.len(), 3);
    let last_hop = diagram.trace_hops.last().unwrap();
    assert_eq!(last_hop.sequence_label, "#3–#4");
    assert_eq!(last_hop.badge.label, "Repairing");
    let current = diagram.nodes.iter().find(|n| n.current).unwrap();
    assert_eq!(current.label, "Implement");
    assert_eq!(current.detail, "Repairing · #3–#4");
    assert_eq!(
        current.time.as_ref().unwrap().exact.as_deref(),
        Some(repair_time)
    );
}

#[test]
fn linked_reviewer_task_uses_own_track_across_queued_running_awaiting_and_completed_states() {
    let make_reviewer = |status: WorkStatus,
                         kind: WorkWorkflowKind,
                         parent_phase: WorkWorkflowPhase,
                         active_reviewer_id: bool| {
        let mut task = detail(status);
        task.mode = WorkMode::Review;
        task.agent_profile = "codex-primary".into();
        task.workflow_required = true;
        let mut wf = workflow_summary(kind, parent_phase);
        if active_reviewer_id {
            wf.reviewer_task_id = Some(task.task_id.clone());
        }
        task.workflow = Some(wf);
        task
    };

    // 1. Queued reviewer while parent workflow is in CodeReview
    let mut agents = reader_with(make_reviewer(
        WorkStatus::Queued,
        WorkWorkflowKind::Native,
        WorkWorkflowPhase::CodeReview,
        false,
    ));
    agents.events_loaded = true;
    agents.fold_stage_events(&[raw_event(1, WorkEventKind::Queued)]);
    let diagram = project_diagram(&agents);
    assert_eq!(diagram.track_label, "Linked review task");
    let labels: Vec<&str> = diagram.nodes.iter().map(|n| n.label.as_str()).collect();
    assert_eq!(
        labels,
        vec!["Queued", "Running", "Ready for review", "Accepted"]
    );
    let current = diagram.nodes.iter().find(|n| n.current).unwrap();
    assert_eq!(current.label, "Queued");
    assert_eq!(current.state, FlowStageState::Current);
    assert_eq!(diagram.current_badge, badge("Queued", BadgeTone::Neutral));

    // 2. Running reviewer with native checkpoint while parent workflow is in CodeReview
    let mut agents = reader_with(make_reviewer(
        WorkStatus::Running,
        WorkWorkflowKind::ExternalDatabase,
        WorkWorkflowPhase::CodeReview,
        true,
    ));
    agents.events_loaded = true;
    let mut checkpoint = raw_event(3, WorkEventKind::Checkpoint);
    checkpoint.progress = Some(WorkProgress {
        attempt_id: ATTEMPT.into(),
        sequence: 1,
        stage: WorkProgressStage::Progress,
        summary: "Inspecting candidate diff".into(),
    });
    checkpoint.progress_verified = true;
    agents.fold_stage_events(&[
        raw_event(1, WorkEventKind::Queued),
        raw_event(2, WorkEventKind::Started),
        checkpoint,
    ]);
    let diagram = project_diagram(&agents);
    assert_eq!(diagram.track_label, "Linked review task");
    let current = diagram.nodes.iter().find(|n| n.current).unwrap();
    assert_eq!(current.label, "Running");
    assert_eq!(current.state, FlowStageState::Current);
    assert_eq!(current.detail, "Running · #2–#3");
    assert_eq!(diagram.current_badge, badge("Running", BadgeTone::Accent));
    assert_eq!(diagram.trace_hops.len(), 2);
    assert_eq!(diagram.trace_hops[1].sequence_label, "#2–#3");

    // 3. AwaitingReview reviewer while parent workflow is in CodeReview
    let mut agents = reader_with(make_reviewer(
        WorkStatus::AwaitingReview,
        WorkWorkflowKind::ExternalDatabase,
        WorkWorkflowPhase::CodeReview,
        true,
    ));
    agents.events_loaded = true;
    agents.fold_stage_events(&[
        raw_event(1, WorkEventKind::Queued),
        raw_event(2, WorkEventKind::Started),
        raw_event(3, WorkEventKind::AwaitingReview),
    ]);
    let diagram = project_diagram(&agents);
    assert_eq!(diagram.track_label, "Linked review task");
    let current = diagram.nodes.iter().find(|n| n.current).unwrap();
    assert_eq!(current.label, "Ready for review");
    assert_eq!(current.state, FlowStageState::Current);

    // 4. Completed reviewer after parent workflow advances to Implement or Merged
    for parent_phase in [WorkWorkflowPhase::Implement, WorkWorkflowPhase::Completed] {
        let mut agents = reader_with(make_reviewer(
            WorkStatus::Completed,
            WorkWorkflowKind::Native,
            parent_phase,
            false,
        ));
        agents.events_loaded = true;
        agents.fold_stage_events(&[
            raw_event(1, WorkEventKind::Queued),
            raw_event(2, WorkEventKind::Started),
            raw_event(3, WorkEventKind::AwaitingReview),
            raw_event(4, WorkEventKind::Completed),
        ]);
        let diagram = project_diagram(&agents);
        assert_eq!(diagram.track_label, "Linked review task");
        let labels: Vec<&str> = diagram.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["Queued", "Running", "Ready for review", "Review complete"]
        );
        let current = diagram.nodes.iter().find(|n| n.current).unwrap();
        assert_eq!(current.label, "Review complete");
        assert_eq!(current.state, FlowStageState::Completed);
        assert_eq!(current.detail, "#4");
        assert_eq!(
            diagram.current_badge,
            badge("Review complete", BadgeTone::Success)
        );
    }
}

#[test]
fn linked_repair_child_task_tracks_own_implement_lifecycle_instead_of_parent_workflow() {
    let mut task = detail(WorkStatus::Running);
    task.mode = WorkMode::Implement;
    task.workflow_required = true;
    task.workflow = Some(workflow_summary(
        WorkWorkflowKind::Native,
        WorkWorkflowPhase::Completed,
    ));
    task.review = Some(WorkReviewSummary {
        retry_event: None,
        auto_repair: true,
        stage: "repairing".into(),
        review_id: Some(KEY.into()),
        feedback_id: None,
        repair_task_id: None,
        parent_task_id: Some(FOREIGN_WF.into()),
        round: 1,
        max_rounds: 3,
        open_findings: 1,
        verified_findings: 0,
        latest_check_status: Some("failed".into()),
        toolchain: None,
        handoff_reason: None,
        source_attempt_id: Some(ATTEMPT.into()),
        candidate_commit: Some("a".repeat(40)),
        workspace_digest: None,
        gate_manifest_sha256: None,
        required_hosted_green: false,
        can_accept: false,
        can_repair: false,
        can_retry: false,
        findings: vec![],
        pipeline_stages: vec![],
        pipeline_availability: PipelineAvailability::NoRun,
        pipeline_phase: PipelinePhase::Unknown,
    });
    let mut agents = reader_with(task);
    agents.events_loaded = true;
    agents.fold_stage_events(&[
        raw_event(1, WorkEventKind::Queued),
        raw_event(2, WorkEventKind::Started),
    ]);
    let diagram = project_diagram(&agents);
    assert_eq!(diagram.track_label, "Linked repair task");
    let current = diagram.nodes.iter().find(|n| n.current).unwrap();
    assert_eq!(current.label, "Running");
    assert_eq!(current.state, FlowStageState::Current);
}

#[test]
fn workflow_processing_phase_honors_authoritative_task_exception_states() {
    let cases = [
        (
            WorkStatus::QuotaBlocked,
            WorkEventKind::QuotaBlocked,
            FlowStageState::Warning,
            "Quota blocked",
            BadgeTone::Warning,
            "branch-quota_blocked",
            "Halted · Quota blocked · #4",
        ),
        (
            WorkStatus::BlockedAuth,
            WorkEventKind::BlockedAuth,
            FlowStageState::Warning,
            "Sign-in required",
            BadgeTone::Warning,
            "branch-blocked_auth",
            "Halted · Sign-in required · #4",
        ),
        (
            WorkStatus::BlockedPermission,
            WorkEventKind::BlockedPermission,
            FlowStageState::Warning,
            "Permission blocked",
            BadgeTone::Warning,
            "branch-blocked_permission",
            "Halted · Permission blocked · #4",
        ),
        (
            WorkStatus::NeedsReconcile,
            WorkEventKind::NeedsReconcile,
            FlowStageState::Warning,
            "Reconciliation required",
            BadgeTone::Warning,
            "branch-needs_reconcile",
            "Halted · Reconciliation required · #4",
        ),
        (
            WorkStatus::Failed,
            WorkEventKind::Failed,
            FlowStageState::Error,
            "Failed",
            BadgeTone::Error,
            "branch-failed",
            "Halted · Failed · #4",
        ),
        (
            WorkStatus::CancelRequested,
            WorkEventKind::CancelRequested,
            FlowStageState::Warning,
            "Stopping",
            BadgeTone::Warning,
            "branch-cancel_requested",
            "Stopping · #4",
        ),
        (
            WorkStatus::Cancelled,
            WorkEventKind::Cancelled,
            FlowStageState::Cancelled,
            "Cancelled",
            BadgeTone::Neutral,
            "branch-cancelled",
            "Halted · Cancelled · #4",
        ),
    ];

    for (
        status,
        event_kind,
        expected_state,
        expected_label,
        expected_tone,
        branch_id,
        detail_text,
    ) in cases
    {
        let mut task = detail(status);
        task.workflow = Some(workflow_summary(
            WorkWorkflowKind::Native,
            WorkWorkflowPhase::Implement,
        ));
        let mut agents = reader_with(task);
        agents.events_loaded = true;
        agents.fold_stage_events(&[
            wf_event(1, WorkWorkflowPhase::Plan, "Plan drafted"),
            wf_event(2, WorkWorkflowPhase::PlanReview, "Plan approved"),
            wf_event(3, WorkWorkflowPhase::Implement, "Implementing change"),
            raw_event(4, event_kind),
        ]);

        let diagram = project_diagram(&agents);
        assert_eq!(
            diagram.current_badge,
            badge(expected_label, expected_tone),
            "badge must reflect authoritative task exception {status:?}"
        );
        assert!(
            diagram
                .summary
                .contains(&format!("Stage 3 of 9 · {expected_label}")),
            "summary should reflect exception stage and label: {}",
            diagram.summary
        );

        assert_eq!(diagram.nodes[0].state, FlowStageState::Completed);
        assert_eq!(diagram.nodes[1].state, FlowStageState::Completed);
        assert_eq!(diagram.nodes[2].label, "Implement");
        assert!(diagram.nodes[2].current);
        assert_eq!(diagram.nodes[2].state, expected_state);
        assert_eq!(diagram.nodes[2].detail, detail_text);
        assert!(
            diagram.nodes[3..]
                .iter()
                .all(|n| n.state == FlowStageState::Skipped && !n.current),
            "all downstream workflow stages must be Skipped for {status:?}"
        );

        let ex_branch = diagram
            .branches
            .iter()
            .find(|b| b.id == branch_id)
            .expect("explicit exception branch must be attached to Implement");
        assert_eq!(ex_branch.kind, FlowBranchKind::Exception);
        assert_eq!(ex_branch.from_stage_label, "Implement");
        assert_eq!(ex_branch.label, expected_label);
        assert_eq!(ex_branch.state, expected_state);
        assert_eq!(ex_branch.detail, format!("{expected_label} · #4"));
        assert_eq!(
            ex_branch.time.as_ref().and_then(|t| t.exact.as_deref()),
            Some(TIME)
        );
    }
}

#[test]
fn external_workflow_repair_exception_and_reconcile_recovery_are_truthful() {
    // 1. External Muse workflow halted by QuotaBlocked during Repair propagates Warning to node & repair loop.
    let mut task = detail(WorkStatus::QuotaBlocked);
    task.attempt = None;
    task.agent_profile = "muse-db-primary".into();
    let mut wf = workflow_summary(
        WorkWorkflowKind::ExternalDatabase,
        WorkWorkflowPhase::Repair,
    );
    wf.code_revisions = 1;
    task.workflow = Some(wf);
    let mut agents = reader_with(task);
    agents.events_loaded = true;
    agents.fold_stage_events(&[
        wf_event(1, WorkWorkflowPhase::Plan, "Plan drafted"),
        wf_event(2, WorkWorkflowPhase::PlanReview, "Plan approved"),
        wf_event(3, WorkWorkflowPhase::Implement, "Implementing"),
        wf_event(4, WorkWorkflowPhase::Repair, "Addressing review"),
        raw_event(5, WorkEventKind::QuotaBlocked),
    ]);
    let diagram = project_diagram(&agents);
    assert_eq!(diagram.track_label, "Autonomous workflow · External Muse");
    assert_eq!(
        diagram.current_badge,
        badge("Quota blocked", BadgeTone::Warning)
    );
    let labels: Vec<&str> = diagram.nodes.iter().map(|n| n.label.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "Plan",
            "Plan review",
            "Implement",
            "Code review",
            "Checks",
            "Merge",
            "Merged"
        ]
    );
    assert!(diagram.nodes[2].current);
    assert_eq!(diagram.nodes[2].state, FlowStageState::Warning);
    assert!(diagram.nodes[3..]
        .iter()
        .all(|n| n.state == FlowStageState::Skipped));
    let repair_loop = diagram
        .branches
        .iter()
        .find(|b| b.id == "branch-code-repair")
        .expect("repair loop branch");
    assert_eq!(repair_loop.state, FlowStageState::Warning);
    let quota_branch = diagram
        .branches
        .iter()
        .find(|b| b.id == "branch-quota_blocked")
        .expect("quota exception branch");
    assert_eq!(quota_branch.from_stage_label, "Implement");
    assert_eq!(quota_branch.kind, FlowBranchKind::Exception);

    // 2. Active NeedsReconcile on a workflow suppresses stale recovery branch even after an earlier resume.
    let mut rec_task = detail(WorkStatus::NeedsReconcile);
    rec_task.workflow = Some(workflow_summary(
        WorkWorkflowKind::Native,
        WorkWorkflowPhase::Implement,
    ));
    let mut rec_agents = reader_with(rec_task);
    rec_agents.events_loaded = true;
    rec_agents.fold_stage_events(&[
        wf_event(1, WorkWorkflowPhase::Implement, "Implementing"),
        raw_event(2, WorkEventKind::NeedsReconcile),
        raw_event(3, WorkEventKind::Resumed),
        raw_event(4, WorkEventKind::NeedsReconcile),
    ]);
    let active_reconcile = project_diagram(&rec_agents);
    assert!(active_reconcile
        .branches
        .iter()
        .any(|b| b.id == "branch-needs_reconcile" && b.kind == FlowBranchKind::Exception));
    assert!(!active_reconcile
        .branches
        .iter()
        .any(|b| b.id == "branch-reconcile-recovered"));

    // 3. Once resumed back to Running, the workflow returns to Current/Upcoming and records recovery.
    rec_agents.task.as_mut().unwrap().status = WorkStatus::Running;
    rec_agents.fold_stage_events(&[raw_event(5, WorkEventKind::Resumed)]);
    let recovered = project_diagram(&rec_agents);
    assert_eq!(
        recovered.current_badge,
        badge("Implementing", BadgeTone::Accent)
    );
    assert_eq!(recovered.nodes[2].state, FlowStageState::Current);
    assert!(recovered.nodes[3..]
        .iter()
        .all(|n| n.state == FlowStageState::Upcoming));
    assert!(!recovered
        .branches
        .iter()
        .any(|b| b.id == "branch-needs_reconcile"));
    assert!(recovered
        .branches
        .iter()
        .any(|b| b.id == "branch-reconcile-recovered" && b.kind == FlowBranchKind::Loop));
}
