//! Stateful offline dispatch suite driving `WorkApiService::dispatch` across
//! all `WorkDestination` routes over [`MemoryWorkPorts`].

use super::*;
use crate::boot::memory::MemoryWorkPorts;
use crate::catalog::WorkCatalog;
use crate::decision_requests::HandoffRequest;
use crate::port_decision::WorkDecisionPort;
use crate::work_config::{parse_work_config, WorkApiConfig};
use crate::work_error::WorkError;
use crate::work_types::{ResultChunk, StageLogView};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

struct StubCatalogPort;

impl WorkCatalogPort for StubCatalogPort {
    fn catalog(&self, _config: &WorkApiConfig) -> Result<Value, WorkError> {
        Ok(json!({"projects": ["homelab"], "profiles": ["codex-author"]}))
    }
}

struct StubExternalControl {
    cancel_hit: bool,
    forbid: bool,
}

impl ExternalControlPort for StubExternalControl {
    fn forbid_manual_control(&self, _project_alias: &str, _task_id: Uuid) -> Result<(), WorkError> {
        if self.forbid {
            return Err(WorkError::rejected(403, "denied"));
        }
        Ok(())
    }

    fn cancel(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        _idempotency_key: &str,
        _actor: &crate::work_actors::Actor,
    ) -> Result<Option<Value>, WorkError> {
        if !self.cancel_hit {
            return Ok(None);
        }
        Ok(Some(json!({
            "project_alias": project_alias,
            "task_id": task_id.to_string(),
            "revision": expected_revision + 1,
            "status": "cancel_requested",
            "replayed": false,
        })))
    }
}

struct StubNativeControl {
    intercept_resume: bool,
    intercept_review: bool,
}

impl NativeControlPort for StubNativeControl {
    fn resume(&self, command: &WorkResume) -> Result<Option<Value>, WorkError> {
        if !self.intercept_resume {
            return Ok(None);
        }
        Ok(Some(json!({
            "project_alias": command.project_alias,
            "task_id": command.task_id.to_string(),
            "base_revision": command.expected_revision,
            "revision": command.expected_revision + 1,
            "status": "queued",
            "recipe_digest": "b".repeat(64),
            "replayed": false,
        })))
    }

    fn review_decide(&self, command: &WorkReviewDecide) -> Result<Option<Value>, WorkError> {
        if !self.intercept_review {
            return Ok(None);
        }
        Ok(Some(json!({
            "project_alias": command.project_alias,
            "task_id": command.task_id.to_string(),
            "base_revision": command.expected_revision,
            "revision": command.expected_revision + 1,
            "status": "queued",
            "replayed": false,
            "review_id": command.review_id.to_string(),
        })))
    }
}

fn build_service(
    ports: Arc<MemoryWorkPorts>,
    external: Option<Arc<dyn ExternalControlPort + Send + Sync>>,
    native_control: Option<Arc<dyn NativeControlPort + Send + Sync>>,
) -> WorkApiService {
    let config = parse_work_config(&json!({
        "owner": "forge-owner",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
            },
        },
    }))
    .expect("valid work config");
    WorkApiService::new(
        config,
        ports.clone(),
        ports.clone(),
        ports,
        Arc::new(StubCatalogPort),
        WorkCatalog::new(vec![]),
        external,
        native_control,
        Arc::new(NoPolicyIdentity),
    )
    .expect("service")
}

fn call_route(
    svc: &WorkApiService,
    dest: WorkDestination,
    body: Value,
    delivery_version: Option<i64>,
) -> Result<(u16, Value), WorkError> {
    let cmd = decode(dest, "req-1", &body)
        .unwrap_or_else(|e| panic!("decode {dest:?} failed ({e:?}): {body}"));
    svc.dispatch(dest, "req-1", cmd, delivery_version)
}

#[test]
fn stateful_work_lifecycle_read_and_control_routes_work_offline() {
    let ports = Arc::new(MemoryWorkPorts::new());
    let svc = build_service(ports.clone(), None, None);

    // Catalog & catalog workflow options
    let (status, cat) = svc
        .dispatch(
            WorkDestination::Catalog,
            "req-1",
            WorkCommand::Catalog,
            None,
        )
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(cat["event"]["kind"], "work_catalog");

    let (status, cat_opts) = svc
        .dispatch(
            WorkDestination::Catalog,
            "req-1",
            WorkCommand::CatalogWithWorkflowOptions,
            None,
        )
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(cat_opts["event"]["kind"], "work_catalog");

    // Submit -> Get -> List -> Events
    let submit_body = json!({
        "kind": "work_submit",
        "request_id": "req-1",
        "project_alias": "homelab",
        "base_revision": "a".repeat(40),
        "mode": "plan",
        "agent_profile": "codex-author",
        "prompt": "implement mock doubles",
        "acceptance_criteria": "all tests green",
        "idempotency_key": "sub-1",
    });
    let (st, sub) = call_route(&svc, WorkDestination::Submit, submit_body.clone(), None).unwrap();
    assert_eq!(st, 202);
    let task_id = Uuid::parse_str(sub["event"]["task_id"].as_str().unwrap()).unwrap();
    assert_eq!(sub["event"]["revision"], 1);

    // Replay same submit hits submit_replay path
    let (st, replayed) = call_route(&svc, WorkDestination::Submit, submit_body, None).unwrap();
    assert_eq!(st, 202);
    assert_eq!(replayed["event"]["task_id"], task_id.to_string());

    let (st, got) = call_route(
        &svc,
        WorkDestination::Get,
        json!({"kind": "work_get", "request_id": "req-1", "project_alias": "homelab", "task_id": task_id.to_string()}),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(got["event"]["kind"], "work_opened");
    let corr_id =
        Uuid::parse_str(got["event"]["task"]["correlation_id"].as_str().unwrap()).unwrap();

    let (st, listed) = call_route(
        &svc,
        WorkDestination::List,
        json!({"kind": "work_list", "request_id": "req-1", "project_alias": "homelab"}),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(listed["event"]["tasks"].as_array().unwrap().len(), 1);
    assert!(listed["event"].get("scope_counts").is_some());

    let (st, evs) = call_route(
        &svc,
        WorkDestination::Events,
        json!({"kind": "work_events", "request_id": "req-1", "project_alias": "homelab", "task_id": task_id.to_string(), "after_sequence": 0, "limit": 20}),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(evs["event"]["events"].as_array().unwrap().len(), 1);

    // Seed ResultChunk & StageLogView and read them
    let attempt_id = Uuid::new_v4();
    let action_id = Uuid::new_v4();
    ports.seed_result(
        "homelab",
        task_id,
        attempt_id,
        ResultChunk {
            result_digest: "c".repeat(64),
            content: "done output".into(),
            offset_bytes: 0,
            total_bytes: 11,
            next_cursor: None,
        },
    );
    let (st, res) = call_route(
        &svc,
        WorkDestination::Result,
        json!({"kind": "work_result", "request_id": "req-1", "project_alias": "homelab", "task_id": task_id.to_string(), "attempt_id": attempt_id.to_string()}),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(res["event"]["content"], "done output");
    assert_eq!(res["event"]["complete"], true);

    ports.seed_stage_log(StageLogView {
        project_alias: "homelab".into(),
        task_id,
        correlation_id: corr_id,
        action_id,
        stage_id: "check_0".into(),
        view: "console".into(),
        content: "all ok".into(),
        truncated: false,
        total_bytes: 6,
        byte_offset: 0,
        next_cursor: None,
        prev_cursor: None,
        tests_passed: Some(5),
        tests_failed: Some(0),
        tests_skipped: Some(0),
        test_cases: vec![],
        error_excerpt: None,
    });
    let (st, log_view) = call_route(
        &svc,
        WorkDestination::CicdStageLog,
        json!({
            "kind": "work_cicd_stage_log",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "correlation_id": corr_id.to_string(),
            "action_id": action_id.to_string(),
            "stage_id": "check_0",
            "view": "console",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(log_view["event"]["content"], "all ok");

    // PlanDecide (resume) -> rev 2
    let plan_attempt = Uuid::new_v4();
    let plan_body = json!({
        "kind": "work_plan_decide",
        "request_id": "req-1",
        "project_alias": "homelab",
        "task_id": task_id.to_string(),
        "expected_revision": 1,
        "plan_attempt_id": plan_attempt.to_string(),
        "plan_sha256": "d".repeat(64),
        "decision": "resume",
        "agent_profile": "codex-author",
        "note": "approved",
        "idempotency_key": "plan-1",
    });
    let (st, plan_out) =
        call_route(&svc, WorkDestination::PlanDecide, plan_body.clone(), None).unwrap();
    assert_eq!(st, 202);
    assert_eq!(plan_out["event"]["revision"], 2);
    // Replay control
    let (st, plan_replay) = call_route(&svc, WorkDestination::PlanDecide, plan_body, None).unwrap();
    assert_eq!(st, 202);
    assert_eq!(plan_replay["event"]["revision"], 2);

    // ReviewDecide (repair) -> rev 3
    let review_id = Uuid::new_v4();
    let (st, rev_out) = call_route(
        &svc,
        WorkDestination::ReviewDecide,
        json!({
            "kind": "work_review_decide",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 2,
            "review_id": review_id.to_string(),
            "decision": "repair",
            "agent_profile": "codex-author",
            "note": "fix lint",
            "idempotency_key": "rev-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 202);
    assert_eq!(rev_out["event"]["revision"], 3);

    // Repair -> rev 4
    let (st, rep_out) = call_route(
        &svc,
        WorkDestination::Repair,
        json!({
            "kind": "work_repair",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 3,
            "candidate_commit": "e".repeat(40),
            "agent_profile": "codex-author",
            "note": "retry repair",
            "findings": [],
            "idempotency_key": "repair-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 202);
    assert_eq!(rep_out["event"]["revision"], 4);

    // Resume -> rev 5
    let rec_id = Uuid::new_v4();
    let (st, res_out) = call_route(
        &svc,
        WorkDestination::Resume,
        json!({
            "kind": "work_resume",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 4,
            "agent_profile": "codex-author",
            "reconciliation_receipt_id": rec_id.to_string(),
            "note": "resume",
            "idempotency_key": "resume-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 202);
    assert_eq!(res_out["event"]["revision"], 5);

    // PublicationRetry -> rev 6
    let pub_id = Uuid::new_v4();
    let (st, pub_out) = call_route(
        &svc,
        WorkDestination::PublicationRetry,
        json!({
            "kind": "work_publication_retry",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 5,
            "publication_id": pub_id.to_string(),
            "candidate_commit": "f".repeat(40),
            "note": "retry pub",
            "idempotency_key": "pub-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 202);
    assert_eq!(pub_out["event"]["revision"], 6);

    // Accept -> rev 7, Cancel -> rev 8
    let (st, acc_out) = call_route(
        &svc,
        WorkDestination::Accept,
        json!({
            "kind": "work_accept",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 6,
            "review_note": "lgtm",
            "idempotency_key": "acc-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(acc_out["event"]["revision"], 7);

    let (st, can_out) = call_route(
        &svc,
        WorkDestination::Cancel,
        json!({
            "kind": "work_cancel",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 7,
            "idempotency_key": "can-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(can_out["event"]["revision"], 8);

    // Direct handoff_author check on MemoryWorkPorts
    let handoff = ports
        .handoff_author(
            &HandoffRequest {
                command: json!({"ok": true}),
                target_profile: "codex-author".into(),
                recipe_digest: "b".repeat(64),
                workspace_digest: "c".repeat(64),
            },
            &crate::decision_requests::HandoffAuthority::new("forge-coordinator"),
        )
        .unwrap();
    assert_eq!(handoff.task.agent_profile, "codex-author");
}

#[test]
fn external_and_native_control_hooks_and_guards_behave_offline() {
    let ports = Arc::new(MemoryWorkPorts::new());
    let task_id = Uuid::new_v4();

    // External cancel interception
    let ext_hit = build_service(
        ports.clone(),
        Some(Arc::new(StubExternalControl {
            cancel_hit: true,
            forbid: false,
        })),
        None,
    );
    let (st, out) = call_route(
        &ext_hit,
        WorkDestination::Cancel,
        json!({
            "kind": "work_cancel",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 1,
            "idempotency_key": "ext-can-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(out["event"]["kind"], "work_cancel_recorded");

    // External forbid_manual_control blocks Accept
    let ext_forbid = build_service(
        ports.clone(),
        Some(Arc::new(StubExternalControl {
            cancel_hit: false,
            forbid: true,
        })),
        None,
    );
    let err = call_route(
        &ext_forbid,
        WorkDestination::Accept,
        json!({
            "kind": "work_accept",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 1,
            "review_note": "ok",
            "idempotency_key": "acc-blocked",
        }),
        None,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::Rejected { status: 403, .. }));

    // NativeControlPort intercepts resume and review_decide cleanly
    let native_svc = build_service(
        ports,
        None,
        Some(Arc::new(StubNativeControl {
            intercept_resume: true,
            intercept_review: true,
        })),
    );
    let (st, res) = call_route(
        &native_svc,
        WorkDestination::Resume,
        json!({
            "kind": "work_resume",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 2,
            "agent_profile": "codex-author",
            "reconciliation_receipt_id": Uuid::new_v4().to_string(),
            "note": "native",
            "idempotency_key": "nat-res-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 202);
    assert_eq!(res["event"]["kind"], "work_resumed");

    let (st, rev) = call_route(
        &native_svc,
        WorkDestination::ReviewDecide,
        json!({
            "kind": "work_review_decide",
            "request_id": "req-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 2,
            "review_id": Uuid::new_v4().to_string(),
            "decision": "approve",
            "agent_profile": "codex-author",
            "note": "native approve",
            "idempotency_key": "nat-rev-1",
        }),
        None,
    )
    .unwrap();
    assert_eq!(st, 202);
    assert_eq!(rev["event"]["kind"], "work_review_decided");
}
