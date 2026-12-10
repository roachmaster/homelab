//! Release-Candidate Step 1 external SQL and read/write saga smoke integration tests.
//!
//! Driven by the air-gapped embedded `postgres:16.16-bookworm` Unix-socket sidecar in
//! `charts/forge-rc-sql-smoke` (`FORGE_RC_SMOKE=1`, `FORGE_RC_PG_HOST=/run/postgresql`).
//! Unlike `DisposablePostgresCluster`, when `FORGE_RC_SMOKE=1` is set this harness
//! fails closed on missing/invalid socket paths or unreachable PostgreSQL instances,
//! and exercises every runtime role solely through `forge_postgres` sessions and stores
//! (zero raw driver dials and zero subprocess execution).

#[path = "rc_external_smoke/sql_and_kernel.rs"]
mod sql_and_kernel;

use forge_core::io_client::IoClient;
use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::jetstream_outbox::{PgDeliveryAlerts, PgOutbox};
use forge_postgres::publication_store_adapter::PgPublicationStore;
use forge_postgres::review_store::PgReviewStore;
use forge_postgres::runner_composition::create_work_service;
use forge_postgres::{
    AdvertisedProfile, AdvertisedProject, Claim, PgSession, ReconcilerApi, ResultManifest,
    StopProof, WorkerApi,
};
use forge_work::canonical::sha256_hex;
use forge_work::event_delivery::{
    DeliveryKind, OutboxRequest, OutboxResponse, PublishReceipt as BrokerPublishReceipt,
};
use forge_work::publication::publication::PublicationClaimPort;
use forge_work::work_api::{decode, WorkCommand, WorkDestination};
use forge_work::work_config::{parse_work_config, WorkApiConfig};
use forge_work::worker::review_ports::ReviewStorePort;
use serde_json::json;
use sql_and_kernel::{run_kernel_fsm_saga, run_sql_catalog_acls_and_rls_smoke, RcSmokeTarget};
use std::collections::BTreeMap;
use uuid::Uuid;

fn rc_work_config(owner: &str) -> WorkApiConfig {
    parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "grok-primary": {
                "backend": "grok",
                "model": "fixture",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/grok",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex",
                "execution_enabled": true
            }
        }
    }))
    .expect("valid RC smoke WorkApiConfig")
}

fn stopped_proof(claim: &Claim) -> StopProof {
    StopProof {
        unit_name: claim.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    }
}

fn seed_worker_grants(target: &RcSmokeTarget, owner: &str) {
    let mut admin = PgSession::connect(target.role_config("postgres", owner))
        .expect("connect as postgres over embedded Unix socket");
    let worker_role = "forge_coding_worker";
    let project = "homelab";
    admin
        .in_tx(|tx| {
            for (profile, modes) in [
                ("grok-primary", &["plan", "implement"][..]),
                ("codex-primary", &["review", "implement"][..]),
            ] {
                for mode in modes {
                    tx.execute_count(
                        "INSERT INTO forge_agent.coding_worker_grants \
                         (worker_role, owner_id, project_alias, agent_profile, mode) \
                         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
                        &[&worker_role, &owner, &project, &profile, mode],
                    )?;
                }
            }
            Ok(())
        })
        .expect("seed coding_worker_grants for RC saga smoke");
}

fn publish_and_reconcile(
    worker: &mut WorkerApi,
    reconciler: &mut ReconcilerApi,
    claim: &Claim,
    result_text: &str,
    workspace_digest: &str,
) -> (String, Uuid) {
    let sha = sha256_hex(result_text.as_bytes());
    worker
        .append_result(claim, 0, result_text)
        .expect("append result chunk 0");
    let published = worker
        .publish(
            claim,
            "awaiting_review",
            Some(&ResultManifest {
                sha256: sha.clone(),
                byte_count: result_text.len() as i64,
                chunk_count: 1,
            }),
            Some(json!({
                "input_tokens": 320,
                "output_tokens": 128,
                "model": "fixture"
            })),
            "RC external saga smoke implementation output",
            &stopped_proof(claim),
            None,
        )
        .expect("worker publish call")
        .expect("worker publish receipt");
    assert_eq!(published.status, "awaiting_review");

    let lease = reconciler
        .pending_reconciliations(64)
        .expect("list pending reconciliations")
        .into_iter()
        .find(|entry| entry.attempt_id == claim.attempt_id)
        .expect("matching reconciliation lease for published attempt");
    let receipt_raw = reconciler
        .reconcile(&lease, workspace_digest, &stopped_proof(claim))
        .expect("reconcile published attempt");
    let receipt_id = Uuid::parse_str(&receipt_raw).expect("UUID reconciliation receipt");
    (sha, receipt_id)
}

fn run_read_write_sagas_smoke(target: &RcSmokeTarget) {
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let saga_owner = format!("{}-saga-{suffix}", target.owner);
    seed_worker_grants(target, &saga_owner);

    let work_cfg = rc_work_config(&saga_owner);
    let agent_pg = target.role_config("forge_agent", &saga_owner);
    let worker_pg = target.role_config("forge_coding_worker", &saga_owner);
    let reconciler_pg = target.role_config("forge_coding_reconciler", &saga_owner);
    let relay_pg = target.role_config("forge_event_relay", &saga_owner);

    let runner = create_work_service(&work_cfg, &agent_pg).expect("build WorkApiService");
    let base_rev = "d".repeat(40);

    // --- Flow A: Submit -> Idempotent Replay -> Outbox Relay -> Claim -> Checkpoint ->
    //             Publish -> Reconcile -> Review -> Repair Loop -> Re-Review -> Approve ---
    let submit_req = "rc-submit-1";
    let submit_body = json!({
        "kind": "work_submit",
        "request_id": submit_req,
        "project_alias": "homelab",
        "base_revision": base_rev,
        "mode": "implement",
        "agent_profile": "grok-primary",
        "prompt": "Implement Step 1 RC external SQL and saga integration checks",
        "acceptance_criteria": "All SQL verifiers and repair/approve saga transitions pass",
        "idempotency_key": "rc-saga-submit-key-1",
        "auto_repair": true
    });
    let submit_cmd = decode(WorkDestination::Submit, submit_req, &submit_body).unwrap();
    let (status_code, created_reply) = runner
        .service
        .dispatch(WorkDestination::Submit, submit_req, submit_cmd.clone(), None)
        .expect("submit implement task");
    assert_eq!(status_code, 202);
    let task_id = Uuid::parse_str(created_reply["event"]["task_id"].as_str().unwrap()).unwrap();
    assert_eq!(created_reply["event"]["status"], "queued");

    // Idempotent replay returns 202 and the identical task_id without advancing revision.
    let (replay_code, replay_reply) = runner
        .service
        .dispatch(WorkDestination::Submit, submit_req, submit_cmd, None)
        .expect("idempotent replay submit");
    assert_eq!(replay_code, 202);
    assert_eq!(
        replay_reply["event"]["task_id"].as_str(),
        Some(task_id.to_string().as_str())
    );
    assert_eq!(replay_reply["event"]["revision"].as_i64(), Some(1));

    // Verify JetStream outbox relay (`forge_event_relay`) observes, confirms, and prunes wakeup.
    let outbox = PgOutbox::new(relay_pg.clone());
    PgDeliveryAlerts(PgOutbox::new(relay_pg.clone()))
        .check_ready()
        .expect("delivery alerts storage ready");
    let OutboxResponse::Pending(pending_events) = outbox
        .execute(OutboxRequest::Pending { limit: 16 })
        .expect("poll pending outbox events")
    else {
        panic!("expected OutboxResponse::Pending");
    };
    let task_wakeup = pending_events
        .iter()
        .find(|ev| {
            matches!(
                &ev.kind,
                DeliveryKind::TaskDispatch { task_id: id, .. } if *id == task_id
            )
        })
        .expect("submitted task wakeup present in outbox");
    assert_eq!(
        outbox
            .execute(OutboxRequest::Confirm {
                event_id: task_wakeup.event_id,
                receipt: BrokerPublishReceipt {
                    stream: "FORGE_TASKS".into(),
                    sequence: 1,
                },
            })
            .expect("confirm outbox wakeup"),
        OutboxResponse::Confirmed
    );
    let OutboxResponse::Pruned(pruned) = outbox
        .execute(OutboxRequest::PruneConfirmed { limit: 16 })
        .expect("prune confirmed outbox wakeup")
    else {
        panic!("expected OutboxResponse::Pruned");
    };
    assert!(pruned >= 1);

    // Worker advertises, claims, renews heartbeat, checkpoints, and publishes attempt 1.
    let mut worker = WorkerApi::new(PgSession::connect(worker_pg.clone()).unwrap());
    let mut reconciler = ReconcilerApi::new(PgSession::connect(reconciler_pg.clone()).unwrap());
    let worker_incarnation = Uuid::new_v4();
    let policy_digest = work_cfg
        .resolve_recipe("grok-primary", "implement")
        .unwrap()
        .policy_digest
        .unwrap();
    worker
        .advertise(
            "rc-smoke-worker",
            worker_incarnation,
            &[AdvertisedProject {
                alias: "homelab".into(),
                base_revision: Some(base_rev.clone()),
            }],
            &[AdvertisedProfile {
                alias: "grok-primary".into(),
                backend: "grok".into(),
                model: "fixture".into(),
                modes: vec!["plan".into(), "implement".into()],
            }],
            &policy_digest,
        )
        .expect("advertise worker");

    let attempt1 = worker
        .claim(
            "rc-smoke-worker",
            worker_incarnation,
            &["grok-primary".into()],
        )
        .expect("claim queued implement task")
        .expect("acquired attempt 1 lease");
    assert_eq!(attempt1.task_id, task_id.to_string());
    assert!(worker.renew(&attempt1).expect("renew active lease"));
    assert!(!worker.cancellation_requested(&attempt1).unwrap());
    worker
        .report_progress(&attempt1, 1, "gate", "Running SQL and saga smoke checks")
        .expect("report attempt progress");
    worker
        .checkpoint(&attempt1, "Completed initial implementation pass")
        .expect("record attempt checkpoint");

    let (_, receipt1) = publish_and_reconcile(
        &mut worker,
        &mut reconciler,
        &attempt1,
        "Initial candidate implementation before peer review feedback.",
        &"1".repeat(64),
    );
    let review1_id_str = worker
        .queue_review(&attempt1, receipt1)
        .expect("queue review 1")
        .expect("review 1 UUID");
    let review1_id = Uuid::parse_str(&review1_id_str).unwrap();

    // Reviewer claims review 1, renews lease, and finishes with an open source finding.
    let pub_store = PgPublicationStore::new(reconciler_pg.clone());
    let rev_store = PgReviewStore::new(DatabaseSessionFactory::new(reconciler_pg.clone()));
    let review1_job = pub_store
        .review_claim("rc-smoke-reviewer")
        .expect("claim review 1")
        .expect("review 1 lease payload");
    assert_eq!(review1_job["review_id"], review1_id_str);
    assert!(rev_store.review_renew(&review1_job).expect("renew review 1"));

    let candidate1 = "b".repeat(40);
    let finding = json!({
        "finding_id": "rc-finding-1",
        "category": "source",
        "summary": "Add missing fail-closed assertion on empty socket host",
        "path": "src/rust/runtime/forge-postgres/tests/rc_external_sql_and_saga.rs",
        "status": "open"
    });
    let review1_receipt = rev_store
        .review_finish(
            &review1_job,
            &json!({
                "disposition": "awaiting_review",
                "candidate_commit": candidate1,
                "gate_manifest_sha256": "e".repeat(64),
                "findings": [finding],
                "verification": {
                    "checks_passed": true,
                    "cleanup_confirmed": true,
                    "integration_base": base_rev,
                    "candidate_workspace_digest": "1".repeat(64),
                    "toolchain": "rust-1.97.1",
                    "checks": [{
                        "check_id": "cargo-test",
                        "status": "passed",
                        "head_sha": candidate1
                    }]
                },
                "summary": "One actionable finding requires repair"
            }),
        )
        .expect("finish review 1");
    assert_eq!(review1_receipt["status"], "awaiting_review");

    // Read current revision via WorkDestination::Get, then issue ReviewDecide = "repair".
    let rev_before_repair = runner
        .service
        .dispatch(
            WorkDestination::Get,
            "rc-get-1",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id,
            },
            Some(1),
        )
        .unwrap()
        .1["event"]["task"]["revision"]
        .as_i64()
        .unwrap();

    let repair_decide_cmd = decode(
        WorkDestination::ReviewDecide,
        "rc-rev-decide-1",
        &json!({
            "kind": "work_review_decide",
            "request_id": "rc-rev-decide-1",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": rev_before_repair,
            "idempotency_key": "rc-decide-repair-1",
            "note": "Schedule repair task to address rc-finding-1",
            "review_id": review1_id.to_string(),
            "decision": "repair",
            "agent_profile": "grok-primary",
            "findings": [finding]
        }),
    )
    .unwrap();
    let (repair_code, repair_reply) = runner
        .service
        .dispatch(
            WorkDestination::ReviewDecide,
            "rc-rev-decide-1",
            repair_decide_cmd,
            None,
        )
        .expect("dispatch review_decide repair");
    assert_eq!(repair_code, 202);
    let repair_task_id = Uuid::parse_str(
        repair_reply["event"]["repair_task_id"]
            .as_str()
            .expect("scheduled repair_task_id"),
    )
    .unwrap();

    // Claim scheduled repair attempt, publish fix, reconcile, run review 2, and approve.
    let attempt2 = worker
        .claim(
            "rc-smoke-worker",
            worker_incarnation,
            &["grok-primary".into()],
        )
        .expect("claim repair attempt 2")
        .expect("acquired attempt 2 lease");
    assert_eq!(attempt2.task_id, repair_task_id.to_string());
    assert_ne!(attempt2.attempt_id, attempt1.attempt_id);

    let (_, receipt2) = publish_and_reconcile(
        &mut worker,
        &mut reconciler,
        &attempt2,
        "Repaired candidate implementation resolving rc-finding-1.",
        &"2".repeat(64),
    );
    let review2_id_str = worker
        .queue_review(&attempt2, receipt2)
        .expect("queue review 2")
        .expect("review 2 UUID");

    let review2_job = pub_store
        .review_claim("rc-smoke-reviewer")
        .expect("claim review 2")
        .expect("review 2 lease");
    assert_eq!(review2_job["review_id"], review2_id_str);
    let candidate2 = "c".repeat(40);
    rev_store
        .review_finish(
            &review2_job,
            &json!({
                "disposition": "awaiting_review",
                "candidate_commit": candidate2,
                "gate_manifest_sha256": "f".repeat(64),
                "findings": [],
                "verification": {
                    "checks_passed": true,
                    "cleanup_confirmed": true,
                    "integration_base": base_rev,
                    "candidate_workspace_digest": "2".repeat(64),
                    "toolchain": "rust-1.97.1",
                    "checks": [{
                        "check_id": "cargo-test",
                        "status": "passed",
                        "head_sha": candidate2
                    }]
                },
                "summary": "All findings verified and clean"
            }),
        )
        .expect("finish review 2");

    let rev_before_approve = runner
        .service
        .dispatch(
            WorkDestination::Get,
            "rc-get-2",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: repair_task_id,
            },
            Some(1),
        )
        .unwrap()
        .1["event"]["task"]["revision"]
        .as_i64()
        .unwrap();

    let approve_cmd = decode(
        WorkDestination::ReviewDecide,
        "rc-rev-decide-2",
        &json!({
            "kind": "work_review_decide",
            "request_id": "rc-rev-decide-2",
            "project_alias": "homelab",
            "task_id": repair_task_id.to_string(),
            "expected_revision": rev_before_approve,
            "idempotency_key": "rc-decide-approve-2",
            "note": "Approved for publication after clean repair",
            "review_id": review2_id_str,
            "decision": "approve",
            "agent_profile": "grok-primary",
            "findings": [],
            "verified_finding_ids": []
        }),
    )
    .unwrap();
    let (approve_code, approve_reply) = runner
        .service
        .dispatch(
            WorkDestination::ReviewDecide,
            "rc-rev-decide-2",
            approve_cmd,
            None,
        )
        .expect("dispatch review_decide approve");
    assert_eq!(approve_code, 202);
    assert_eq!(approve_reply["event"]["review_id"], review2_id_str);

    // Confirm approval queued a real publication job claimable by `forge_coding_reconciler`.
    let pub_job = pub_store
        .publication_claim("rc-smoke-publisher")
        .expect("claim queued publication")
        .expect("publication job for approved review");
    assert_eq!(pub_job["task_id"], repair_task_id.to_string());

    // Read event timeline and chunked result readback via WorkApiService.
    let (_, events_reply) = runner
        .service
        .dispatch(
            WorkDestination::Events,
            "rc-events-1",
            WorkCommand::Events {
                project_alias: "homelab".into(),
                task_id: repair_task_id,
                after_sequence: 0,
                limit: 100,
            },
            None,
        )
        .expect("list repair task events");
    let event_items = events_reply["event"]["events"].as_array().unwrap();
    assert!(
        event_items.len() >= 3,
        "expected repair task submit/claim/publish event trail"
    );

    let (_, result_reply) = runner
        .service
        .dispatch(
            WorkDestination::Result,
            "rc-result-2",
            WorkCommand::Result {
                project_alias: "homelab".into(),
                task_id: repair_task_id,
                attempt_id: attempt2.attempt_id,
                cursor: None,
                limit_bytes: 4096,
            },
            None,
        )
        .expect("read attempt 2 result chunks");
    assert!(result_reply["event"]["content"]
        .as_str()
        .unwrap_or_default()
        .contains("resolving rc-finding-1"));

    // --- Flow B: Mid-Flight Operator Cancel, Stop Proof & Reconciliation Settlement ---
    let cancel_submit = decode(
        WorkDestination::Submit,
        "rc-submit-cancel",
        &json!({
            "kind": "work_submit",
            "request_id": "rc-submit-cancel",
            "project_alias": "homelab",
            "base_revision": base_rev,
            "mode": "plan",
            "agent_profile": "grok-primary",
            "prompt": "Draft plan that operator cancels while running",
            "acceptance_criteria": "Cancellation signal reaches active worker lease",
            "idempotency_key": "rc-saga-cancel-submit-1",
            "auto_repair": false
        }),
    )
    .unwrap();
    let (_, cancel_created) = runner
        .service
        .dispatch(
            WorkDestination::Submit,
            "rc-submit-cancel",
            cancel_submit,
            None,
        )
        .expect("submit plan task for cancellation flow");
    let cancel_task_id =
        Uuid::parse_str(cancel_created["event"]["task_id"].as_str().unwrap()).unwrap();

    let cancel_claim = worker
        .claim(
            "rc-smoke-worker",
            worker_incarnation,
            &["grok-primary".into()],
        )
        .expect("claim plan task")
        .expect("plan task lease");
    assert_eq!(cancel_claim.task_id, cancel_task_id.to_string());

    let running_rev = runner
        .service
        .dispatch(
            WorkDestination::Get,
            "rc-get-cancel",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: cancel_task_id,
            },
            Some(1),
        )
        .unwrap()
        .1["event"]["task"]["revision"]
        .as_i64()
        .unwrap();

    let cancel_cmd = decode(
        WorkDestination::Cancel,
        "rc-cancel-1",
        &json!({
            "kind": "work_cancel",
            "request_id": "rc-cancel-1",
            "project_alias": "homelab",
            "task_id": cancel_task_id.to_string(),
            "expected_revision": running_rev,
            "idempotency_key": "rc-cancel-key-1"
        }),
    )
    .unwrap();
    let (cancel_code, cancel_reply) = runner
        .service
        .dispatch(WorkDestination::Cancel, "rc-cancel-1", cancel_cmd, None)
        .expect("cancel active plan task");
    assert_eq!(cancel_code, 200);
    assert_eq!(cancel_reply["event"]["status"], "cancel_requested");
    assert!(worker.cancellation_requested(&cancel_claim).unwrap());

    worker
        .record_stop(
            &cancel_claim,
            &stopped_proof(&cancel_claim),
            "Stopped cleanly after operator cancel",
            "cancelled",
        )
        .expect("record worker stop after cancel");
    let cancel_lease = reconciler
        .pending_reconciliations(64)
        .expect("list pending reconciliations after cancel")
        .into_iter()
        .find(|entry| entry.attempt_id == cancel_claim.attempt_id)
        .expect("reconciliation lease for cancelled attempt");
    reconciler
        .reconcile(
            &cancel_lease,
            &"3".repeat(64),
            &stopped_proof(&cancel_claim),
        )
        .expect("reconcile cancelled attempt");

    let final_cancel_status = runner
        .service
        .dispatch(
            WorkDestination::Get,
            "rc-get-cancelled",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: cancel_task_id,
            },
            Some(1),
        )
        .unwrap()
        .1["event"]["task"]["status"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(final_cancel_status, "cancelled");

    // --- Flow C: `forge_kernel` (Migration 0083) End-to-End FSM & Outbox Saga ---
    run_kernel_fsm_saga(&worker_pg, &relay_pg, &saga_owner);
}

#[test]
fn rc_smoke_target_parses_socket_env_and_rejects_invalid_inputs_fail_closed() {
    assert_eq!(RcSmokeTarget::from_map(&BTreeMap::new()), Ok(None));

    let missing_host = BTreeMap::from([("FORGE_RC_SMOKE".into(), "1".into())]);
    assert!(RcSmokeTarget::from_map(&missing_host).is_err());

    let tcp_host = BTreeMap::from([
        ("FORGE_RC_SMOKE".into(), "1".into()),
        ("FORGE_RC_PG_HOST".into(), "127.0.0.1".into()),
    ]);
    assert!(
        RcSmokeTarget::from_map(&tcp_host).is_err(),
        "air-gapped embedded sidecar target must reject non-socket TCP hosts"
    );

    let bad_flag = BTreeMap::from([("FORGE_RC_SMOKE".into(), "maybe".into())]);
    assert!(RcSmokeTarget::from_map(&bad_flag).is_err());

    let valid = BTreeMap::from([
        ("FORGE_RC_SMOKE".into(), "1".into()),
        ("FORGE_RC_PG_HOST".into(), "/run/postgresql".into()),
        ("FORGE_RC_PG_PORT".into(), "5432".into()),
        ("FORGE_RC_PG_DBNAME".into(), "forge_agent".into()),
        ("FORGE_RC_OWNER".into(), "rc-smoke-unit".into()),
    ]);
    let target = RcSmokeTarget::from_map(&valid).unwrap().unwrap();
    assert_eq!(target.socket_dir, "/run/postgresql");
    assert_eq!(target.port, 5432);
    assert_eq!(target.dbname, "forge_agent");
    assert_eq!(target.owner, "rc-smoke-unit");

    // Connecting to a nonexistent socket directory fails closed with AdapterError (never skips).
    let unreachable = RcSmokeTarget {
        socket_dir: format!("/tmp/forge-rc-missing-{}", Uuid::new_v4().simple()),
        ..target
    };
    let outcome = PgSession::connect(unreachable.role_config("forge_agent", "rc-smoke-unit"))
        .and_then(|mut session| session.call_text("SELECT current_user::text", &[]));
    assert!(
        outcome.is_err(),
        "unreachable embedded socket must fail closed immediately"
    );
}

#[test]
fn rc_external_01_sql_catalog_acls_and_rls_boundaries() {
    let Some(target) = RcSmokeTarget::from_env_fail_closed() else {
        return;
    };
    run_sql_catalog_acls_and_rls_smoke(&target);
}

#[test]
fn rc_external_02_coding_review_repair_outbox_and_cancel_sagas() {
    let Some(target) = RcSmokeTarget::from_env_fail_closed() else {
        return;
    };
    run_read_write_sagas_smoke(&target);
}

#[cfg(feature = "pg-fixture")]
#[test]
fn rc_external_suite_passes_against_local_disposable_pg16_cluster() {
    if std::env::var("FORGE_RC_SMOKE").ok().as_deref() == Some("1") {
        return;
    }
    if !forge_postgres::pg_fixture::pg16_available() {
        return;
    }
    let cluster = forge_postgres::pg_fixture::DisposablePostgresCluster::start()
        .expect("start disposable PG16 cluster");
    let target = RcSmokeTarget {
        socket_dir: cluster.root.to_string_lossy().into_owned(),
        port: 5432,
        dbname: "forge_agent".into(),
        owner: "rc-local-fixture".into(),
    };
    run_sql_catalog_acls_and_rls_smoke(&target);
    run_read_write_sagas_smoke(&target);
}
