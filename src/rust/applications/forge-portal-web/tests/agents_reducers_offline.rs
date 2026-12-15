//! Offline integration coverage for `forge-ide-ui` `model/agents` & `dispatch`
//! (`dispatch.rs`, `reducers.rs`, `cicd/mod.rs`, `cicd/format.rs`, `cards.rs`).

use forge_portal_web::protocol::*;
use forge_portal_web::*;
use serde_json::json;

const TASK_A: &str = "11111111-1111-4111-8111-111111111111";
const CORR_A: &str = "22222222-2222-4222-8222-222222222222";
const ACT_A: &str = "33333333-3333-4333-8333-333333333333";

fn catalog() -> Catalog {
    Catalog {
        recent_write: None,
        protocol_version: 1,
        session_epoch: "session-a".into(),
        timeout_ms: 1000,
        chat_history: false,
        async_chat: false,
        mail_enabled: false,
        mail_archive_enabled: false,
        work_enabled: true,
        usage_enabled: true,
        nodes: vec![NodeChoice {
            write_projects: vec![],
            key: "lab".into(),
            label: "Lab".into(),
            node: "node-a".into(),
            incarnation: "boot-a".into(),
            projects: vec![ProjectChoice {
                alias: "homelab".into(),
                label: "Homelab".into(),
            }],
        }],
    }
}

fn dispatch(m: &mut UiModel, e: UiEvent) -> Output {
    m.dispatch(Input {
        now_ms: 10_000,
        event: e,
    })
    .unwrap()
}

fn work_catalog_reply(request_id: &str) -> UiEvent {
    UiEvent::Work(WorkResponse::WorkCatalog {
        request_id: request_id.into(),
        projects: vec![WorkProject {
            delivery: None,
            external_workflow: None,
            workflow_options: Vec::new(),
            alias: "homelab".into(),
            label: "Homelab".into(),
            base_revision: Some("a".repeat(40)),
            workflow: None,
        }],
        profiles: vec![WorkProfile {
            alias: "agy-primary".into(),
            label: "Gemini".into(),
            backend: WorkBackend::Antigravity,
            branch: Some("feature/agy".into()),
            transport: None,
            model: "gemini-3".into(),
            modes: vec![WorkMode::Plan, WorkMode::Implement],
        }],
        worker_status: WorkWorkerStatus::Ready,
        observed_at: Some("2026-12-05T12:00:00Z".into()),
        agent_branches: vec![],
        mcp_presence: Some(McpPresence::Unavailable),
    })
}

#[test]
fn agents_open_catalog_task_creation_cicd_and_usage_reducers_cover_branches() {
    let mut m = UiModel::default();
    let res = dispatch(&mut m, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &res.effects[0] else {
        panic!("expected resume");
    };
    let paired = dispatch(
        &mut m,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog: catalog(),
        },
    );
    let cat_req = paired
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::Work(WorkRequest::WorkCatalog { request_id, .. }) => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();
    let _ = dispatch(&mut m, work_catalog_reply(&cat_req));

    // Legacy Mail/Chat resolve to Agents without emitting Chat/Mail I/O
    let o_mail = dispatch(&mut m, UiEvent::OpenMail {});
    assert!(o_mail
        .effects
        .iter()
        .all(|e| !matches!(e, UiEffect::Work(_))));

    // Compose task draft and test validation/submission flow
    let _ = dispatch(&mut m, UiEvent::AgentsNewTask {});
    let _ = dispatch(
        &mut m,
        UiEvent::SelectAgentProject {
            value: "homelab".into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SelectAgentProfile {
            value: "agy-primary".into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SelectAgentMode {
            value: "implement".into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SetAgentPrompt {
            value: "Run offline check".into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SetAgentCriteria {
            value: "Green".into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SetAgentAutoRepair {
            value: true,
            task_id: None,
            expected_revision: None,
        },
    );
    let sub_out = dispatch(
        &mut m,
        UiEvent::SendAgentTask {
            idempotency_key: "idem-1".into(),
        },
    );
    if let Some(UiEffect::Work(WorkRequest::WorkSubmit { request_id, .. })) =
        sub_out.effects.first()
    {
        let _ = dispatch(
            &mut m,
            UiEvent::Work(WorkResponse::WorkSubmitted {
                request_id: request_id.clone(),
                task_id: TASK_A.into(),
                project_alias: "homelab".into(),
                revision: 1,
                status: WorkStatus::Queued,
                recipe_digest: "b".repeat(64),
            }),
        );
    }

    // Refresh task list & receive WorkListed + WorkOpened with correlation_cicd
    let list_out = dispatch(&mut m, UiEvent::AgentsRefresh {});
    if let Some(UiEffect::Work(WorkRequest::WorkList { request_id, .. })) = list_out.effects.first()
    {
        let summary: WorkTaskSummary = serde_json::from_value(json!({
            "task_id": TASK_A,
            "correlation_id": CORR_A,
            "project_alias": "homelab",
            "base_revision": "a".repeat(40),
            "mode": "implement",
            "agent_profile": "agy-primary",
            "recipe_digest": "b".repeat(64),
            "status": "awaiting_review",
            "revision": 2,
            "created_at": "2026-12-05T11:00:00Z",
            "updated_at": "2026-12-05T12:00:00Z"
        }))
        .unwrap();
        let _ = dispatch(
            &mut m,
            UiEvent::Work(WorkResponse::WorkListed {
                request_id: request_id.clone(),
                project_alias: "homelab".into(),
                tasks: vec![summary],
                next_cursor: None,
                scope_counts: None,
            }),
        );
    }

    let open_out = dispatch(
        &mut m,
        UiEvent::OpenAgentTask {
            task_id: TASK_A.into(),
        },
    );
    if let Some(UiEffect::Work(WorkRequest::WorkGet { request_id, .. })) = open_out.effects.first()
    {
        let cicd_json = json!({
            "correlation_id": CORR_A,
            "availability": "available",
            "active_run_id": ACT_A,
            "runs": [{
                "run_id": ACT_A,
                "scope": "task",
                "branch": "feature/agy",
                "commit_sha": "a".repeat(40),
                "build_number": 9,
                "updated_at": "2026-12-05T12:00:00Z",
                "current_stage_id": "test",
                "stages": [{
                    "stage_id": "test",
                    "label": "Test",
                    "status": "passed",
                    "updated_at": "2026-12-05T12:00:00Z",
                    "summary": "all passed",
                    "error_bytes": 0,
                    "tests_passed": 5,
                    "tests_failed": 0,
                    "tests_skipped": 0
                }]
            }]
        });
        let cicd: WorkCorrelationCicd = serde_json::from_value(cicd_json).unwrap();
        let mut detail: WorkTaskDetail = serde_json::from_value(json!({
            "task_id": TASK_A,
            "correlation_id": CORR_A,
            "project_alias": "homelab",
            "base_revision": "a".repeat(40),
            "mode": "implement",
            "agent_profile": "agy-primary",
            "recipe_digest": "b".repeat(64),
            "status": "awaiting_review",
            "revision": 2,
            "created_at": "2026-12-05T11:00:00Z",
            "updated_at": "2026-12-05T12:00:00Z",
            "prompt": "Run check",
            "acceptance_criteria": "Green",
            "idempotency_key": "idem-1",
            "attempt_count": 1,
            "latest_attempt": {
                "attempt_id": ACT_A,
                "attempt_number": 1,
                "status": "awaiting_review",
                "base_revision": "a".repeat(40),
                "started_at": "2026-12-05T11:05:00Z",
                "finished_at": "2026-12-05T11:10:00Z"
            }
        }))
        .unwrap();
        detail.correlation_cicd = Some(cicd);
        let _ = dispatch(
            &mut m,
            UiEvent::Work(WorkResponse::WorkOpened {
                request_id: request_id.clone(),
                task: Box::new(detail),
            }),
        );
    }

    // Interactive CI/CD selection & stage views
    let _ = dispatch(
        &mut m,
        UiEvent::SelectCicdRun {
            task_id: TASK_A.into(),
            correlation_id: CORR_A.into(),
            run_id: ACT_A.into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SelectCicdStage {
            task_id: TASK_A.into(),
            correlation_id: CORR_A.into(),
            run_id: ACT_A.into(),
            stage_id: "test".into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SelectCicdStageView {
            task_id: TASK_A.into(),
            correlation_id: CORR_A.into(),
            run_id: ACT_A.into(),
            stage_id: "test".into(),
            view: WorkCicdStageView::Tests,
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::SetAgentReviewNote {
            value: "Approved offline".into(),
        },
    );
    let _ = dispatch(
        &mut m,
        UiEvent::AcceptAgentTask {
            idempotency_key: "acc-1".into(),
        },
    );
    let _ = dispatch(&mut m, UiEvent::RefreshAgentUsage {});
    let _ = dispatch(&mut m, UiEvent::AgentsDiscardDraft {});
}
