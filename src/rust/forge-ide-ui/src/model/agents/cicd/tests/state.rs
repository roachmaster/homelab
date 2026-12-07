use super::super::{CicdStageRef, CicdState};
use crate::protocol::*;
use crate::view::ViewModel;

const TASK: &str = "11111111-1111-4111-8111-111111111111";
const CORR: &str = "99999999-9999-4999-8999-999999999999";
const ACTION_BRANCH: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const ACTION_MAIN: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const TIME: &str = "2026-11-24T12:00:00Z";

fn sample_branch() -> AgentBranchState {
    AgentBranchState {
        project_alias: "homelab".into(),
        agent_profile: "agy-primary".into(),
        branch_name: "forge/agent/agy-primary".into(),
        branch_scope: "branch/forge-agent-agy-primary-0123456789abcdef".into(),
        head_commit_sha: Some("1".repeat(40)),
        fetched_main_sha: Some("2".repeat(40)),
        fetched_main_at: Some(TIME.into()),
        sync_status: AgentBranchSyncStatus::SyncedWithMain,
        conflict_paths: vec![],
        cache_status: AgentBranchCacheStatus::HitBranch,
        cache_updated_at: Some(TIME.into()),
        last_task_id: Some(TASK.into()),
        last_correlation_id: Some(CORR.into()),
        reservation_status: AgentBranchReservationStatus::Active,
        active_scope_kind: Some(AgentBranchScopeKind::NativeWorkflow),
        active_scope_id: Some("33333333-3333-4333-8333-333333333333".into()),
        active_root_task_id: Some(TASK.into()),
        active_task_id: Some(TASK.into()),
        active_pr_url: Some("https://github.com/roachmaster/homelab/pull/101".into()),
        reservation_epoch: 1,
        reservation_blocker: None,
    }
}

fn sample_task_with_cicd() -> WorkTaskDetail {
    WorkTaskDetail {
        task_kind: WorkTaskKind::Feature,
        defect: None,
        filed_defects: vec![],
        retry_event: None,
        delivery: None,
        task_id: TASK.into(),
        correlation_id: CORR.into(),
        project_alias: "homelab".into(),
        base_revision: "a".repeat(40),
        mode: WorkMode::Implement,
        agent_profile: "agy-primary".into(),
        recipe_digest: "b".repeat(64),
        status: WorkStatus::AwaitingReview,
        revision: 4,
        created_at: TIME.into(),
        title: Some("CI/CD correlation task".into()),
        prompt: "Update portal".into(),
        acceptance_criteria: "Show stages".into(),
        attempt: None,
        result: None,
        reconciliation_receipt_id: None,
        publication: None,
        review_required: Some(true),
        workflow_required: false,
        workflow: None,
        review: None,
        external_result: None,
        correlation_cicd: Some(WorkCorrelationCicd {
            correlation_id: CORR.into(),
            branch_state: Some(sample_branch()),
            waiting_on_branch_owner: false,
            runs: vec![
                WorkCicdRun {
                    run_id: ACTION_BRANCH.into(),
                    action_id: Some(ACTION_BRANCH.into()),
                    job_name: "forge-native-verify".into(),
                    build_number: Some(42),
                    pipeline_scope: WorkCicdScope::Branch,
                    commit_sha: Some("1".repeat(40)),
                    branch_name: Some("forge/agent/agy-primary".into()),
                    branch_scope: Some("branch/forge-agent-agy-primary-0123456789abcdef".into()),
                    phase: PipelinePhase::Complete,
                    availability: PipelineAvailability::Available,
                    status: PipelineStageState::Failed,
                    started_at: Some(TIME.into()),
                    completed_at: Some(TIME.into()),
                    stages: vec![
                        WorkCicdStage {
                            stage_id: "compile".into(),
                            label: "Compile".into(),
                            status: PipelineStageState::Passed,
                            returncode: Some(0),
                            duration_ms: Some(1200),
                            tests_passed: None,
                            tests_failed: None,
                            tests_skipped: None,
                            error_count: 0,
                            error_excerpt: None,
                            test_framework: None,
                            test_cases: vec![],
                            has_console_log: true,
                            log_byte_count: 512,
                            sub_phases: vec![],
                        },
                        WorkCicdStage {
                            stage_id: "unit-tests".into(),
                            label: "Unit & In-Memory Tests".into(),
                            status: PipelineStageState::Failed,
                            returncode: Some(101),
                            duration_ms: Some(4300),
                            tests_passed: Some(964),
                            tests_failed: Some(1),
                            tests_skipped: Some(0),
                            error_count: 1,
                            error_excerpt: Some(
                                "error[E0308]: mismatched types <script>alert(1)</script>".into(),
                            ),
                            test_framework: Some("cargo-test".into()),
                            test_cases: vec![WorkCicdTestCase {
                                name: "tests::bad_case".into(),
                                status: "failed".into(),
                            }],
                            has_console_log: true,
                            log_byte_count: 4096,
                            sub_phases: vec![WorkCicdSubPhase {
                                phase_id: "all-features-unit-tests".into(),
                                phase_kind: "tests".into(),
                                label: "all-features-unit-tests".into(),
                                status: PipelineStageState::Failed,
                                returncode: Some(101),
                                duration_ms: Some(4300),
                                tests_passed: Some(964),
                                tests_failed: Some(1),
                                tests_skipped: Some(0),
                            }],
                        },
                    ],
                },
                WorkCicdRun {
                    run_id: ACTION_MAIN.into(),
                    action_id: Some(ACTION_MAIN.into()),
                    job_name: "forge-main-post-merge".into(),
                    build_number: Some(43),
                    pipeline_scope: WorkCicdScope::Main,
                    commit_sha: Some("2".repeat(40)),
                    branch_name: Some("main".into()),
                    branch_scope: Some("main".into()),
                    phase: PipelinePhase::Complete,
                    availability: PipelineAvailability::Available,
                    status: PipelineStageState::Passed,
                    started_at: Some(TIME.into()),
                    completed_at: Some(TIME.into()),
                    stages: vec![WorkCicdStage {
                        stage_id: "real-browser".into(),
                        label: "Real Browser (28 groups)".into(),
                        status: PipelineStageState::Passed,
                        returncode: Some(0),
                        duration_ms: Some(32000),
                        tests_passed: Some(28),
                        tests_failed: Some(0),
                        tests_skipped: Some(0),
                        error_count: 0,
                        error_excerpt: None,
                        test_framework: Some("ui-qa".into()),
                        test_cases: vec![],
                        has_console_log: true,
                        log_byte_count: 8192,
                        sub_phases: vec![],
                    }],
                },
            ],
        }),
    }
}

#[test]
fn protocol_bounds_validate_branch_and_stage_log_contracts() {
    let task = sample_task_with_cicd();
    assert!(task.is_valid());

    let mut bad_branch = sample_branch();
    bad_branch.branch_name = "main".into();
    assert!(!bad_branch.is_valid());

    let mut bad_idle = sample_branch();
    bad_idle.reservation_status = AgentBranchReservationStatus::Idle;
    assert!(!bad_idle.is_valid());

    let req = WorkRequest::WorkCicdStageLog {
        request_id: "req-1".into(),
        project_alias: "homelab".into(),
        task_id: TASK.into(),
        correlation_id: CORR.into(),
        action_id: ACTION_BRANCH.into(),
        stage_id: "unit-tests".into(),
        view: WorkCicdStageView::Console,
        cursor: None,
        limit_bytes: 4096,
    };
    assert!(req.is_valid());
    assert_eq!(req.destination(), "ide.work.cicd.stage_log");

    let oversized = WorkRequest::WorkCicdStageLog {
        request_id: "req-1".into(),
        project_alias: "homelab".into(),
        task_id: TASK.into(),
        correlation_id: CORR.into(),
        action_id: ACTION_BRANCH.into(),
        stage_id: "unit-tests".into(),
        view: WorkCicdStageView::Console,
        cursor: None,
        limit_bytes: 65_536,
    };
    assert!(!oversized.is_valid());

    let digest = "a".repeat(64);
    let reply = WorkResponse::WorkCicdStageLogPage {
        request_id: "req-1".into(),
        project_alias: "homelab".into(),
        task_id: TASK.into(),
        correlation_id: CORR.into(),
        action_id: ACTION_BRANCH.into(),
        stage_id: "unit-tests".into(),
        view: WorkCicdStageView::Console,
        content: "console line 1".into(),
        truncated: true,
        total_bytes: 100,
        byte_offset: 0,
        next_cursor: Some(format!("{digest}.14")),
        prev_cursor: None,
        tests_passed: Some(964),
        tests_failed: Some(1),
        tests_skipped: Some(0),
        test_cases: vec![],
        error_excerpt: None,
    };
    assert!(reply.valid_for(&req, 200));
    assert!(!reply.valid_for(&req, 202));
}

#[test]
fn stage_dot_selection_log_paging_and_stale_reply_rejection() {
    let task = sample_task_with_cicd();
    let mut state = CicdState::default();
    state.sync_task(&task);
    // Latest run (Main CI #43) auto-selected by default.
    assert_eq!(state.selected_run_id.as_deref(), Some(ACTION_MAIN));
    assert_eq!(state.selected_stage_id.as_deref(), Some("real-browser"));

    // Switch to Branch CI #42 -> auto-selects failed 'unit-tests' stage.
    let mut effects = vec![];
    state.select_run(&task, CORR, ACTION_BRANCH, "r1".into(), &mut effects);
    assert_eq!(state.selected_stage_id.as_deref(), Some("unit-tests"));
    assert_eq!(state.selected_view, WorkCicdStageView::Errors);

    // Switch to Console view -> emits WorkCicdStageLog effect.
    state.select_view(
        &task,
        CicdStageRef {
            correlation_id: CORR,
            run_id: ACTION_BRANCH,
            stage_id: "unit-tests",
        },
        WorkCicdStageView::Console,
        "r2".into(),
        &mut effects,
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        UiEffect::Work(WorkRequest::WorkCicdStageLog { request_id, view: WorkCicdStageView::Console, .. }) if request_id == "r2"
    )));

    // Switch stage BEFORE r2 arrives -> r2 reply must be rejected as stale!
    state.select_stage(
        &task,
        CORR,
        ACTION_BRANCH,
        "compile",
        "r3".into(),
        &mut effects,
    );
    let stale = WorkResponse::WorkCicdStageLogPage {
        request_id: "r2".into(),
        project_alias: "homelab".into(),
        task_id: TASK.into(),
        correlation_id: CORR.into(),
        action_id: ACTION_BRANCH.into(),
        stage_id: "unit-tests".into(),
        view: WorkCicdStageView::Console,
        content: "STALE OUTPUT".into(),
        truncated: false,
        total_bytes: 12,
        byte_offset: 0,
        next_cursor: None,
        prev_cursor: None,
        tests_passed: None,
        tests_failed: None,
        tests_skipped: None,
        test_cases: vec![],
        error_excerpt: None,
    };
    state.complete(stale, Some(&task));
    assert!(state.log_page.is_none());

    // Project reader -> interactive FlowStageNode dots with metrics & actions.
    let mut view = ViewModel::default();
    state.project_reader(&mut view, true, true, Some(&task), 1_764_000_000_000);
    let diagram = view
        .flow_diagrams
        .iter()
        .find(|d| d.id == "agents-cicd-stages-diagram")
        .expect("cicd diagram");
    assert_eq!(diagram.nodes.len(), 2);
    assert!(diagram.nodes[0].selected);
    assert!(diagram.nodes[0].action.is_some());
    assert_eq!(
        diagram.nodes[1].metrics_label.as_deref(),
        Some("1 failed · 964 passed")
    );
}
