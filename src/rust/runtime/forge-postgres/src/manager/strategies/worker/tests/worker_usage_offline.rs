//! Offline ScriptedSessionProvider tests for worker_adapter, worker_adapter_reconciler,
//! usage_store_adapter, review_store, dao/{worker, reconciler, branch, gpu_worker,
//! workspace_sync, workspace_jobs, workspace_pod_grants}.

use crate::boot::memory::{FixtureRow, ScriptedReply, ScriptedSessionProvider};
use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::dao::gpu_worker::GpuWorkerApi;
use crate::dao::reconciler::ReconcilerApi;
use crate::dao::worker::{PgTaskClaim, WorkerApi};
use crate::dao::workspace_jobs::{SyncOrders, WorkspaceOrders};
use crate::dao::workspace_pod_grants::PgWriterGrants;
use crate::dao::workspace_sync::PgWorkspaceStore;
use crate::dao::DatabaseSession;
use crate::manager::strategies::worker::review_store::PgReviewStore;
use crate::manager::strategies::worker::usage_store_adapter::{PgUsagePollStore, PgUsageStore};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_usage::collector::UsagePollStore;
use forge_usage::store::{RefreshOutcome, UsageStorePort};
use forge_work::event_delivery::consumer::{ClaimDisposition, ClaimTask};
use forge_work::worker::branch::AgentBranchUpsert;
use forge_work::worker::ports_store::{
    BranchPort, ExecutionContextPort, ReconcilerPort, WorkerStorePort,
};
use forge_work::worker::review_ports::ReviewStorePort;
use forge_work::worker::types::{
    AdvertisedProfile, AdvertisedProject, RecoveryLease, RenewStatus, ResultManifest, StopProof,
};
use forge_work::worker::workspace_sync::{
    Assignment, Conflict, GrantStoreRequest, JobOutcome, Repair, RepairLease, RepairStage,
    RepairStore, SyncAttempt, SyncScope, SyncStoreRequest, Target, WorkspaceLedger,
};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

fn sha64(c: char) -> String {
    std::iter::repeat(c).take(64).collect()
}

fn sha40(c: char) -> String {
    std::iter::repeat(c).take(40).collect()
}

fn factory(sessions: &ScriptedSessionProvider) -> DatabaseSessionFactory {
    DatabaseSessionFactory::with_provider(PgConfig::new("codex"), Arc::new(sessions.clone()))
}

fn session(sessions: &ScriptedSessionProvider) -> DatabaseSession {
    factory(sessions).create().unwrap()
}

fn sample_claim_json(uid: Uuid, aid: Uuid, tok: Uuid, inc: Uuid) -> Value {
    let unit = forge_work::worker::supervisor::unit_name(&aid.to_string()).unwrap();
    json!({
        "task_id": uid.to_string(),
        "project_alias": "homelab",
        "base_revision": sha40('a'),
        "mode": "implement",
        "agent_profile": "codex",
        "prompt": "do work",
        "acceptance_criteria": "tests green",
        "recipe": {"version": 2, "backend": "codex", "model": "gpt", "mode": "implement"},
        "attempt_id": aid.to_string(),
        "attempt_token": tok.to_string(),
        "worker_id": "w1",
        "incarnation": inc.to_string(),
        "lease_expires_at": "2026-12-05T13:00:00Z",
        "deadline_at": "2026-12-05T14:00:00Z",
        "unit_name": unit,
        "task_kind": "feature",
    })
}

fn sample_branch_json(uid: Uuid) -> Value {
    json!({
        "owner_id": "codex",
        "project_alias": "homelab",
        "agent_profile": "codex",
        "branch_name": "feature/codex",
        "branch_scope": "codex",
        "head_commit_sha": sha40('a'),
        "fetched_main_sha": sha40('b'),
        "fetched_main_at": "2026-12-05T12:00:00Z",
        "sync_status": "synced",
        "conflict_paths": [],
        "cache_status": "warm",
        "cache_updated_at": "2026-12-05T12:00:00Z",
        "last_task_id": uid.to_string(),
        "last_correlation_id": uid.to_string(),
        "updated_at": "2026-12-05T12:00:00Z",
        "reservation_status": "idle",
        "active_scope_kind": null,
        "active_scope_id": null,
        "active_root_task_id": null,
        "active_task_id": null,
        "active_review_id": null,
        "active_publication_id": null,
        "active_candidate_commit": null,
        "active_pr_url": null,
        "reservation_epoch": 1,
        "reserved_at": null,
        "released_at": null,
        "release_reason": null,
        "reservation_blocker": null,
    })
}

#[test]
fn worker_store_and_execution_context_ports_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let aid = Uuid::new_v4();
    let tok = Uuid::new_v4();
    let inc = Uuid::new_v4();
    let claim_doc = sample_claim_json(uid, aid, tok, inc);

    sessions.on_sql(
        "forge_coding_worker_api.advertise",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "forge_coding_worker_api.claim(",
        ScriptedReply::json_col(claim_doc.clone()),
    );
    sessions.on_sql(
        "forge_coding_worker_api.claim_dispatch",
        ScriptedReply::json_col(json!({"disposition": "acquired", "lease": claim_doc})),
    );
    sessions.on_sql(
        "forge_kernel.active_workspace_claim_orders",
        ScriptedReply::Rows(Vec::new()),
    );
    sessions.on_sql(
        "forge_coding_worker_api.renew(",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql(
        "forge_coding_worker_api.renew_status",
        ScriptedReply::Rows(vec![FixtureRow::new().text("s", "renewed")]),
    );
    sessions.on_sql(
        "forge_coding_worker_api.renew_deadline",
        ScriptedReply::json_col(
            json!({"status": "renewed", "deadline_at": "2026-12-05T14:00:00Z", "extended": true}),
        ),
    );
    sessions.on_sql(
        "forge_coding_worker_api.checkpoint",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "forge_coding_worker_api.report_progress",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "forge_coding_worker_api.append_result",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "forge_coding_worker_api.publish_with_cause",
        ScriptedReply::json_col(json!({
            "task_id": uid.to_string(),
            "project_alias": "homelab",
            "attempt_id": aid.to_string(),
            "outcome": "failed",
            "outcome_digest": sha64('o'),
            "revision": 2,
            "status": "failed",
            "result": null,
        })),
    );
    sessions.on_sql(
        "forge_coding_worker_api.publish(",
        ScriptedReply::json_col(json!({
            "task_id": uid.to_string(),
            "project_alias": "homelab",
            "attempt_id": aid.to_string(),
            "outcome": "published",
            "outcome_digest": sha64('o'),
            "revision": 2,
            "status": "awaiting_review",
            "result": null,
        })),
    );
    sessions.on_sql(
        "forge_coding_worker_api.record_stop",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "forge_coding_worker_api.cancellation_requested",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", false)]),
    );
    sessions.on_sql("pg_advisory_xact_lock", ScriptedReply::Affected(1));
    sessions.on_sql(
        "forge_coding_worker_api.queue_review",
        ScriptedReply::json_col(json!(uid.to_string())),
    );
    sessions.on_sql(
        "forge_coding_worker_api.read_plan",
        ScriptedReply::json_col(json!({"plan": "v1"})),
    );
    sessions.on_sql(
        "forge_coding_worker_api.read_feedback",
        ScriptedReply::json_col(json!({"fb": 1})),
    );
    sessions.on_sql(
        "forge_coding_worker_api.read_workflow_feedback",
        ScriptedReply::json_col(json!({"wfb": 1})),
    );
    sessions.on_sql(
        "forge_coding_worker_api.read_review_target",
        ScriptedReply::json_col(json!({"rev": 1})),
    );
    sessions.on_sql(
        "forge_external_workflow_worker_api.read_context",
        ScriptedReply::json_col(json!({"ext": 1})),
    );
    sessions.on_sql(
        "forge_coding_worker_api.read_native_delivery_context",
        ScriptedReply::json_col(json!({
            "feedback_id": uid.to_string(),
            "feedback_sha256": sha64('f'),
            "review_id": uid.to_string(),
            "source_task_id": uid.to_string(),
            "source_attempt_id": aid.to_string(),
            "candidate_commit": sha40('d'),
            "gate_manifest_sha256": sha64('g'),
            "delivery_failure": "ci",
        })),
    );
    sessions.on_sql(
        "forge_coding_worker_api.read_defect",
        ScriptedReply::empty_row(),
    );
    sessions.on_sql(
        "forge_coding_worker_api.project_revisions",
        ScriptedReply::json_col(json!({"homelab": sha40('a')})),
    );
    // Register to_regprocedure LAST so substring matchers don't catch function-name probes
    sessions.on_sql(
        "SELECT to_regprocedure",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );

    let mut api = WorkerApi::new(session(&sessions));
    WorkerStorePort::advertise(
        &mut api,
        "w1",
        &inc.to_string(),
        &[AdvertisedProject {
            alias: "homelab".into(),
            base_revision: Some(sha40('a')),
        }],
        &[AdvertisedProfile {
            alias: "codex".into(),
            backend: "codex".into(),
            model: "gpt".into(),
            modes: vec!["implement".into()],
        }],
        &sha64('p'),
    )
    .unwrap();

    let lease = WorkerStorePort::claim(&mut api, "w1", &inc.to_string(), &["codex".into()])
        .unwrap()
        .unwrap();
    assert!(WorkerStorePort::renew(&mut api, &lease).unwrap());
    assert_eq!(
        WorkerStorePort::renew_status(&mut api, &lease, Some("step")).unwrap(),
        RenewStatus::Renewed
    );
    assert!(WorkerStorePort::renew_deadline(&mut api, &lease, None)
        .unwrap()
        .is_some());
    WorkerStorePort::checkpoint(&mut api, &lease, "cp").unwrap();
    WorkerStorePort::report_progress(&mut api, &lease, 1, "stage", "ok").unwrap();
    WorkerStorePort::append_result(&mut api, &lease, 0, "out").unwrap();

    let manifest = ResultManifest {
        sha256: sha64('r'),
        byte_count: 3,
        chunk_count: 1,
    };
    let proof = StopProof {
        unit_name: "forge-w1.scope".into(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: "2026-12-05T12:00:00Z".into(),
    };
    assert!(WorkerStorePort::publish(
        &mut api,
        &lease,
        "published",
        Some(&manifest),
        Some(json!({})),
        "done",
        &proof,
        None,
    )
    .unwrap()
    .is_some());
    assert!(WorkerStorePort::publish(
        &mut api,
        &lease,
        "failed",
        None,
        None,
        "err",
        &proof,
        Some("timeout"),
    )
    .unwrap()
    .is_some());
    WorkerStorePort::record_stop(&mut api, &lease, &proof, "stopped", "timeout").unwrap();
    assert!(!WorkerStorePort::cancellation_requested(&mut api, &lease).unwrap());
    assert_eq!(
        WorkerStorePort::queue_review(&mut api, &lease, &uid.to_string()).unwrap(),
        Some(uid.to_string())
    );

    assert!(ExecutionContextPort::read_plan(&mut api, &lease)
        .unwrap()
        .is_some());
    assert!(ExecutionContextPort::read_feedback(&mut api, &lease)
        .unwrap()
        .is_some());
    assert!(
        ExecutionContextPort::read_workflow_feedback(&mut api, &lease)
            .unwrap()
            .is_some()
    );
    assert!(ExecutionContextPort::read_review_target(&mut api, &lease)
        .unwrap()
        .is_some());
    assert!(
        ExecutionContextPort::read_external_review_context(&mut api, &lease)
            .unwrap()
            .is_some()
    );
    assert!(
        ExecutionContextPort::read_native_delivery_context(&mut api, &lease)
            .unwrap()
            .is_some()
    );
    assert!(!ExecutionContextPort::project_revisions(&mut api)
        .unwrap()
        .is_empty());

    // PgTaskClaim IoClient
    let allowed = vec!["codex".to_string()];
    let tc = PgTaskClaim::new(&mut api, "w1", inc, &allowed);
    let disp = tc
        .execute(ClaimTask {
            event_id: uid,
            task_id: uid,
            profile: "codex".into(),
        })
        .unwrap();
    assert!(matches!(disp, ClaimDisposition::Acquired { .. }));
    assert!(tc
        .execute(ClaimTask {
            event_id: uid,
            task_id: uid,
            profile: "other".into(),
        })
        .is_err());
}

#[test]
fn reconciler_branch_review_and_gpu_worker_ports_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let aid = Uuid::new_v4();
    let inc = Uuid::new_v4();
    let br = sample_branch_json(uid);

    sessions.on_sql(
        "forge_coding_reconciler_api.expire_leases",
        ScriptedReply::Rows(vec![FixtureRow::new().i32("n", 2)]),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.pending_reconciliations",
        ScriptedReply::json_col(json!([{
            "owner_id": "codex",
            "task_id": uid.to_string(),
            "project_alias": "homelab",
            "base_revision": sha40('a'),
            "attempt_id": aid.to_string(),
            "worker_id": "w1",
            "incarnation": inc.to_string(),
            "unit_name": "u1",
        }])),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.reconcile(",
        ScriptedReply::Rows(vec![FixtureRow::new().text("r", uid.to_string())]),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.post_merge_available",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql(
        "has_function_privilege",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.task_branch_scope",
        ScriptedReply::json_col(json!({"branch": "feature/codex"})),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_get",
        ScriptedReply::json_col(br.clone()),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_upsert",
        ScriptedReply::json_col(br.clone()),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_acquire",
        ScriptedReply::json_col(br.clone()),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_verify_owner",
        ScriptedReply::json_col(br.clone()),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_record_publication",
        ScriptedReply::json_col(br.clone()),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_set_blocker",
        ScriptedReply::json_col(br.clone()),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_release",
        ScriptedReply::json_col(br),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_reconcilable_reservations",
        ScriptedReply::json_col(json!([{"scope_id": uid.to_string()}])),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.review_renew",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql(
        "forge_coding_reconciler_api.review_finish",
        ScriptedReply::json_col(json!({"review_id": uid.to_string(), "status": "approved"})),
    );
    sessions.on_sql(
        "forge_agent_worker_api.advertise",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "forge_agent_worker_api.next_model",
        ScriptedReply::Rows(vec![FixtureRow::new().opt_text("m", Some("qwen"))]),
    );
    sessions.on_sql(
        "forge_agent_worker_api.claim",
        ScriptedReply::json_col(json!({"run_id": uid.to_string()})),
    );
    sessions.on_sql(
        "forge_agent_worker_api.renew",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql(
        "forge_agent_worker_api.publish",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql(
        "SELECT to_regprocedure",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );

    let mut rec = ReconcilerApi::new(session(&sessions));
    assert_eq!(ReconcilerPort::expire_leases(&mut rec).unwrap(), 2);
    let pending = ReconcilerPort::pending_reconciliations(&mut rec, 10).unwrap();
    assert_eq!(pending.len(), 1);
    let rl: &RecoveryLease = &pending[0];
    let proof = StopProof {
        unit_name: "u1".into(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: "2026-12-05T12:00:00Z".into(),
    };
    assert_eq!(
        ReconcilerPort::reconcile(&mut rec, rl, &sha64('w'), &proof).unwrap(),
        uid.to_string()
    );
    assert!(ReconcilerPort::post_merge_available(&mut rec, "codex").unwrap());

    assert!(
        BranchPort::task_branch_scope(&mut rec, "homelab", &uid.to_string())
            .unwrap()
            .is_some()
    );
    assert!(BranchPort::agent_branch_get(&mut rec, "homelab", "codex")
        .unwrap()
        .is_some());
    let up = AgentBranchUpsert {
        head_commit_sha: Some(sha40('a')),
        fetched_main_sha: None,
        fetched_main_at: None,
        sync_status: Some("synced".into()),
        conflict_paths: None,
        cache_status: None,
        last_task_id: None,
        last_correlation_id: None,
    };
    let _ = BranchPort::agent_branch_upsert(
        &mut rec,
        "homelab",
        "codex",
        "feature/codex",
        "codex",
        &up,
    )
    .unwrap();
    let uid_s = uid.to_string();
    let _ = BranchPort::agent_branch_acquire(
        &mut rec,
        "homelab",
        "codex",
        "feature/codex",
        "codex",
        "task",
        &uid_s,
        &uid_s,
        &uid_s,
        None,
        None,
    )
    .unwrap();
    let _ = BranchPort::agent_branch_verify_owner(&mut rec, "homelab", "codex", "task", &uid_s, 1)
        .unwrap();
    let _ = BranchPort::agent_branch_record_publication(
        &mut rec, "homelab", "codex", "task", &uid_s, 1, None, None, None,
    )
    .unwrap();
    let _ =
        BranchPort::agent_branch_set_blocker(&mut rec, "homelab", "codex", "task", &uid_s, 1, "b")
            .unwrap();
    let _ = BranchPort::agent_branch_release(
        &mut rec, "homelab", "codex", "task", &uid_s, 1, "done", true, None,
    )
    .unwrap();
    assert!(
        !BranchPort::agent_branch_reconcilable_reservations(&mut rec, 5)
            .unwrap()
            .is_empty()
    );

    // PgReviewStore
    let rev_store = PgReviewStore::new(factory(&sessions));
    let job = json!({"review_id": uid.to_string(), "lease_token": aid.to_string()});
    assert!(rev_store.review_renew(&job).unwrap());
    let res = rev_store
        .review_finish(&job, &json!({"verdict": "approve", "findings": []}))
        .unwrap();
    assert_eq!(res["status"], "approved");

    // GpuWorkerApi
    let mut gpu = GpuWorkerApi::new(session(&sessions));
    gpu.advertise("qwen", true).unwrap();
    assert_eq!(
        gpu.next_model(&["qwen".into()]).unwrap().as_deref(),
        Some("qwen")
    );
    assert!(gpu.claim("qwen").unwrap().is_some());
    assert!(gpu.renew(uid, aid).unwrap());
    assert!(gpu.publish(uid, aid, &json!({"ok": true})).unwrap());
}

#[test]
fn usage_and_workspace_sync_jobs_and_grants_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let lease = Uuid::new_v4();

    // PgUsageStore + PgUsagePollStore
    sessions.on_sql(
        "FROM forge_agent.coding_usage_refresh_requests",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "WITH now AS (SELECT clock_timestamp() AS ts)",
        ScriptedReply::Rows(vec![FixtureRow::new().json(
            "doc",
            json!({
                "db_now": 100.0,
                "snapshots": [{"profile_alias": "codex", "snapshot_state": "fresh", "observed_at": 90.0, "source": "cli", "version": "1", "last_error": null, "allowance": {"remaining": 90}, "account_activity": null}],
                "readiness": [{"profiles": ["codex"], "is_fresh": true}],
                "active": [{"project_alias": "homelab", "task_id": uid.to_string(), "agent_profile": "codex"}],
                "refresh_pending": ["codex"],
                "attempts": [{"agent_profile": "codex", "usage_json": {"tokens": 10}, "started_at": 50.0, "finished_at": 80.0}],
            }),
        )]),
    );
    sessions.on_sql(
        "INSERT INTO forge_agent.coding_usage_refresh_requests",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql("pg_advisory_xact_lock", ScriptedReply::Affected(1));
    sessions.on_sql("pg_notify", ScriptedReply::Affected(1));
    sessions.on_sql(
        "begin_usage_poll",
        ScriptedReply::json_col(json!({"profile": "codex", "generation": 1})),
    );
    sessions.on_sql(
        "next_refresh",
        ScriptedReply::json_col(json!({"profile_alias": "codex"})),
    );
    sessions.on_sql(
        "record_usage",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql("fail_usage_poll", ScriptedReply::Affected(1));

    let ustore = PgUsageStore::with_sessions(factory(&sessions));
    let ov = ustore
        .overview_data("codex", &["codex".into()], "homelab")
        .unwrap();
    assert_eq!(ov.snapshots.len(), 1);
    assert!(matches!(
        ustore
            .enqueue_refresh("codex", &["codex".into()], "homelab", 60)
            .unwrap(),
        RefreshOutcome::Queued { .. }
    ));

    let poll = PgUsagePollStore::with_sessions(factory(&sessions));
    assert!(poll.begin_usage_poll("codex").is_ok());
    assert!(poll.next_refresh().unwrap().is_some());
    assert!(poll
        .record_usage(
            "codex",
            1,
            1,
            &json!({
                "snapshot_state": "fresh",
                "observed_at": "2026-12-05T12:00:00Z",
                "source": "cli",
                "version": "1",
                "last_error": null,
                "allowance": {
                    "state": "available",
                    "reason": null,
                    "ordinary_usage_allowed": true,
                    "buckets": [],
                },
                "account_activity": {
                    "state": "available",
                    "lifetime_tokens": "0",
                    "daily": [],
                },
                "account_identity": null,
            }),
        )
        .unwrap());
    poll.fail_usage_poll("codex", 1, 1, "rate_limited").unwrap();

    // PgWorkspaceStore + SyncOrders + PgWriterGrants
    let assign = Assignment {
        scope: SyncScope {
            owner: "codex".into(),
            project: "homelab".into(),
            agent: "codex".into(),
        },
        namespace: "forge-ws".into(),
        claim: "pvc-homelab-codex".into(),
        branch: "feature/codex".into(),
    };
    let mut ledger = WorkspaceLedger::new(assign.clone()).unwrap();
    let ledger_val = serde_json::to_value(&ledger).unwrap();
    sessions.on_sql(
        "INSERT INTO forge_agent.workspace_sync",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "SELECT state FROM forge_agent.workspace_sync",
        ScriptedReply::json_col(ledger_val),
    );
    sessions.on_sql(
        "FROM forge_agent.workspace_main_target",
        ScriptedReply::json_col(json!({"sequence": 1, "revision": sha40('a')})),
    );
    sessions.on_sql(
        "UPDATE forge_agent.workspace_sync",
        ScriptedReply::Affected(1),
    );

    let ws_store = PgWorkspaceStore::new(Arc::new(sessions.clone()), assign.clone(), uid);
    assert!(ws_store
        .desire(Target {
            sequence: 2,
            revision: sha40('b'),
        })
        .unwrap());
    assert!(!ws_store.acquire_feature(lease).unwrap());
    assert!(!ws_store.release_feature(lease).unwrap());
    let _ = ws_store
        .execute(SyncStoreRequest::Acquire(assign.scope.clone()))
        .unwrap();
    let _ = ws_store.acquire_repair().unwrap();

    let mut repair_lease = RepairLease {
        assignment: assign.clone(),
        lease,
        repair: Repair {
            task_id: uid,
            conflict: Conflict {
                main_revision: sha40('a'),
                feature_revision: sha40('b'),
                paths: vec!["a.rs".into()],
            },
            stage: RepairStage::First,
        },
    };
    let _ = &mut repair_lease;

    sessions.on_sql(
        "admit_workspace_job",
        ScriptedReply::json_col(json!({
            "intent": {
                "assignment": assign,
                "kind": "Sync",
                "main": sha40('a'),
                "lease": lease,
                "repair": Value::Null,
            },
            "result": Value::Null,
        })),
    );
    let sync_orders = SyncOrders(WorkspaceOrders::new(
        Arc::new(sessions.clone()),
        assign.clone(),
        uid,
    ));
    assert_eq!(
        sync_orders
            .execute(SyncAttempt {
                scope: assign.scope.clone(),
                lease,
                main_revision: sha40('a'),
            })
            .unwrap(),
        JobOutcome::Pending
    );

    let grants = PgWriterGrants(factory(&sessions));
    sessions.on_sql(
        "forge_workspace_supervisor_api.probe",
        ScriptedReply::Rows(vec![FixtureRow::new().opt_text("s", Some("new_alert"))]),
    );
    let _ = grants
        .execute(GrantStoreRequest::Probe {
            lease,
            job: uid,
            pod: uid,
            unknown: false,
        })
        .unwrap();
    sessions.on_sql(
        "forge_workspace_supervisor_api.pending",
        ScriptedReply::Rows(vec![]),
    );
    let _ = grants.execute(GrantStoreRequest::Pending).unwrap();
    sessions.on_sql(
        "forge_workspace_supervisor_api.record_stop",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    let _ = grants
        .execute(GrantStoreRequest::Record {
            lease,
            job: uid,
            pod: uid,
            evidence: json!({"outcome": {"status": "stopped"}}),
        })
        .unwrap();
    sessions.on_sql(
        "forge_workspace_supervisor_api.writer_grant",
        ScriptedReply::json_col(json!({"token": "t"})),
    );
    let _ = grants
        .execute(GrantStoreRequest::Bind {
            lease,
            job: uid,
            pod: uid,
        })
        .unwrap();
    let _ = &mut ledger;
}
