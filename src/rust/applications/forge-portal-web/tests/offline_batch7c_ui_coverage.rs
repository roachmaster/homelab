use forge_portal_web::protocol::{
    Catalog, DeclarationKind, DeclarationView, EditWriteOutcome, EntryKind, EntryView, FailureKind,
    Implementation, Input, NativeName, NodeChoice, Outcome, PipelineStageState, Position,
    ProjectChoice, ReportView, ResultEvent, SourceDocument, SourceOutcome, SourceResultEvent,
    SourceSpan, UiEffect, UiEvent, UsageResponse, WorkCicdStageView, WorkMode, WorkPlanDecision,
    WorkResponse, WorkReviewDecision, WorkStatus,
};
use forge_portal_web::view::FilterAction;
use forge_portal_web::{
    render_markdown, render_markdown_file, validate_catalog, validate_report, Output, UiModel,
};
use serde_json::json;

const DIGEST_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DIGEST_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TASK_ID_1: &str = "11111111-1111-4111-8111-111111111111";
const CORR_ID_1: &str = "22222222-2222-4222-8222-222222222222";
const REVIEW_ID_1: &str = "33333333-3333-4333-8333-333333333333";
const PUB_ID_1: &str = "44444444-4444-4444-8444-444444444444";
const PLAN_ATTEMPT_1: &str = "55555555-5555-4555-8555-555555555555";
const ATTEMPT_1: &str = "66666666-6666-4666-8666-666666666666";
const FINDING_1: &str = "77777777-7777-4777-8777-777777777777";
const ACTION_1: &str = "88888888-8888-4888-8888-888888888888";
const ACTION_2: &str = "99999999-9999-4999-8999-999999999999";
const COMMIT_1: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REV_1: &str = "dddddddddddddddddddddddddddddddddddddddd";

fn dispatch(model: &mut UiModel, now_ms: u64, event: UiEvent) -> Output {
    model
        .dispatch(Input { now_ms, event })
        .expect("valid ui dispatch")
}

fn paired_catalog() -> Catalog {
    let cat = Catalog {
        protocol_version: 1,
        session_epoch: "ep-1".into(),
        timeout_ms: 5000,
        nodes: vec![NodeChoice {
            write_projects: vec!["homelab".into()],
            key: "node-a".into(),
            label: "Mission Control".into(),
            node: "mc".into(),
            incarnation: "inc-1".into(),
            projects: vec![ProjectChoice {
                alias: "homelab".into(),
                label: "Homelab".into(),
            }],
        }],
        chat_history: false,
        async_chat: false,
        mail_enabled: false,
        mail_archive_enabled: false,
        work_enabled: true,
        usage_enabled: true,
        recent_write: None,
    };
    validate_catalog(&cat).unwrap();
    cat
}

fn request_id(effect: &UiEffect) -> String {
    match effect {
        UiEffect::Work(req) => req.request_id().to_owned(),
        UiEffect::Usage(req) => serde_json::to_value(req)
            .ok()
            .and_then(|v| {
                v.get("request_id")
                    .and_then(|s| s.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_default(),
        UiEffect::EditWrite { request } => request.request_id.clone(),
        UiEffect::Inspect { request } => request.token.request_id.clone(),
        UiEffect::Source { request } => request.token.request_id.clone(),
        _ => String::new(),
    }
}

fn catalog_reply(req_id: &str) -> WorkResponse {
    serde_json::from_value(json!({
        "kind": "work_catalog",
        "request_id": req_id,
        "projects": [{
            "alias": "homelab",
            "label": "Homelab",
            "base_revision": REV_1
        }],
        "profiles": [{
            "alias": "codex",
            "label": "Codex",
            "backend": "codex",
            "model": "gpt-5",
            "modes": ["plan", "review", "implement"]
        }],
        "worker_status": "ready",
        "observed_at": "2026-12-01T10:00:00Z",
        "agent_branches": [{
            "project_alias": "homelab",
            "agent_profile": "codex",
            "branch_name": "feature/codex",
            "branch_scope": "main",
            "head_commit_sha": COMMIT_1,
            "fetched_main_sha": REV_1,
            "fetched_main_at": "2026-12-01T10:00:00Z",
            "sync_status": "conflict",
            "conflict_paths": ["src/lib.rs"],
            "cache_status": "hit_branch",
            "cache_updated_at": "2026-12-01T10:00:00Z",
            "last_task_id": TASK_ID_1,
            "last_correlation_id": CORR_ID_1,
            "reservation_status": "active",
            "active_scope_kind": "standalone_task",
            "active_scope_id": TASK_ID_1,
            "active_root_task_id": TASK_ID_1,
            "active_task_id": TASK_ID_1,
            "reservation_epoch": 1
        }]
    }))
    .unwrap()
}

fn opened_task_reply(req_id: &str) -> WorkResponse {
    let review = json!({
        "auto_repair": true,
        "stage": "awaiting_decision",
        "review_id": REVIEW_ID_1,
        "round": 1,
        "max_rounds": 5,
        "open_findings": 1,
        "verified_findings": 0,
        "latest_check_status": "passed",
        "source_attempt_id": ATTEMPT_1,
        "candidate_commit": COMMIT_1,
        "workspace_digest": DIGEST_B,
        "gate_manifest_sha256": DIGEST_A,
        "required_hosted_green": true,
        "can_accept": true,
        "can_repair": true,
        "can_retry": true,
        "findings": [{
            "finding_id": FINDING_1,
            "category": "source",
            "summary": "Add request timeout in src/lib.rs",
            "status": "open"
        }]
    });
    let run1 = json!({
        "run_id": "run-1",
        "action_id": ACTION_1,
        "job_name": "homelab-ci",
        "build_number": 42,
        "pipeline_scope": "branch",
        "phase": "complete",
        "availability": "available",
        "status": "failed",
        "started_at": "2026-12-01T10:00:00Z",
        "completed_at": "2026-12-01T10:01:00Z",
        "stages": [
            {
                "stage_id": "st-fmt",
                "label": "fmt",
                "status": "passed",
                "duration_ms": 1200,
                "has_console_log": false
            },
            {
                "stage_id": "st-test",
                "label": "unit-tests",
                "status": "failed",
                "duration_ms": 8500,
                "tests_passed": 10,
                "tests_failed": 1,
                "tests_skipped": 0,
                "error_count": 2,
                "error_excerpt": "assertion failed",
                "has_console_log": true,
                "test_cases": [{ "name": "test_one", "status": "failed" }]
            }
        ]
    });
    let run2 = json!({
        "run_id": "run-2",
        "action_id": ACTION_2,
        "job_name": "homelab-ci",
        "build_number": 43,
        "pipeline_scope": "main",
        "phase": "complete",
        "availability": "available",
        "status": "passed",
        "stages": [{
            "stage_id": "st-all",
            "label": "all",
            "status": "passed",
            "has_console_log": true
        }]
    });
    let cicd = json!({
        "correlation_id": CORR_ID_1,
        "runs": [run1, run2]
    });
    serde_json::from_value(json!({
        "kind": "work_opened",
        "request_id": req_id,
        "task": {
            "task_id": TASK_ID_1,
            "correlation_id": CORR_ID_1,
            "project_alias": "homelab",
            "base_revision": REV_1,
            "mode": "implement",
            "agent_profile": "codex",
            "recipe_digest": DIGEST_A,
            "status": "awaiting_review",
            "revision": 3,
            "created_at": "2026-12-01T09:50:00Z",
            "prompt": "Fix test harness",
            "acceptance_criteria": "cargo test passes",
            "review": review,
            "correlation_cicd": cicd
        }
    }))
    .unwrap()
}

#[test]
fn agents_cicd_review_plan_and_usage_flows_cover_reducers() {
    let _ = PipelineStageState::Failed;
    let mut model = UiModel::default();
    let out = dispatch(
        &mut model,
        1_000,
        UiEvent::Pair {
            value: "pair-123".into(),
        },
    );
    let pair_req = out
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::Pair { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();
    let paired_out = dispatch(
        &mut model,
        1_100,
        UiEvent::Paired {
            request_id: pair_req,
            catalog: paired_catalog(),
        },
    );
    let mut list_req = None;
    if let Some(req) = paired_out.effects.iter().find_map(|e| match e {
        UiEffect::Work(w) => Some(w.request_id().to_owned()),
        _ => None,
    }) {
        let r = dispatch(&mut model, 1_150, UiEvent::Work(catalog_reply(&req)));
        list_req = r.effects.iter().find_map(|e| match e {
            UiEffect::Work(w) => Some(w.request_id().to_owned()),
            _ => None,
        });
    }
    let out = dispatch(&mut model, 1_200, UiEvent::OpenAgents {});
    for e in &out.effects {
        if let UiEffect::Work(w) = e {
            let req = w.request_id().to_owned();
            if matches!(
                w,
                forge_portal_web::protocol::WorkRequest::WorkCatalog { .. }
            ) {
                let r = dispatch(&mut model, 1_250, UiEvent::Work(catalog_reply(&req)));
                list_req = r.effects.iter().find_map(|e| match e {
                    UiEffect::Work(w) => Some(w.request_id().to_owned()),
                    _ => None,
                });
            } else {
                list_req = Some(req);
            }
        }
    }
    if let Some(list_req) = list_req {
        let listed: WorkResponse = serde_json::from_value(json!({
            "kind": "work_listed",
            "request_id": list_req,
            "project_alias": "homelab",
            "tasks": [{
                "task_id": TASK_ID_1,
                "correlation_id": CORR_ID_1,
                "project_alias": "homelab",
                "base_revision": REV_1,
                "mode": "implement",
                "agent_profile": "codex",
                "recipe_digest": DIGEST_A,
                "status": "running",
                "revision": 3,
                "created_at": "2026-12-01T09:50:00Z",
                "updated_at": "2026-12-01T10:00:00Z"
            }],
            "next_cursor": null,
            "scope_counts": { "active": 1, "attention": 0, "history": 0, "all": 1 }
        }))
        .unwrap();
        let _ = dispatch(&mut model, 1_350, UiEvent::Work(listed));
    }

    let out = dispatch(
        &mut model,
        1_400,
        UiEvent::OpenAgentTask {
            task_id: TASK_ID_1.into(),
        },
    );
    let open_req = out
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::Work(w) => Some(w.request_id().to_owned()),
            _ => None,
        })
        .unwrap();
    let _ = dispatch(
        &mut model,
        1_500,
        UiEvent::Work(opened_task_reply(&open_req)),
    );

    let _ = dispatch(
        &mut model,
        1_600,
        UiEvent::SelectCicdRun {
            task_id: TASK_ID_1.into(),
            correlation_id: CORR_ID_1.into(),
            run_id: "run-2".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        1_700,
        UiEvent::SelectCicdRun {
            task_id: TASK_ID_1.into(),
            correlation_id: CORR_ID_1.into(),
            run_id: "run-1".into(),
        },
    );
    let out = dispatch(
        &mut model,
        1_800,
        UiEvent::SelectCicdStage {
            task_id: TASK_ID_1.into(),
            correlation_id: CORR_ID_1.into(),
            run_id: "run-1".into(),
            stage_id: "st-test".into(),
        },
    );
    if let Some(eff) = out.effects.first() {
        let log_req = request_id(eff);
        let page: WorkResponse = serde_json::from_value(json!({
            "kind": "work_cicd_stage_log_page",
            "request_id": log_req,
            "project_alias": "homelab",
            "task_id": TASK_ID_1,
            "correlation_id": CORR_ID_1,
            "action_id": ACTION_1,
            "stage_id": "st-test",
            "view": "console",
            "content": "line 1\nFAILED test_one\n",
            "truncated": false,
            "total_bytes": 23,
            "byte_offset": 0,
            "next_cursor": "cur-2",
            "tests_passed": 10,
            "tests_failed": 1,
            "tests_skipped": 0,
            "test_cases": [{ "name": "test_one", "status": "failed" }],
            "error_excerpt": "assertion failed"
        }))
        .unwrap();
        let _ = dispatch(&mut model, 1_850, UiEvent::Work(page));
    }

    let out = dispatch(
        &mut model,
        1_900,
        UiEvent::SelectCicdStageView {
            task_id: TASK_ID_1.into(),
            correlation_id: CORR_ID_1.into(),
            run_id: "run-1".into(),
            stage_id: "st-test".into(),
            view: WorkCicdStageView::Tests,
        },
    );
    if let Some(eff) = out.effects.first() {
        let log_req = request_id(eff);
        let _ = dispatch(
            &mut model,
            1_920,
            UiEvent::NetworkFailed {
                request_id: log_req,
                category: FailureKind::Timeout,
            },
        );
    }
    let _ = dispatch(
        &mut model,
        1_950,
        UiEvent::CicdStageLogPage {
            task_id: TASK_ID_1.into(),
            correlation_id: CORR_ID_1.into(),
            run_id: "run-1".into(),
            stage_id: "st-test".into(),
            view: WorkCicdStageView::Errors,
            cursor: Some("cur-1".into()),
        },
    );

    let _ = dispatch(
        &mut model,
        2_000,
        UiEvent::SetAgentFindingVerified {
            value: true,
            task_id: TASK_ID_1.into(),
            expected_revision: 3,
            review_id: REVIEW_ID_1.into(),
            candidate_commit: COMMIT_1.into(),
            finding_id: FINDING_1.into(),
        },
    );
    let _ = dispatch(
        &mut model,
        2_100,
        UiEvent::SetAgentReviewNote {
            value: "Looks good after fix".into(),
        },
    );
    let out = dispatch(
        &mut model,
        2_200,
        UiEvent::DecideAgentReview {
            task_id: TASK_ID_1.into(),
            expected_revision: 3,
            review_id: REVIEW_ID_1.into(),
            candidate_commit: Some(COMMIT_1.into()),
            decision: WorkReviewDecision::Approve,
            idempotency_key: "rev-approve-1".into(),
        },
    );
    if let Some(eff) = out.effects.first() {
        let req = request_id(eff);
        let _ = dispatch(
            &mut model,
            2_250,
            UiEvent::Work(WorkResponse::WorkReviewDecided {
                request_id: req,
                project_alias: "homelab".into(),
                task_id: TASK_ID_1.into(),
                base_revision: 3,
                revision: 4,
                status: WorkStatus::Completed,
                review_id: REVIEW_ID_1.into(),
                repair_task_id: None,
            }),
        );
    }

    let out = dispatch(
        &mut model,
        2_300,
        UiEvent::DecideAgentPlan {
            task_id: TASK_ID_1.into(),
            expected_revision: 4,
            plan_attempt_id: PLAN_ATTEMPT_1.into(),
            plan_sha256: DIGEST_A.into(),
            decision: WorkPlanDecision::Resume,
            idempotency_key: "plan-1".into(),
        },
    );
    if let Some(eff) = out.effects.first() {
        let req = request_id(eff);
        let _ = dispatch(
            &mut model,
            2_350,
            UiEvent::Work(WorkResponse::WorkPlanDecided {
                request_id: req,
                project_alias: "homelab".into(),
                task_id: TASK_ID_1.into(),
                base_revision: 4,
                revision: 5,
                status: WorkStatus::Queued,
                mode: WorkMode::Implement,
            }),
        );
    }

    let _ = dispatch(
        &mut model,
        2_400,
        UiEvent::RepairAgentTask {
            task_id: TASK_ID_1.into(),
            expected_revision: 5,
            candidate_commit: COMMIT_1.into(),
            idempotency_key: "rep-1".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        2_500,
        UiEvent::RetryAgentPublication {
            task_id: TASK_ID_1.into(),
            expected_revision: 5,
            publication_id: PUB_ID_1.into(),
            candidate_commit: COMMIT_1.into(),
            idempotency_key: "pub-1".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        3_000,
        UiEvent::TickAgentTime { watch: "w1".into() },
    );
    let _ = dispatch(
        &mut model,
        3_100,
        UiEvent::PollAgents { watch: "w1".into() },
    );
    let _ = dispatch(&mut model, 3_200, UiEvent::AgentsNewTask {});
    let _ = dispatch(
        &mut model,
        3_300,
        UiEvent::SelectAgentProject {
            value: "homelab".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        3_400,
        UiEvent::SelectAgentProfile {
            value: "codex".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        3_500,
        UiEvent::SelectAgentMode {
            value: "implement".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        3_600,
        UiEvent::SetAgentPrompt {
            value: "Implement feature X".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        3_700,
        UiEvent::SetAgentCriteria {
            value: "Tests pass".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        3_800,
        UiEvent::SetAgentAutoRepair {
            value: true,
            task_id: None,
            expected_revision: None,
        },
    );
    let _ = dispatch(
        &mut model,
        3_900,
        UiEvent::SendAgentTask {
            idempotency_key: "sub-1".into(),
        },
    );

    let out = dispatch(&mut model, 4_000, UiEvent::RefreshAgentUsage {});
    if let Some(eff) = out.effects.first() {
        let req = request_id(eff);
        if let Ok(usage_resp) = serde_json::from_value::<UsageResponse>(json!({
            "kind": "usage_snapshot",
            "request_id": req,
            "observed_at": "2026-12-01T10:10:00Z",
            "entries": []
        })) {
            let _ = dispatch(&mut model, 4_050, UiEvent::Usage(usage_resp));
        }
    }
    let _ = dispatch(&mut model, 4_100, UiEvent::NextAgentUsage {});
    let _ = dispatch(&mut model, 4_200, UiEvent::PreviousAgentUsage {});
    let _ = dispatch(
        &mut model,
        4_300,
        UiEvent::SelectAgentUsage {
            agent_profile: "codex".into(),
        },
    );

    let _ = render_markdown("# Title\n\n- `code`\n");
    let _ = render_markdown_file("# Doc\n\n```rust\nfn main() {}\n```\n");
}

#[test]
fn workbench_inspection_and_editor_write_lifecycle_covers_edit_model() {
    let mut model = UiModel::default();
    let out = dispatch(&mut model, 100, UiEvent::Pair { value: "p".into() });
    let pair_req = out
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::Pair { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();
    let _ = dispatch(
        &mut model,
        110,
        UiEvent::Paired {
            request_id: pair_req,
            catalog: paired_catalog(),
        },
    );
    let _ = dispatch(&mut model, 120, UiEvent::OpenWorkbench {});
    let _ = dispatch(
        &mut model,
        130,
        UiEvent::SelectNode {
            value: "node-a".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        140,
        UiEvent::SelectProject {
            value: "homelab".into(),
        },
    );
    let out = dispatch(&mut model, 150, UiEvent::Inspect {});
    let inspect_token = match &out.effects[0] {
        UiEffect::Inspect { request } => request.token.clone(),
        other => panic!("expected Inspect, got {other:?}"),
    };

    let report = ReportView {
        format_version: 1,
        complete: true,
        files: 1,
        bytes_read: 12,
        entries: vec![
            EntryView {
                id: 0,
                parent: None,
                name: NativeName::Utf8(".".into()),
                kind: EntryKind::Directory,
                size_bytes: None,
                lines: None,
                content_status: String::new(),
                diagnostics: vec![],
                declarations: vec![],
            },
            EntryView {
                id: 1,
                parent: Some(0),
                name: NativeName::Utf8("lib.rs".into()),
                kind: EntryKind::File,
                size_bytes: Some(12),
                lines: Some(1),
                content_status: "text".into(),
                diagnostics: vec![],
                declarations: vec![DeclarationView {
                    id: 0,
                    parent: None,
                    kind: DeclarationKind::Function,
                    name: "demo".into(),
                    span: SourceSpan {
                        start: Position { line: 1, column: 0 },
                        end: Position {
                            line: 1,
                            column: 12,
                        },
                    },
                    module_inline: None,
                    implementation: Some(Implementation {
                        target: "Demo".into(),
                        trait_path: None,
                        negative: false,
                        is_unsafe: false,
                    }),
                }],
            },
        ],
    };
    validate_report(&report).unwrap();

    let _ = dispatch(
        &mut model,
        160,
        UiEvent::Result {
            result: ResultEvent {
                protocol_version: 1,
                token: inspect_token.clone(),
                node_key: "node-a".into(),
                project: "homelab".into(),
                outcome: Outcome::Report { report },
            },
        },
    );
    let out = dispatch(
        &mut model,
        170,
        UiEvent::SelectEntry {
            report: inspect_token.clone(),
            value: 1,
        },
    );
    let src_token = out
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::Source { request } => Some(request.token.clone()),
            _ => None,
        })
        .unwrap();
    let _ = dispatch(
        &mut model,
        180,
        UiEvent::SourceResult {
            result: SourceResultEvent {
                protocol_version: 1,
                token: src_token,
                report: inspect_token.clone(),
                node_key: "node-a".into(),
                project: "homelab".into(),
                entry: 1,
                outcome: SourceOutcome::Source {
                    document: SourceDocument {
                        text: "fn demo() {}\n".into(),
                        sha256: DIGEST_A.into(),
                    },
                },
            },
        },
    );

    let out = dispatch(
        &mut model,
        190,
        UiEvent::OpenDocument {
            report: inspect_token,
            entry: 1,
        },
    );
    let editor_id = out
        .view
        .inputs
        .iter()
        .find(|i| i.id == "document-text")
        .and_then(|i| i.action.as_ref())
        .map(|a| match a {
            FilterAction::SetDocument { editor_id } => editor_id.clone(),
            _ => panic!("expected SetDocument"),
        })
        .unwrap();

    let _ = dispatch(
        &mut model,
        200,
        UiEvent::SetDocument {
            editor_id: editor_id.clone(),
            value: "fn demo() { let x = 1; }\n".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        205,
        UiEvent::SelectProject {
            value: "homelab".into(),
        },
    );

    let out = dispatch(
        &mut model,
        210,
        UiEvent::SaveDocument {
            editor_id: editor_id.clone(),
        },
    );
    let write_req = out
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::EditWrite { request } => Some(request.clone()),
            _ => None,
        })
        .unwrap();
    let _ = dispatch(&mut model, 215, UiEvent::CheckEditWrite {});
    let _ = dispatch(
        &mut model,
        220,
        UiEvent::EditWriteResult {
            request_id: write_req.request_id.clone(),
            operation: write_req.operation.clone(),
            outcome: EditWriteOutcome::Applied {
                sha256: DIGEST_B.into(),
                undo_until_unix_ms: Some(10_000),
            },
        },
    );

    let out = dispatch(
        &mut model,
        230,
        UiEvent::UndoEdit {
            applied_operation: write_req.operation,
        },
    );
    if let Some(UiEffect::EditWrite { request }) = out.effects.first() {
        let _ = dispatch(
            &mut model,
            240,
            UiEvent::EditWriteResult {
                request_id: request.request_id.clone(),
                operation: request.operation.clone(),
                outcome: EditWriteOutcome::Reverted {
                    sha256: DIGEST_A.into(),
                },
            },
        );
    }

    let _ = dispatch(&mut model, 250, UiEvent::CloseDocument { editor_id });
}
