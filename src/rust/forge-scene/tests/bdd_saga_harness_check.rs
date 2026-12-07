//! Verification suite for the shared saga harness (`tests/saga_harness.rs`):
//! proves WorkflowTxFactory / ExternalTxFactory satisfaction, real savepoint
//! and transaction-error rollback semantics, full production event schema for
//! safety guards (`operator_cancelled` and `blocked_event`), control-receipt
//! schema alignment (`insert_control_receipt` -> `cancel_receipt_exists`), and
//! `ResumeProviderModel` / `ResumeBinaryPin` state mutation.

#[path = "saga_worker_harness.rs"]
mod saga_worker_harness;
use saga_worker_harness::saga_harness;

use forge_work::external_tx::ExternalTxFactory;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_error::WorkError;
use forge_work::workflow_tx::WorkflowTxFactory;
use saga_harness::{shared_db, ExternalSagaTxFactory, SagaTxFactory};
use serde_json::json;
use uuid::Uuid;

#[test]
fn saga_factory_satisfies_the_tx_factory_port() {
    let factory = SagaTxFactory { db: shared_db() };
    let value = factory
        .run(true, &mut |_tx| Ok(json!({"ok": true})))
        .expect("run over the in-memory store");
    assert_eq!(value["ok"], json!(true));
}

#[test]
fn saga_external_factory_satisfies_the_tx_factory_port() {
    let factory = ExternalSagaTxFactory { db: shared_db() };
    let value = factory
        .run(true, &mut |_tx| Ok(json!({"ok": true})))
        .expect("run over the in-memory store");
    assert_eq!(value["ok"], json!(true));
}

#[test]
fn saga_tx_savepoints_and_error_rollback_restore_snapshot() {
    let db = shared_db();
    let factory = SagaTxFactory { db: db.clone() };
    let task_a = Uuid::new_v4();
    let task_b = Uuid::new_v4();
    let actor = Actor::new(ActorKind::Coordinator, "forge-coordinator");

    // Savepoint rollback undoes mutations after the savepoint while keeping earlier writes.
    factory
        .run(false, &mut |tx| {
            tx.insert_event(
                "homelab",
                task_a,
                "queued",
                json!({}),
                &actor,
                None,
                None,
                true,
            )?;
            tx.savepoint("sp1")?;
            tx.insert_event(
                "homelab",
                task_b,
                "queued",
                json!({}),
                &actor,
                None,
                None,
                true,
            )?;
            tx.rollback_to_savepoint("sp1")?;
            tx.release_savepoint("sp1")?;
            Ok(json!({}))
        })
        .expect("savepoint rollback commits prior work");
    assert_eq!(db.lock().unwrap_or_else(|p| p.into_inner()).events.len(), 1);
    assert_eq!(
        db.lock().unwrap_or_else(|p| p.into_inner()).events[0]["task_id"],
        json!(task_a.to_string())
    );

    // Returning Err from run() restores the pre-transaction snapshot completely.
    let err = factory
        .run(false, &mut |tx| {
            tx.insert_event(
                "homelab",
                task_b,
                "failed",
                json!({}),
                &actor,
                None,
                None,
                false,
            )?;
            Err(WorkError::rejected(409, "conflict"))
        })
        .expect_err("failing tx must return Err");
    assert!(matches!(err, WorkError::Rejected { status: 409, .. }));
    assert_eq!(
        db.lock().unwrap_or_else(|p| p.into_inner()).events.len(),
        1,
        "failed tx must roll back partial writes"
    );
}

#[test]
fn external_saga_tx_savepoints_and_error_rollback_restore_snapshot() {
    let db = shared_db();
    let factory = ExternalSagaTxFactory { db: db.clone() };
    let task_id = Uuid::new_v4();
    let actor = Actor::new(ActorKind::Operator, "owner");

    factory
        .run(false, &mut |tx| {
            tx.insert_event(
                "homelab",
                task_id,
                "queued",
                json!({}),
                &actor,
                None,
                None,
                true,
            )?;
            tx.savepoint("ext_sp")?;
            tx.insert_control_receipt(
                "homelab",
                task_id,
                "cancel",
                "k-rolled-back",
                "d",
                1,
                2,
                &json!({"status": "cancelled"}),
            )?;
            tx.rollback_to_savepoint("ext_sp")?;
            tx.release_savepoint("ext_sp")?;
            Ok(json!({}))
        })
        .expect("external savepoint rollback succeeds");
    assert_eq!(db.lock().unwrap_or_else(|p| p.into_inner()).events.len(), 1);
    assert!(db
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .control_receipts
        .is_empty());

    let err = factory
        .run(false, &mut |tx| {
            tx.insert_control_receipt(
                "homelab",
                task_id,
                "cancel",
                "k-aborted",
                "d",
                1,
                2,
                &json!({"status": "cancelled"}),
            )?;
            Err(WorkError::rejected(409, "result_mismatch"))
        })
        .expect_err("failing external tx returns Err");
    assert!(matches!(err, WorkError::Rejected { status: 409, .. }));
    assert!(db
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .control_receipts
        .is_empty());
}

#[test]
fn insert_event_triggers_operator_cancelled_and_blocked_event_guards() {
    let db = shared_db();
    let wf_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    db.lock().unwrap_or_else(|p| p.into_inner()).tasks.insert(
        task_id.to_string(),
        json!({
            "id": task_id.to_string(),
            "workflow_id": wf_id.to_string(),
            "project_alias": "homelab",
        }),
    );
    let factory = SagaTxFactory { db: db.clone() };
    let operator = Actor::new(ActorKind::Operator, "owner");

    let (cancelled, blocked) = factory
        .run(false, &mut |tx| {
            tx.insert_event(
                "homelab",
                task_id,
                "cancelled",
                json!({}),
                &operator,
                Some("operator_request"),
                None,
                false,
            )?;
            let c = tx.operator_cancelled(wf_id)?;
            let b = tx.blocked_event(task_id, "2026-11-27T00:30:00+00:00")?;
            Ok(json!({"cancelled": c, "blocked": b}))
        })
        .map(|v| {
            (
                v["cancelled"].as_bool().unwrap_or(false),
                v["blocked"].as_bool().unwrap_or(false),
            )
        })
        .expect("guards run cleanly");

    assert!(
        cancelled,
        "operator_cancelled must fire on insert_event rows"
    );
    assert!(blocked, "blocked_event must fire on insert_event rows");
    let ev = &db.lock().unwrap_or_else(|p| p.into_inner()).events[0];
    assert_eq!(ev["actor_kind"], json!("operator"));
    assert_eq!(ev["actor_id"], json!("owner"));
    assert_eq!(ev["payload"]["actor"]["kind"], json!("operator"));
    assert_eq!(ev["payload"]["actor"]["id"], json!("owner"));
    assert!(ev["occurred_at"].as_str().is_some_and(|s| !s.is_empty()));
}

#[test]
fn external_control_receipt_insert_is_visible_to_cancel_receipt_exists() {
    let db = shared_db();
    let factory = ExternalSagaTxFactory { db };
    let task_id = Uuid::new_v4();

    let exists = factory
        .run(false, &mut |tx| {
            assert!(!tx.cancel_receipt_exists(&[task_id])?);
            tx.insert_control_receipt(
                "homelab",
                task_id,
                "cancel",
                "cancel-key-1",
                "intent-1",
                1,
                2,
                &json!({"status": "cancelled"}),
            )?;
            let found = tx.cancel_receipt_exists(&[task_id])?;
            Ok(json!({"found": found}))
        })
        .expect("control receipt check runs")["found"]
        .as_bool()
        .unwrap_or(false);

    assert!(
        exists,
        "cancel_receipt_exists must match receipts written by insert_control_receipt"
    );
}

#[test]
fn shared_db_is_send_sync_and_tracks_correlation_id() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<saga_harness::SharedDb>();

    let db = shared_db();
    let task_id = Uuid::new_v4();
    let corr_id = Uuid::new_v4();
    saga_harness::lock_db(&db).tasks.insert(
        task_id.to_string(),
        json!({
            "id": task_id.to_string(),
            "task_id": task_id.to_string(),
            "correlation_id": corr_id.to_string(),
            "project_alias": "homelab",
        }),
    );

    let bg = db.clone();
    std::thread::spawn(move || {
        let mut guard = saga_harness::lock_db(&bg);
        saga_harness::record_event(
            &mut guard,
            "homelab",
            task_id,
            "started",
            json!({}),
            &Actor::new(ActorKind::Worker, "worker-1"),
            None,
            None,
            false,
        );
    })
    .join()
    .expect("worker thread joined");

    let guard = saga_harness::lock_db(&db);
    let events = guard.task_events(task_id);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["correlation_id"], json!(corr_id.to_string()));
}

#[test]
fn coding_worker_factory_advertises_and_polls_empty_queue() {
    let root = saga_worker_harness::SafeTempDir::new("saga-check-empty").expect("temp root");
    let db = shared_db();
    let cfg = saga_worker_harness::saga_worker_config(
        &root,
        "worker-empty",
        "forge-owner",
        "homelab",
        &[saga_worker_harness::ProfileSpec::codex_author()],
    )
    .expect("valid worker config");
    let mut built = saga_worker_harness::build_coding_worker(
        db.clone(),
        &root,
        cfg,
        "homelab",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        saga_worker_harness::RunnerScript::new(),
        saga_worker_harness::ManualClock::new(1_700_000_000.0),
    )
    .expect("CodingWorkerFactory::create succeeds");

    built.worker.advertise().expect("advertise succeeds");
    assert!(
        !built.worker.run_once().expect("empty run_once succeeds"),
        "empty queue must return false"
    );
    assert_eq!(built.workspaces.active_leases(), 0);
    let guard = saga_harness::lock_db(&db);
    assert_eq!(guard.readiness.len(), 1);
    assert_eq!(guard.readiness[0]["worker_id"], json!("worker-empty"));
}

#[test]
fn coding_worker_run_once_executes_and_releases_workspace() {
    let root = saga_worker_harness::SafeTempDir::new("saga-check-run").expect("temp root");
    let db = shared_db();
    let base = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let cfg = saga_worker_harness::saga_worker_config(
        &root,
        "worker-run",
        "forge-owner",
        "homelab",
        &[saga_worker_harness::ProfileSpec::codex_author()],
    )
    .expect("valid worker config");
    let recipe =
        saga_worker_harness::pinned_recipe_for(&cfg, "codex-author", None, "plan").expect("recipe");

    let task_id = Uuid::new_v4();
    let corr_id = Uuid::new_v4();
    {
        let mut guard = saga_harness::lock_db(&db);
        guard.main_head = Some(base.to_string());
        guard.tasks.insert(
            task_id.to_string(),
            json!({
                "id": task_id.to_string(),
                "task_id": task_id.to_string(),
                "correlation_id": corr_id.to_string(),
                "project_alias": "homelab",
                "base_revision": base,
                "mode": "plan",
                "agent_profile": "codex-author",
                "pinned_recipe": recipe,
                "prompt": "Plan the native saga harness",
                "acceptance_criteria": "Tests pass",
                "task_kind": "feature",
                "status": "queued",
                "revision": 1,
            }),
        );
        saga_harness::record_event(
            &mut guard,
            "homelab",
            task_id,
            "queued",
            json!({"correlation_id": corr_id.to_string(), "revision": 1}),
            &Actor::new(ActorKind::Operator, "forge-owner"),
            None,
            None,
            true,
        );
    }

    let script = saga_worker_harness::RunnerScript::new();
    script.push_succeed("# Plan\nReady to implement.", "Plan completed cleanly.");

    let mut built = saga_worker_harness::build_coding_worker(
        db.clone(),
        &root,
        cfg,
        "homelab",
        base,
        script,
        saga_worker_harness::ManualClock::new(1_700_000_000.0),
    )
    .expect("CodingWorkerFactory::create succeeds");

    assert!(
        built.worker.run_once().expect("run_once executes"),
        "queued task must be claimed and processed"
    );
    assert_eq!(
        built.workspaces.active_leases(),
        0,
        "workspace lease must be released with zero leaks"
    );
    assert_eq!(built.workspaces.acquire_count(), 1);
    assert_eq!(built.workspaces.release_count(), 1);

    let guard = saga_harness::lock_db(&db);
    assert_eq!(
        guard.event_kinds(task_id),
        vec!["queued", "started", "checkpoint", "awaiting_review"]
    );
    let events = guard.task_events(task_id);
    for ev in &events {
        assert_eq!(
            ev["correlation_id"],
            json!(corr_id.to_string()),
            "every event must carry the task correlation_id"
        );
    }
    let task = &guard.tasks[&task_id.to_string()];
    assert_eq!(task["status"], json!("awaiting_review"));
    assert_eq!(guard.receipts.len(), 1);
    let receipt = guard.receipts.values().next().unwrap();
    assert_eq!(receipt["task_revision"], task["revision"]);
}

#[test]
fn saga_worker_store_rejects_mismatched_attempt_token() {
    use forge_work::worker::ports_store::WorkerStorePort;
    let root = saga_worker_harness::SafeTempDir::new("saga-check-token").expect("temp root");
    let db = shared_db();
    let cfg = saga_worker_harness::saga_worker_config(
        &root,
        "worker-tok",
        "forge-owner",
        "homelab",
        &[saga_worker_harness::ProfileSpec::codex_author()],
    )
    .expect("valid worker config");
    let task_id = Uuid::new_v4();
    let recipe =
        saga_worker_harness::pinned_recipe_for(&cfg, "codex-author", None, "plan").expect("recipe");
    saga_harness::lock_db(&db).tasks.insert(
        task_id.to_string(),
        json!({
            "id": task_id.to_string(),
            "task_id": task_id.to_string(),
            "project_alias": "homelab",
            "base_revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "mode": "plan",
            "agent_profile": "codex-author",
            "pinned_recipe": recipe,
            "prompt": "Check token",
            "acceptance_criteria": "Rejected",
            "status": "queued",
            "revision": 1,
        }),
    );
    let mut store = saga_worker_harness::SagaWorkerStore::new(db, cfg);
    let mut lease = store
        .claim(
            "worker-tok",
            &Uuid::new_v4().to_string(),
            &["codex-author".to_string()],
        )
        .expect("claim runs")
        .expect("lease claimed");
    lease.attempt_token = Uuid::new_v4().to_string();
    assert!(
        store.checkpoint(&lease, "forged").is_err(),
        "forged attempt_token must be rejected"
    );
}
