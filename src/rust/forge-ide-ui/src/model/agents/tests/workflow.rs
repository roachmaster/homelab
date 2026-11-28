use super::*;

fn policy() -> WorkWorkflowPolicy {
    WorkWorkflowPolicy {
        policy_digest: "c".repeat(64),
        policy_id: None,
        policy_generation: None,
        author_profile: "agy-primary".into(),
        reviewer_profile: "codex-primary".into(),
        max_plan_revisions: 3,
        max_code_revisions: 3,
        auto_merge: true,
    }
}
fn configure(agents: &mut Agents) {
    let catalog = agents.catalog.as_mut().unwrap();
    catalog.projects[0].workflow = Some(policy());
    if !catalog.profiles[0].modes.contains(&WorkMode::Implement) {
        catalog.profiles[0].modes.push(WorkMode::Implement);
    }
    let mut reviewer = catalog.profiles[0].clone();
    reviewer.alias = "codex-primary".into();
    reviewer.label = "Codex".into();
    reviewer.backend = WorkBackend::Codex;
    reviewer.modes = vec![WorkMode::Review];
    catalog.profiles.push(reviewer);
    agents.choose_mode();
}
fn add_external(agents: &mut Agents) {
    agents.catalog.as_mut().unwrap().profiles.push(WorkProfile {
        alias: "muse-db-primary".into(),
        label: "Muse database runner".into(),
        backend: WorkBackend::Muse,
        model: "External runner".into(),
        modes: vec![WorkMode::Plan, WorkMode::Review],
        branch: None,
        transport: Some(WorkTransport::ExternalDb),
    });
}

#[test]
fn external_assignment_is_explicit_and_does_not_bypass_native_workflow() {
    let mut agents = ready();
    configure(&mut agents);
    add_external(&mut agents);
    draft(&mut agents);
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, false);
    assert!(
        !view
            .choices
            .iter()
            .find(|b| b.id == "agents-profile")
            .unwrap()
            .disabled
    );
    step(
        &mut agents,
        UiEvent::SelectAgentProfile {
            value: "muse-db-primary".into(),
        },
        "external",
    );
    assert_eq!(agents.profile, "muse-db-primary");
    assert!(agents.workflow_policy().is_none());
    assert!(agents.can_submit());
    step(
        &mut agents,
        UiEvent::SelectAgentProfile {
            value: "codex-primary".into(),
        },
        "wrong-role",
    );
    assert_eq!(agents.profile, "muse-db-primary");
    let effects = step(
        &mut agents,
        UiEvent::SendAgentTask {
            idempotency_key: KEY.into(),
        },
        "send",
    );
    assert!(
        matches!(&effects[0], UiEffect::Work(WorkRequest::WorkSubmit {
        agent_profile, workflow_policy_digest: None, mode: WorkMode::Plan, auto_repair: false, ..
    }) if agent_profile == "muse-db-primary")
    );
    agents.pending = None;
    step(
        &mut agents,
        UiEvent::SelectAgentProfile {
            value: "agy-primary".into(),
        },
        "native",
    );
    assert_eq!(agents.profile, "agy-primary");
    assert!(agents.workflow_policy().is_some());
    step(
        &mut agents,
        UiEvent::SelectAgentMode {
            value: "implement".into(),
        },
        "no-bypass",
    );
    assert_eq!(agents.mode, Some(WorkMode::Plan));
}

#[test]
fn external_artifact_is_safe_to_read_and_never_admits_native_acceptance() {
    let mut agents = ready();
    agents.pane = Pane::Reader;
    let mut task = detail(WorkStatus::AwaitingReview);
    task.attempt = None;
    task.agent_profile = "muse-db-primary".into();
    task.external_result = Some(WorkExternalResult {
        assignment_id: KEY.into(),
        provider: "muse-db".into(),
        sha256: "e".repeat(64),
        content: "# External plan\n<script>alert(1)</script>".into(),
        submitted_at: TIME.into(),
        summary: "Plan submitted".into(),
    });
    assert!(task.is_valid());
    let mut review_claim = task.clone();
    review_claim.review_required = Some(true);
    assert!(!review_claim.is_valid());
    let mut forged = task.clone();
    forged.attempt = detail(WorkStatus::AwaitingReview).attempt;
    assert!(
        !forged.is_valid(),
        "external artifacts cannot carry native process claims"
    );
    agents.task = Some(task);
    assert!(!agents.can_accept());
    assert!(!agents.can_resume());
    assert!(!agents.finished_plan());
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, false);
    assert!(view
        .visibility
        .iter()
        .any(|v| v.id == "agents-external-result-panel" && v.visible));
    let result = view
        .transcripts
        .iter()
        .find(|t| t.id == "agents-external-result")
        .unwrap();
    assert_eq!(result.messages.len(), 1);
    assert!(!result.messages[0]
        .rendered_html
        .as_deref()
        .unwrap_or("")
        .contains("<script>"));
}
pub(super) fn summary(phase: WorkWorkflowPhase) -> WorkWorkflowSummary {
    WorkWorkflowSummary {
        retry_event: None,
        kind: WorkWorkflowKind::Native,
        reviewer_task_id: None,
        candidate_commit: None,
        merge_commit: None,
        workflow_id: KEY.into(),
        policy_digest: "c".repeat(64),
        phase,
        author_profile: "agy-primary".into(),
        reviewer_profile: "codex-primary".into(),
        plan_revisions: 1,
        max_plan_revisions: 3,
        code_revisions: 0,
        max_code_revisions: 3,
        escalation_reason: None,
        can_cancel: !matches!(
            phase,
            WorkWorkflowPhase::Completed | WorkWorkflowPhase::Cancelled
        ),
    }
}
fn autonomous(phase: WorkWorkflowPhase) -> Agents {
    let mut agents = finished_plan(WorkStatus::AwaitingReview);
    configure(&mut agents);
    let task = agents.task.as_mut().unwrap();
    task.workflow_required = true;
    task.workflow = Some(summary(phase));
    agents
}

#[test]
fn event_retry_progress_is_independent_of_lifetime_revision_history() {
    let mut agents = autonomous(WorkWorkflowPhase::Repair);
    let task = agents.task.as_mut().unwrap();
    let workflow = task.workflow.as_mut().unwrap();
    workflow.code_revisions = 40;
    workflow.max_code_revisions = 3; // Retained historical policy, not a task cap.
    let event = WorkRetryEvent {
        event_id: KEY.into(),
        kind: WorkRetryKind::Tests,
        used: 4,
        limit: MAX_AGENT_RETRIES,
        status: WorkRetryStatus::Open,
    };
    workflow.retry_event = Some(event.clone());
    task.retry_event = Some(event.clone());
    assert!(task.is_valid());
    let task_summary = task.summary();
    assert_eq!(agents.task_summary_badge(&task_summary).label, "Repairing");
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, true);
    assert!(view
        .texts
        .iter()
        .any(|binding| binding.id == "agents-retry-event"
            && binding.text == "Tests retry budget · 4 of 20 used · Open"));
    assert!(view
        .texts
        .iter()
        .any(|binding| binding.id == "agents-workflow-revisions"
            && binding.text == "Plan revisions 1 · Code revisions 40"));
}

#[test]
fn terminal_projection_badges_preserve_live_retries_and_settle_terminal_states() {
    let cases = [
        (
            WorkWorkflowPhase::Repair,
            WorkRetryKind::Review,
            2,
            WorkRetryStatus::Open,
            "Repairing",
        ),
        (
            WorkWorkflowPhase::Checks,
            WorkRetryKind::Verification,
            0,
            WorkRetryStatus::Open,
            "Running checks",
        ),
        (
            WorkWorkflowPhase::Repair,
            WorkRetryKind::FeedbackDelivery,
            1,
            WorkRetryStatus::Open,
            "Repairing",
        ),
        (
            WorkWorkflowPhase::Escalated,
            WorkRetryKind::Review,
            2,
            WorkRetryStatus::Resolved,
            "Needs attention",
        ),
        (
            WorkWorkflowPhase::Escalated,
            WorkRetryKind::Verification,
            0,
            WorkRetryStatus::Resolved,
            "Needs attention",
        ),
        (
            WorkWorkflowPhase::Cancelled,
            WorkRetryKind::FeedbackDelivery,
            1,
            WorkRetryStatus::Resolved,
            "Cancelled",
        ),
        (
            WorkWorkflowPhase::Escalated,
            WorkRetryKind::Review,
            MAX_AGENT_RETRIES,
            WorkRetryStatus::Exhausted,
            "Needs attention",
        ),
    ];
    for (phase, kind, used, status, expected_label) in cases {
        let mut agents = autonomous(phase);
        let task = agents.task.as_mut().unwrap();
        let event = WorkRetryEvent {
            event_id: KEY.into(),
            kind,
            used,
            limit: MAX_AGENT_RETRIES,
            status,
        };
        task.workflow.as_mut().unwrap().retry_event = Some(event.clone());
        task.retry_event = Some(event);
        assert!(task.is_valid());
        let task_summary = task.summary();
        assert_eq!(
            agents.task_summary_badge(&task_summary).label,
            expected_label
        );
    }
}

#[test]
fn configured_assignment_uses_pinned_roles_without_manual_selections_and_retries_exact_policy() {
    let mut agents = ready();
    configure(&mut agents);
    draft(&mut agents);
    assert_eq!(agents.mode, Some(WorkMode::Plan));
    assert_eq!(agents.profile, "agy-primary");
    step(
        &mut agents,
        UiEvent::SelectAgentProfile {
            value: "codex-primary".into(),
        },
        "stale-profile",
    );
    step(
        &mut agents,
        UiEvent::SelectAgentMode {
            value: "implement".into(),
        },
        "stale-mode",
    );
    step(
        &mut agents,
        UiEvent::SetAgentAutoRepair {
            value: true,
            task_id: None,
            expected_revision: None,
        },
        "stale-opt-in",
    );
    let effects = step(
        &mut agents,
        UiEvent::SendAgentTask {
            idempotency_key: KEY.into(),
        },
        "submit",
    );
    assert!(
        matches!(&effects[0],UiEffect::Work(WorkRequest::WorkSubmit {workflow_policy_digest:Some(digest),agent_profile,mode:WorkMode::Plan,auto_repair:false,..}) if digest==&"c".repeat(64) && agent_profile=="agy-primary")
    );
    agents.network_failed("submit", "watch".into(), &mut vec![]);
    let saved = agents.snapshot().unwrap();
    assert!(saved.is_valid());
    agents.catalog.as_mut().unwrap().projects[0]
        .workflow
        .as_mut()
        .unwrap()
        .policy_digest = "d".repeat(64);
    let catalog = agents.catalog.as_mut().unwrap();
    let mut replacement = catalog.profiles.remove(0);
    replacement.alias = "replacement-author".into();
    catalog.profiles.push(replacement);
    catalog.projects[0]
        .workflow
        .as_mut()
        .unwrap()
        .author_profile = "replacement-author".into();
    agents.choose_mode();
    assert_eq!(
        agents.profile, "agy-primary",
        "uncertain intent retains the original author"
    );
    assert!(
        agents.snapshot().unwrap().is_valid(),
        "role drift cannot invalidate its saved admission checkpoint"
    );
    let effects = step(&mut agents, UiEvent::RetryAgentRequest {}, "retry");
    assert!(
        matches!(&effects[0],UiEffect::Work(WorkRequest::WorkSubmit {workflow_policy_digest:Some(digest),..}) if digest==&"c".repeat(64))
    );
    agents.pending = None;
    agents.retry = None;
    step(&mut agents, UiEvent::AgentsNewTask {}, "new-assignment");
    assert_eq!(
        agents.profile, "replacement-author",
        "a new assignment uses the current configured author"
    );
}
#[test]
fn unavailable_configured_reviewer_blocks_new_submission_without_manual_fallback() {
    let mut agents = ready();
    configure(&mut agents);
    draft(&mut agents);
    agents.catalog.as_mut().unwrap().profiles.pop();
    assert!(!agents.can_submit());
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, true);
    assert!(view
        .visibility
        .iter()
        .any(|b| b.id == "agents-manual-assignment" && !b.visible));
    assert!(view
        .texts
        .iter()
        .any(|b| b.id == "agents-assignment-policy" && b.text.contains("unavailable")));
}
#[test]
fn autonomous_routine_manual_actions_and_attestations_are_blocked_in_rust() {
    let mut agents = autonomous(WorkWorkflowPhase::PlanReview);
    assert!(!agents.finished_plan());
    assert!(!agents.can_accept());
    assert!(!agents.can_resume());
    for event in [
        plan_event(WorkPlanDecision::Resume),
        plan_event(WorkPlanDecision::Revise),
        UiEvent::AcceptAgentTask {
            idempotency_key: KEY.into(),
        },
        UiEvent::ResumeAgentTask {
            idempotency_key: KEY.into(),
        },
        UiEvent::SetAgentReviewNote {
            value: "manual override".into(),
        },
    ] {
        assert!(step(&mut agents, event, "blocked").is_empty());
    }
    assert!(agents.review_note.is_empty());
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, true);
    for id in [
        "agents-plan-actions",
        "agents-review",
        "agents-accept",
        "agents-resume",
        "agents-verification-actions",
    ] {
        assert!(view.visibility.iter().any(|b| b.id == id && !b.visible));
    }
    assert!(view
        .texts
        .iter()
        .any(|b| b.id == "agents-workflow-revisions"
            && b.text == "Plan revisions 1 · Code revisions 0"));
}
#[test]
fn missing_required_workflow_cannot_enable_legacy_approval_or_cancel() {
    let mut agents = autonomous(WorkWorkflowPhase::PlanReview);
    let task = agents.task.as_mut().unwrap();
    task.workflow = None;
    task.review_required = Some(false);
    assert!(!agents.finished_plan());
    assert!(!agents.can_cancel());
    assert!(!agents.can_accept());
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, true);
    assert!(view
        .texts
        .iter()
        .any(|b| b.id == "agents-workflow-help" && b.text.contains("unavailable")));
}

#[test]
fn shared_retry_allowance_displays_preserved_counts_for_native_and_external_agents() {
    for kind in [WorkWorkflowKind::Native, WorkWorkflowKind::ExternalDatabase] {
        let mut agents = autonomous(WorkWorkflowPhase::PlanRevision);
        let task = agents.task.as_mut().unwrap();
        let workflow = task.workflow.as_mut().unwrap();
        workflow.kind = kind;
        workflow.plan_revisions = 4;
        workflow.max_plan_revisions = MAX_AGENT_RETRIES;
        workflow.code_revisions = 3;
        workflow.max_code_revisions = MAX_AGENT_RETRIES;
        if kind == WorkWorkflowKind::ExternalDatabase {
            workflow.author_profile = "muse-db-primary".into();
            task.agent_profile = "muse-db-primary".into();
        }
        assert!(workflow.is_valid());
        let mut view = ViewModel::default();
        agents.project(&mut view, true, true, true);
        assert!(view
            .texts
            .iter()
            .any(|binding| binding.id == "agents-workflow-revisions"
                && binding.text == "Plan revisions 4 · Code revisions 3"));
        let mut review = review_summary(false);
        review.round = MAX_AGENT_RETRIES;
        review.max_rounds = MAX_AGENT_RETRIES;
        assert!(review.is_valid());
        review.round += 1;
        assert!(review.is_valid());
    }
}
#[test]
fn workflow_review_and_hosted_progress_poll_detail_without_owner_prompts() {
    let mut agents = autonomous(WorkWorkflowPhase::CodeReview);
    assert!(agents.processing());
    let mut effects = vec![];
    agents.events_loaded = true;
    agents.history_loaded = true;
    agents.history_task = Some(TASK.into());
    agents.history_correlation = Some("99999999-9999-4999-8999-999999999999".into());
    agents.schedule("phase-watch".into(), &mut effects);
    assert!(matches!(&effects[0], UiEffect::AgentsWatch { .. }));
    let effects = step(
        &mut agents,
        UiEvent::PollAgents {
            watch: "phase-watch".into(),
        },
        "detail",
    );
    assert!(matches!(
        &effects[0],
        UiEffect::Work(WorkRequest::WorkGet { .. })
    ));
}
#[test]
fn autonomous_cancel_uses_admitted_capability_even_while_parent_awaits_review() {
    let mut agents = autonomous(WorkWorkflowPhase::PlanReview);
    assert!(agents.can_cancel());
    let effects = step(
        &mut agents,
        UiEvent::CancelAgentTask {
            idempotency_key: KEY.into(),
        },
        "cancel",
    );
    assert!(
        matches!(&effects[0],UiEffect::Work(WorkRequest::WorkCancel {task_id,expected_revision:4,..}) if task_id==TASK)
    );
    agents.pending = None;
    agents
        .task
        .as_mut()
        .unwrap()
        .workflow
        .as_mut()
        .unwrap()
        .can_cancel = false;
    assert!(step(
        &mut agents,
        UiEvent::CancelAgentTask {
            idempotency_key: KEY.into()
        },
        "not-cancellable"
    )
    .is_empty());
}

#[test]
fn new_assignment_cannot_discard_an_inflight_initial_or_refreshed_catalog() {
    for keep_cached_catalog in [false, true] {
        let mut agents = ready();
        configure(&mut agents);
        let mut incoming = agents.catalog.clone().unwrap();
        incoming.projects[0]
            .workflow
            .as_mut()
            .unwrap()
            .author_profile = "refreshed-author".into();
        incoming.profiles[0].alias = "refreshed-author".into();
        incoming.profiles[0].label = "Refreshed author".into();
        if !keep_cached_catalog {
            agents.catalog = None;
        }
        agents.pending = Some(WorkRequest::WorkCatalog {
            request_id: "loading-catalog".into(),
            workflow_options_version: Some(1),
        });
        let mut view = ViewModel::default();
        agents.project(&mut view, true, true, true);
        assert!(view
            .buttons
            .iter()
            .any(|b| b.id == "agents-new" && b.disabled));
        assert!(step(&mut agents, UiEvent::AgentsNewTask {}, "premature-new").is_empty());
        assert_eq!(agents.pane, Pane::List);
        assert!(
            matches!(&agents.pending,Some(WorkRequest::WorkCatalog {request_id, ..}) if request_id=="loading-catalog")
        );
        let effects = step(
            &mut agents,
            UiEvent::Work(WorkResponse::WorkCatalog {
                request_id: "loading-catalog".into(),
                projects: incoming.projects,
                profiles: incoming.profiles,
                worker_status: incoming.worker_status,
                observed_at: incoming.observed_at,
                agent_branches: vec![],
                mcp_presence: None,
            }),
            "loaded",
        );
        assert!(effects
            .iter()
            .any(|e| matches!(e, UiEffect::Work(WorkRequest::WorkList { .. }))));
        assert!(agents.assignment_catalog_ready());
        step(&mut agents, UiEvent::AgentsNewTask {}, "new-after-catalog");
        assert_eq!(agents.pane, Pane::Compose);
        assert_eq!(agents.profile, "refreshed-author");
        let mut view = ViewModel::default();
        agents.project(&mut view, true, true, true);
        assert!(view.texts.iter().any(|b| b.id == "agents-assignment-roles"
            && b.text == "Refreshed author authors · Codex reviews"));
        assert!(view
            .visibility
            .iter()
            .any(|b| b.id == "agents-manual-assignment" && !b.visible));
    }
}

#[test]
fn task_list_uses_authoritative_phases_and_preserves_explicit_manual_history() {
    let mut agents = ready();
    configure(&mut agents);
    let mut task = detail(WorkStatus::AwaitingReview).summary();
    task.workflow_required = Some(true);
    for (phase, label, tone) in [
        (
            WorkWorkflowPhase::PlanReview,
            "Reviewing plan",
            BadgeTone::Accent,
        ),
        (
            WorkWorkflowPhase::Checks,
            "Running checks",
            BadgeTone::Accent,
        ),
        (
            WorkWorkflowPhase::CodeReview,
            "Reviewing code",
            BadgeTone::Accent,
        ),
        (
            WorkWorkflowPhase::Hosted,
            "Hosted checks pending",
            BadgeTone::Accent,
        ),
        (WorkWorkflowPhase::Merging, "Merging", BadgeTone::Accent),
        (WorkWorkflowPhase::Completed, "Merged", BadgeTone::Success),
        (
            WorkWorkflowPhase::Escalated,
            "Needs attention",
            BadgeTone::Warning,
        ),
    ] {
        task.workflow_phase = Some(phase);
        agents.tasks = vec![task.clone()];
        let mut view = ViewModel::default();
        agents.project(&mut view, true, true, true);
        let list = view.lists.iter().find(|b| b.id == "agents-tasks").unwrap();
        assert_eq!(
            list.rows[0].summary.as_ref().unwrap().badge,
            badge(label, tone)
        );
    }
    task.workflow_phase = None;
    assert_eq!(
        agents.task_summary_badge(&task).label,
        "Workflow state unavailable"
    );
    task.workflow_required = None;
    assert_eq!(
        agents.task_summary_badge(&task).label,
        "Workflow state unavailable"
    );
    task.workflow_required = Some(false);
    assert_eq!(agents.task_summary_badge(&task).label, "Ready for review");
    agents.catalog.as_mut().unwrap().projects[0].workflow = None;
    task.workflow_required = None;
    assert_eq!(agents.task_summary_badge(&task).label, "Ready for review");
    task.workflow_required = Some(true);
    task.workflow_phase = Some(WorkWorkflowPhase::Implement);
    task.mode = WorkMode::Review;
    task.status = WorkStatus::Completed;
    assert_eq!(agents.task_summary_badge(&task).label, "Review complete");
}

#[test]
fn autonomous_list_continues_existing_polling_until_the_workflow_is_terminal() {
    let mut agents = ready();
    let mut task = detail(WorkStatus::AwaitingReview).summary();
    task.workflow_required = Some(true);
    task.workflow_phase = Some(WorkWorkflowPhase::Hosted);
    agents.tasks = vec![task];
    assert!(agents.processing());
    let mut effects = vec![];
    agents.schedule("list-watch".into(), &mut effects);
    assert!(matches!(&effects[0], UiEffect::AgentsWatch { .. }));
    let effects = step(
        &mut agents,
        UiEvent::PollAgents {
            watch: "list-watch".into(),
        },
        "phase-list",
    );
    assert!(matches!(
        &effects[0],
        UiEffect::Work(WorkRequest::WorkList { .. })
    ));
    agents.tasks[0].workflow_phase = Some(WorkWorkflowPhase::Completed);
    assert!(!agents.processing());
}

#[test]
fn default_readonly_bootstrap_accepts_saved_navigation_without_overwriting_genuine_work() {
    let mut source = ready();
    draft(&mut source);
    let saved = source.snapshot().unwrap();
    let mut agents = Agents::default();
    agents.open(
        "workspace",
        true,
        false,
        "bootstrap".into(),
        "usage".into(),
        &mut vec![],
    );
    assert!(matches!(
        agents.pending,
        Some(WorkRequest::WorkCatalog { .. })
    ));
    let mut effects = vec![];
    agents.restore(
        saved.clone(),
        true,
        false,
        "restore".into(),
        "restore-usage".into(),
        &mut effects,
    );
    assert_eq!(agents.prompt, saved.prompt);
    assert_eq!(agents.pane, Pane::Compose);
    assert!(
        matches!(&agents.pending,Some(WorkRequest::WorkCatalog{request_id, ..})if request_id=="restore")
    );
    let mut old = saved;
    old.prompt = "Must not replace current work".into();
    agents.restore(
        old,
        true,
        false,
        "stale".into(),
        "stale-usage".into(),
        &mut effects,
    );
    assert_ne!(agents.prompt, "Must not replace current work");
}

fn author_options(agents: &mut Agents) {
    configure(agents);
    let catalog = agents.catalog.as_mut().unwrap();
    let mut grok = catalog.profiles[0].clone();
    grok.alias = "grok-primary".into();
    grok.label = "Grok".into();
    grok.backend = WorkBackend::Grok;
    catalog.profiles.push(grok);
    let mut default = policy();
    default.author_profile = "grok-primary".into();
    default.policy_digest = "d".repeat(64);
    default.policy_id = Some("44444444-4444-4444-8444-444444444444".into());
    default.policy_generation = Some(1);
    let mut agy = policy();
    agy.policy_id = Some("55555555-5555-4555-8555-555555555555".into());
    agy.policy_generation = Some(1);
    catalog.projects[0].workflow = Some(default);
    catalog.projects[0].workflow_options = vec![agy];
    agents.profile = "grok-primary".into();
    agents.choose_mode();
}

#[test]
fn explicit_native_author_uses_its_policy_and_uncertain_retry_retains_exact_selection() {
    let mut agents = ready();
    author_options(&mut agents);
    add_external(&mut agents);
    draft(&mut agents);
    assert_eq!(agents.profile, "grok-primary");
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, false);
    assert!(view
        .visibility
        .iter()
        .any(|v| v.id == "agents-manual-assignment" && v.visible));
    let choices = view
        .choices
        .iter()
        .find(|v| v.id == "agents-profile")
        .unwrap();
    assert!(!choices.disabled);
    assert_eq!(
        choices
            .options
            .iter()
            .map(|o| o.value.as_str())
            .collect::<Vec<_>>(),
        ["agy-primary", "grok-primary", "muse-db-primary"]
    );
    step(
        &mut agents,
        UiEvent::SelectAgentProfile {
            value: "agy-primary".into(),
        },
        "select-agy",
    );
    assert_eq!(agents.profile, "agy-primary");
    agents.choose_mode();
    assert_eq!(
        agents.profile, "agy-primary",
        "normal form projection does not snap back to Grok"
    );
    let effects = step(
        &mut agents,
        UiEvent::SendAgentTask {
            idempotency_key: KEY.into(),
        },
        "submit-agy",
    );
    let UiEffect::Work(
        saved @ WorkRequest::WorkSubmit {
            agent_profile,
            workflow_policy_id,
            workflow_policy_digest,
            mode,
            ..
        },
    ) = &effects[0]
    else {
        panic!("expected selected author submit")
    };
    assert_eq!(agent_profile, "agy-primary");
    assert_eq!(*mode, WorkMode::Plan);
    assert_eq!(
        workflow_policy_id.as_deref(),
        Some("55555555-5555-4555-8555-555555555555")
    );
    assert_eq!(
        workflow_policy_digest.as_deref(),
        Some("c".repeat(64).as_str())
    );
    let saved = saved.clone();
    agents.network_failed("submit-agy", "retry-watch".into(), &mut vec![]);
    agents.catalog.as_mut().unwrap().projects[0]
        .workflow_options
        .clear();
    agents.choose_mode();
    assert_eq!(agents.profile, "agy-primary");
    let retried = step(&mut agents, UiEvent::RetryAgentRequest {}, "retry-agy");
    assert_eq!(
        retried,
        vec![UiEffect::Work(rekey(saved, "retry-agy".into()))]
    );
}

#[test]
fn extra_native_author_requires_independent_reviewer_and_native_plan_implementation_modes() {
    let mut agents = ready();
    author_options(&mut agents);
    draft(&mut agents);
    step(
        &mut agents,
        UiEvent::SelectAgentProfile {
            value: "agy-primary".into(),
        },
        "select",
    );
    for missing in [WorkMode::Implement, WorkMode::Plan] {
        let mut unavailable = ready();
        author_options(&mut unavailable);
        draft(&mut unavailable);
        step(
            &mut unavailable,
            UiEvent::SelectAgentProfile {
                value: "agy-primary".into(),
            },
            "select-unavailable",
        );
        unavailable.catalog.as_mut().unwrap().profiles[0]
            .modes
            .retain(|mode| *mode != missing);
        assert!(!unavailable.can_submit());
        assert!(step(
            &mut unavailable,
            UiEvent::SendAgentTask {
                idempotency_key: KEY.into()
            },
            "no-author-mode"
        )
        .is_empty());
    }
    agents
        .catalog
        .as_mut()
        .unwrap()
        .profiles
        .retain(|p| p.alias != "codex-primary");
    assert!(!agents.can_submit());
    assert!(step(
        &mut agents,
        UiEvent::SendAgentTask {
            idempotency_key: KEY.into()
        },
        "no-reviewer"
    )
    .is_empty());
}

#[test]
fn legacy_catalog_remains_valid_and_extra_policy_author_and_digest_must_be_unique() {
    let mut agents = ready();
    author_options(&mut agents);
    let catalog = agents.catalog.as_ref().unwrap();
    assert!(catalog.is_valid());
    let mut legacy = catalog.clone();
    legacy.projects[0].workflow_options.clear();
    assert!(legacy.is_valid());
    let encoded = serde_json::to_value(&legacy.projects[0]).unwrap();
    assert!(encoded.get("workflow_options").is_none());
    assert!(serde_json::from_value::<WorkProject>(encoded)
        .unwrap()
        .workflow_options
        .is_empty());
    let mut duplicate = catalog.clone();
    let duplicate_policy = duplicate.projects[0].workflow.clone().unwrap();
    duplicate.projects[0]
        .workflow_options
        .push(duplicate_policy);
    assert!(!duplicate.is_valid());
    let mut same_digest = catalog.clone();
    same_digest.projects[0].workflow_options[0].policy_digest = "d".repeat(64);
    assert!(!same_digest.is_valid());
    let mut same_id = catalog.clone();
    same_id.projects[0].workflow_options[0].policy_id = same_id.projects[0]
        .workflow
        .as_ref()
        .unwrap()
        .policy_id
        .clone();
    assert!(!same_id.is_valid());
    for body in [
        r#"{"kind":"work_catalog","request_id":"read","workflow_options_version":null}"#,
        r#"{"kind":"work_catalog","request_id":"read","workflow_options_version":true}"#,
        r#"{"kind":"work_catalog","request_id":"read","workflow_options_version":2}"#,
        r#"{"kind":"work_catalog","request_id":"read","workflow_options_version":1,"workflow_options_version":1}"#,
    ] {
        assert!(serde_json::from_str::<WorkRequest>(body).is_err());
    }
}

#[test]
fn catalog_defaults_to_grok_but_removing_selected_agy_never_substitutes_another_author() {
    let mut agents = ready();
    author_options(&mut agents);
    let mut incoming = agents.catalog.clone().unwrap();
    agents.catalog = None;
    agents.profile.clear();
    let accept = |agents: &mut Agents, catalog: WorkCatalog, id: &str| {
        agents.pending = Some(WorkRequest::WorkCatalog {
            request_id: id.into(),
            workflow_options_version: Some(1),
        });
        step(
            agents,
            UiEvent::Work(WorkResponse::WorkCatalog {
                request_id: id.into(),
                projects: catalog.projects,
                profiles: catalog.profiles,
                worker_status: catalog.worker_status,
                observed_at: catalog.observed_at,
                agent_branches: catalog.agent_branches,
                mcp_presence: catalog.mcp_presence,
            }),
            "accepted",
        );
        agents.pending = None;
    };
    accept(&mut agents, incoming.clone(), "initial");
    assert_eq!(
        agents.profile, "grok-primary",
        "default policy wins over catalog profile ordering"
    );
    draft(&mut agents);
    step(
        &mut agents,
        UiEvent::SelectAgentProfile {
            value: "agy-primary".into(),
        },
        "selected",
    );
    incoming.projects[0].workflow_options.clear();
    accept(&mut agents, incoming, "removed-option");
    assert_eq!(agents.profile, "agy-primary");
    assert!(!agents.can_submit());
    assert!(step(
        &mut agents,
        UiEvent::SendAgentTask {
            idempotency_key: KEY.into()
        },
        "must-not-submit-grok"
    )
    .is_empty());
}

#[test]
fn restored_unsent_agy_draft_stays_blocked_when_first_catalog_removes_its_author_or_policy() {
    for remove_profile in [false, true] {
        let mut source = ready();
        author_options(&mut source);
        draft(&mut source);
        step(
            &mut source,
            UiEvent::SelectAgentProfile {
                value: "agy-primary".into(),
            },
            "select-agy",
        );
        let saved = source.snapshot().unwrap();
        let mut incoming = source.catalog.take().unwrap();
        incoming.projects[0].workflow_options.clear();
        if remove_profile {
            incoming
                .profiles
                .retain(|profile| profile.alias != "agy-primary");
        }
        let mut restored = Agents::default();
        restored.restore(
            saved.clone(),
            true,
            false,
            "restore".into(),
            "usage".into(),
            &mut vec![],
        );
        let effects = step(
            &mut restored,
            UiEvent::Work(WorkResponse::WorkCatalog {
                request_id: "restore".into(),
                projects: incoming.projects,
                profiles: incoming.profiles,
                worker_status: incoming.worker_status,
                observed_at: incoming.observed_at,
                agent_branches: incoming.agent_branches,
                mcp_presence: incoming.mcp_presence,
            }),
            "accepted",
        );
        assert!(effects
            .iter()
            .all(|effect| !matches!(effect, UiEffect::Work(request) if request.is_mutation())));
        restored.pending = None;
        assert_eq!(restored.profile, "agy-primary");
        assert_eq!(restored.prompt, saved.prompt);
        assert_eq!(restored.criteria, saved.acceptance_criteria);
        assert_eq!(restored.pane, Pane::Compose);
        assert!(!restored.can_submit());
        let mut view = ViewModel::default();
        restored.project(&mut view, true, true, false);
        assert!(
            view.visibility
                .iter()
                .any(|binding| binding.id == "agents-manual-assignment" && binding.visible),
            "the sole remaining author must remain reachable for explicit reselection"
        );
        let authors = view
            .choices
            .iter()
            .find(|binding| binding.id == "agents-profile")
            .unwrap();
        assert!(!authors.disabled);
        assert_eq!(authors.value, "agy-primary");
        assert_eq!(
            authors
                .options
                .iter()
                .map(|option| option.value.as_str())
                .collect::<Vec<_>>(),
            ["grok-primary"]
        );
        assert!(step(
            &mut restored,
            UiEvent::SendAgentTask {
                idempotency_key: KEY.into()
            },
            "blocked"
        )
        .is_empty());
        step(
            &mut restored,
            UiEvent::SelectAgentProfile {
                value: "grok-primary".into(),
            },
            "explicit-reselection",
        );
        assert_eq!(restored.profile, "grok-primary");
        assert!(restored.can_submit());
    }
}
