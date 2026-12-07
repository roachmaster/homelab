use super::cards::*;
use super::pipeline_diagram::project_pipeline_diagram;
use super::presentation::group_counter;
use super::state::{Direction, Pane, USAGE_PAGE};
use super::*;
use crate::{protocol::*, view::*};

const TASK: &str = "11111111-1111-4111-8111-111111111111";
const ATTEMPT: &str = "22222222-2222-4222-8222-222222222222";
const KEY: &str = "33333333-3333-4333-8333-333333333333";
const TIME: &str = "2026-11-19T18:00:00Z";

fn ready() -> Agents {
    Agents {
        active: true,
        project: "workspace".into(),
        profile: "agy-primary".into(),
        mode: Some(WorkMode::Plan),
        catalog: Some(WorkCatalog {
            projects: vec![WorkProject {
                delivery: None,
                external_workflow: None,
                workflow_options: Vec::new(),
                alias: "workspace".into(),
                label: "Workspace".into(),
                base_revision: Some("a".repeat(40)),
                workflow: None,
            }],
            profiles: vec![WorkProfile {
                alias: "agy-primary".into(),
                label: "Gemini".into(),
                backend: WorkBackend::Antigravity,
                branch: None,
                transport: None,
                model: "Fixture model".into(),
                modes: vec![WorkMode::Plan, WorkMode::Review],
            }],
            worker_status: WorkWorkerStatus::Ready,
            observed_at: Some(TIME.into()),
            agent_branches: vec![],
            mcp_presence: None,
        }),
        ..Agents::default()
    }
}
fn step(agents: &mut Agents, event: UiEvent, id: &str) -> Vec<UiEffect> {
    let mut effects = vec![];
    agents
        .dispatch(
            event,
            id.into(),
            format!("{id}-usage"),
            true,
            true,
            &mut effects,
        )
        .unwrap();
    effects
}
fn detail(status: WorkStatus) -> WorkTaskDetail {
    WorkTaskDetail {
        task_kind: WorkTaskKind::Feature,
        defect: None,
        filed_defects: vec![],
        retry_event: None,
        delivery: None,
        task_id: TASK.into(),
        correlation_id: "99999999-9999-4999-8999-999999999999".into(),
        project_alias: "workspace".into(),
        base_revision: "a".repeat(40),
        mode: WorkMode::Plan,
        agent_profile: "agy-primary".into(),
        recipe_digest: "b".repeat(64),
        status,
        revision: 4,
        created_at: TIME.into(),
        title: Some("Review the fixture".into()),
        prompt: "Review the fixture".into(),
        acceptance_criteria: "Give a bounded report".into(),
        attempt: Some(WorkAttempt {
            attempt_id: ATTEMPT.into(),
            worker_id: "fixture-worker".into(),
            phase: if status.is_processing() {
                WorkAttemptPhase::Running
            } else {
                WorkAttemptPhase::Stopped
            },
            started_at: TIME.into(),
            finished_at: (!status.is_processing()).then(|| TIME.into()),
            summary: "Fixture progress".into(),
        }),
        result: None,
        reconciliation_receipt_id: None,
        publication: None,
        review_required: None,
        workflow_required: false,
        workflow: None,
        review: None,
        external_result: None,
        correlation_cicd: None,
    }
}
fn draft(agents: &mut Agents) {
    agents.pane = Pane::Compose;
    agents.prompt = "Review the implementation".into();
    agents.criteria = "Explain the findings".into();
}
fn provider() -> ProviderUsage {
    ProviderUsage {
        alias: "agy-primary".into(),
        label: "Gemini".into(),
        provider: WorkBackend::Antigravity,
        model: "Fixture model".into(),
        worker_state: UsageWorkerState::Unknown,
        active_task_id: None,
        snapshot_state: UsageSnapshotState::Unknown,
        observed_at: None,
        source: "fixture".into(),
        version: "1".into(),
        last_error: None,
        refresh_pending: false,
        allowance: UsageAllowance {
            state: UsageAllowanceState::Unsupported,
            reason: Some("Headless quota unavailable".into()),
            ordinary_usage_allowed: None,
            buckets: vec![],
        },
        jobs: UsageJobs {
            scope: UsageJobScope::ForgeProject,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            total_tokens: None,
            known_attempts: 0,
            unknown_attempts: 0,
            elapsed_ms: None,
        },
        account_activity: UsageAccountActivity {
            state: UsageActivityState::Unknown,
            lifetime_tokens: None,
            daily: vec![],
        },
    }
}

fn finished_plan(status: WorkStatus) -> Agents {
    let mut agents = ready();
    agents.catalog.as_mut().unwrap().profiles[0]
        .modes
        .push(WorkMode::Implement);
    let mut task = detail(status);
    task.result = Some(WorkResultManifest {
        attempt_id: ATTEMPT.into(),
        sha256: "c".repeat(64),
        byte_count: 4,
        chunk_count: 1,
    });
    task.reconciliation_receipt_id = Some(KEY.into());
    agents.task = Some(task);
    agents.selected = Some(TASK.into());
    agents.pane = Pane::Reader;
    agents.events_loaded = true;
    agents.history_loaded = true;
    agents.history_task = Some(TASK.into());
    agents.history_correlation = Some("99999999-9999-4999-8999-999999999999".into());
    agents
}
fn plan_event(decision: WorkPlanDecision) -> UiEvent {
    UiEvent::DecideAgentPlan {
        task_id: TASK.into(),
        expected_revision: 4,
        plan_attempt_id: ATTEMPT.into(),
        plan_sha256: "c".repeat(64),
        decision,
        idempotency_key: KEY.into(),
    }
}
fn review_summary(green: bool) -> WorkReviewSummary {
    WorkReviewSummary {
        retry_event: None,
        auto_repair: false,
        stage: if green { "passed" } else { "awaiting_decision" }.into(),
        review_id: Some(KEY.into()),
        feedback_id: None,
        repair_task_id: None,
        parent_task_id: None,
        round: 1,
        max_rounds: 3,
        open_findings: 0,
        verified_findings: 2,
        latest_check_status: Some("passed".into()),
        toolchain: Some("rustc 1.100.0".into()),
        handoff_reason: None,
        source_attempt_id: Some(ATTEMPT.into()),
        candidate_commit: Some("e".repeat(40)),
        workspace_digest: Some("f".repeat(64)),
        gate_manifest_sha256: Some("b".repeat(64)),
        required_hosted_green: green,
        can_accept: green,
        can_repair: true,
        can_retry: false,
        findings: vec![],
        pipeline_stages: vec![],
        pipeline_availability: PipelineAvailability::NoRun,
        pipeline_phase: PipelinePhase::Unknown,
    }
}
fn pipeline_stage(id: &str, label: &str, status: PipelineStageState) -> PipelineStageStatus {
    PipelineStageStatus {
        id: id.into(),
        label: label.into(),
        status,
        finding_id: None,
        finding_summary: None,
        detail: None,
    }
}
fn pipeline_review(
    stages: Vec<PipelineStageStatus>,
    availability: PipelineAvailability,
    phase: PipelinePhase,
) -> WorkReviewSummary {
    let mut review = review_summary(true);
    review.pipeline_stages = stages;
    review.pipeline_availability = availability;
    review.pipeline_phase = phase;
    review
}
fn projected_diagram(review: &WorkReviewSummary) -> FlowDiagramBinding {
    let mut view = ViewModel::default();
    project_pipeline_diagram(&mut view, Some(review));
    assert_eq!(view.flow_diagrams.len(), 1);
    view.flow_diagrams.pop().unwrap()
}

mod decisions;
mod delivery;
mod history;
mod lifecycle;
mod review;
mod scopes;
mod stage_diagram;
mod triage;
mod workflow;

#[test]
fn nonexecutable_provider_setup_diagnostic_is_visible_without_invented_quota() {
    let mut pending = provider();
    pending.worker_state = UsageWorkerState::Offline;
    pending.last_error = Some("setup_required".into());
    pending.allowance.state = UsageAllowanceState::Unsupported;
    pending.allowance.reason = Some("no_allowance".into());
    pending.allowance.buckets.clear();
    let card = provider_card(&pending, false, 0, false, "workspace");
    assert_eq!(card.state, badge("Setup required", BadgeTone::Warning));
    assert_eq!(
        card.quota_state,
        Some(badge("Not reported", BadgeTone::Neutral))
    );
    assert!(card.quotas.is_empty());
}

#[test]
fn submit_rejection_reason_names_what_to_refresh() {
    for (code, reason, status, message) in [
        (
            WorkFailure::ResultMismatch,
            Some(WorkFailureReason::BaseStale),
            409,
            "The project base moved. Refresh the catalog and resubmit on the current base.",
        ),
        (
            WorkFailure::ResultMismatch,
            Some(WorkFailureReason::PolicyStale),
            409,
            "The workflow policy changed. Refresh the catalog and resubmit.",
        ),
        (
            WorkFailure::Denied,
            Some(WorkFailureReason::ProfileDisabled),
            403,
            "This agent profile is disabled for execution.",
        ),
        (
            WorkFailure::Denied,
            None,
            403,
            "This project, profile or mode is not authorized.",
        ),
    ] {
        let mut agents = ready();
        draft(&mut agents);
        step(
            &mut agents,
            UiEvent::SendAgentTask {
                idempotency_key: KEY.into(),
            },
            "send",
        );
        step(
            &mut agents,
            UiEvent::Work(WorkResponse::WorkFailed {
                request_id: "send".into(),
                code,
                reason,
            }),
            "failed",
        );
        assert_eq!(code.status(), status);
        assert_eq!(agents.status, message, "{reason:?}");
        assert!(agents.retry.is_none());
    }
}

#[test]
fn mcp_connections_are_separate_from_execution_readiness_and_clear_on_unavailable() {
    let mut agents = ready();
    agents.catalog.as_mut().unwrap().mcp_presence = Some(McpPresence::Available {
        report: McpPresenceReport {
            version: 1,
            agents: vec![
                McpConnection {
                    agent_id: "dot".into(),
                    label: "Dot <ChatGPT>".into(),
                    state: McpConnectionState::Online,
                    last_seen_at: Some(TIME.into()),
                },
                McpConnection {
                    agent_id: "grok".into(),
                    label: "Grok".into(),
                    state: McpConnectionState::Never,
                    last_seen_at: None,
                },
            ],
        },
    });
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, true);
    let rows = &view
        .tables
        .iter()
        .find(|b| b.id == "agents-mcp-connections")
        .unwrap()
        .rows;
    assert_eq!(rows[0].label, "Dot <ChatGPT>");
    assert_eq!(rows[0].value, "Online");
    assert_eq!(rows[1].value, "Never seen");
    assert_eq!(
        view.badges
            .iter()
            .find(|b| b.id == "agents-worker")
            .unwrap()
            .badge
            .label,
        "Worker ready"
    );
    agents.catalog.as_mut().unwrap().mcp_presence = Some(McpPresence::Unavailable);
    let mut view = ViewModel::default();
    agents.project(&mut view, true, true, true);
    assert!(view
        .tables
        .iter()
        .find(|b| b.id == "agents-mcp-connections")
        .unwrap()
        .rows
        .is_empty());
    assert!(view
        .texts
        .iter()
        .find(|b| b.id == "agents-mcp-status")
        .unwrap()
        .text
        .starts_with("Unavailable"));
    assert_eq!(
        view.badges
            .iter()
            .find(|b| b.id == "agents-worker")
            .unwrap()
            .badge
            .label,
        "Worker ready"
    );
}

#[test]
fn configured_presence_refresh_uses_clock_guards_without_usage_or_selection_effects() {
    let mut agents = ready();
    agents.catalog.as_mut().unwrap().mcp_presence = Some(McpPresence::Unavailable);
    agents.clock_watch = Some("clock".into());
    agents.now_ms = 59_999;
    let effects = step(
        &mut agents,
        UiEvent::TickAgentTime {
            watch: "clock".into(),
        },
        "early",
    );
    assert!(matches!(&effects[..], [UiEffect::AgentsClock { .. }]));
    agents.now_ms = 60_000;
    let effects = step(
        &mut agents,
        UiEvent::TickAgentTime {
            watch: "early".into(),
        },
        "due",
    );
    assert!(matches!(
        &effects[..],
        [
            UiEffect::AgentsClock { .. },
            UiEffect::Work(WorkRequest::WorkCatalog { .. })
        ]
    ));
    agents.now_ms = 120_000;
    let effects = step(
        &mut agents,
        UiEvent::TickAgentTime {
            watch: "due".into(),
        },
        "pending",
    );
    assert!(matches!(&effects[..], [UiEffect::AgentsClock { .. }]));
    let old_project = agents.project.clone();
    let old_profile = agents.profile.clone();
    let effects = step(
        &mut agents,
        UiEvent::Work(WorkResponse::WorkCatalog {
            request_id: "due".into(),
            projects: vec![],
            profiles: vec![],
            worker_status: WorkWorkerStatus::Offline,
            observed_at: None,
            agent_branches: vec![],
            mcp_presence: Some(McpPresence::Available {
                report: McpPresenceReport {
                    version: 1,
                    agents: vec![],
                },
            }),
        }),
        "accepted",
    );
    assert!(effects.is_empty());
    assert_eq!(agents.project, old_project);
    assert_eq!(agents.profile, old_profile);
    assert_eq!(
        agents.catalog.as_ref().unwrap().worker_status,
        WorkWorkerStatus::Ready
    );
    // A later refresh cannot survive closing and overwrite the next active view.
    let effects = step(
        &mut agents,
        UiEvent::TickAgentTime {
            watch: "pending".into(),
        },
        "next",
    );
    assert!(matches!(
        &effects[..],
        [
            UiEffect::AgentsClock { .. },
            UiEffect::Work(WorkRequest::WorkCatalog { .. })
        ]
    ));
    agents.close();
    assert!(agents.pending.is_none());
    assert!(agents.presence_refresh_id.is_none());
    assert!(step(
        &mut agents,
        UiEvent::TickAgentTime {
            watch: "next".into()
        },
        "closed"
    )
    .is_empty());
}

#[test]
fn accepted_defect_links_open_outside_filtered_list_without_retaining_stale_authority() {
    for target in [ATTEMPT, KEY] {
        let mut agents = ready();
        agents.pane = Pane::Reader;
        agents.selected = Some(TASK.into());
        agents.task_kind_filter = Some(WorkTaskKind::Defect);
        let mut current = detail(WorkStatus::Completed);
        current.task_kind = WorkTaskKind::Defect;
        current.defect = Some(WorkDefect {
            summary: "An observed failure".into(),
            location: WorkDefectLocation {
                repo_path: "src/report.rs".into(),
                function: "parse".into(),
                commit: "a".repeat(40),
            },
            observed_behavior: "Failure disappears".into(),
            expected_behavior: "Failure remains visible".into(),
            severity: WorkDefectSeverity::High,
            evidence: "Owned regression".into(),
            discovering_task_id: Some(ATTEMPT.into()),
            discovering_workflow_id: None,
        });
        current.filed_defects = vec![WorkDefectLink {
            task_id: KEY.into(),
            title: "A related defect".into(),
            severity: WorkDefectSeverity::High,
        }];
        agents.task = Some(current);
        let unknown = "44444444-4444-4444-8444-444444444444";
        assert!(step(
            &mut agents,
            UiEvent::OpenAgentTask {
                task_id: unknown.into()
            },
            "unknown"
        )
        .is_empty());
        assert_eq!(agents.selected.as_deref(), Some(TASK));
        let effects = step(
            &mut agents,
            UiEvent::OpenAgentTask {
                task_id: target.into(),
            },
            "linked",
        );
        assert!(effects.iter().any(|effect| matches!(effect,
            UiEffect::Work(WorkRequest::WorkGet { task_id, project_alias, defect_metadata_version: Some(1), .. })
            if task_id == target && project_alias == "workspace")));
        assert_eq!(agents.selected.as_deref(), Some(target));
        assert!(agents.task.is_none());
        let stale = if target == ATTEMPT { KEY } else { ATTEMPT };
        assert!(step(
            &mut agents,
            UiEvent::OpenAgentTask {
                task_id: stale.into()
            },
            "stale-link"
        )
        .is_empty());
        assert_eq!(agents.selected.as_deref(), Some(target));
    }
}
