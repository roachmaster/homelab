//! End-to-end PostgreSQL 16 integration tests for Slice 2 single-transaction dual-write
//! across `create_work_service` (coding admission/control), `PgKernelOutbox` + `OutboxRelay`,
//! `WorkerApi`, `PgPublicationStore` (`review_claim`), `PgReviewStore` (`review_finish`), and
//! `PgKernelStore`.

#![cfg(feature = "test-support")]

use chrono::{SecondsFormat, Utc};
use forge_core::io_client::IoClient;
use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::publication_store_adapter::PgPublicationStore;
use forge_postgres::review_store::PgReviewStore;
use forge_postgres::runner_composition::create_work_service;
use forge_postgres::{
    AdvertisedProfile, AdvertisedProject, PgConfig, PgKernelOutbox, PgKernelStore, PgSession,
    ReconcilerApi, ResultManifest, StopProof, WorkerApi,
};
use forge_work::canonical::sha256_hex;
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt,
};
use forge_work::kernel::{
    KernelStoreRequest, KernelStoreResponse, LifecycleKind, NodeRole, OrchestrationStatus,
    VisibilityBoundary,
};
use forge_work::publication::publication::PublicationClaimPort;
use forge_work::work_api::{decode, WorkDestination};
use forge_work::work_config::parse_work_config;
use forge_work::worker::policy::{policy_digest, POLICY_ID};
use forge_work::worker::review_ports::ReviewStorePort;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct FakeBroker {
    published: Arc<Mutex<Vec<DeliveryEvent>>>,
    seq: Arc<AtomicU64>,
}

impl IoClient for FakeBroker {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        let stream = event.stream().to_string();
        self.published.lock().unwrap().push(event);
        let next = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(PublishReceipt {
            stream,
            sequence: next,
        })
    }
}

#[test]
fn coding_worker_review_and_kernel_outbox_relay_dual_write_atomically_on_pg16() {
    if !pg16_available() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let host = cluster.root.to_string_lossy().into_owned();

    let work_cfg = parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            }
        }
    }))
    .unwrap();

    runtime
        .block_on(cluster.grant_worker(
            owner,
            "homelab",
            "codex-author",
            &["implement"],
            "forge_coding_worker",
        ))
        .unwrap();

    let agent_pg = PgConfig {
        host: host.clone(),
        user: "forge_agent".into(),
        ..PgConfig::new(owner)
    };
    let worker_pg = PgConfig {
        host: host.clone(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new(owner)
    };
    let reconciler_pg = PgConfig {
        host: host.clone(),
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new(owner)
    };
    let relay_pg = PgConfig {
        host,
        user: "forge_event_relay".into(),
        ..PgConfig::new(owner)
    };

    let runner = create_work_service(&work_cfg, &agent_pg).unwrap();
    let kernel_reader = PgKernelStore::new(agent_pg, VisibilityBoundary::Internal);
    let broker = FakeBroker::default();
    let kernel_relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), broker.clone());

    // 1. Submit an `implement` coding task through WorkApiService -> dual-writes orchestrations,
    //    sub_events (seq=1), artifacts (prompt/criteria), and outbox (`Nats-Msg-Id == receipt_id`).
    let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9";
    let submit_cmd = decode(
        WorkDestination::Submit,
        "req-slice2-1",
        &json!({
            "kind": "work_submit",
            "request_id": "req-slice2-1",
            "project_alias": "homelab",
            "base_revision": base_rev,
            "mode": "implement",
            "agent_profile": "codex-author",
            "prompt": "Wire Slice 2 dual-write onto PgKernelStore",
            "acceptance_criteria": "All kernel and legacy rows stay consistent",
            "idempotency_key": "slice2-submit-1"
        }),
    )
    .unwrap();
    let (_, submit_resp) = runner
        .service
        .dispatch(WorkDestination::Submit, "req-slice2-1", submit_cmd, None)
        .unwrap();
    let task_id: Uuid = submit_resp["event"]["task_id"]
        .as_str()
        .or_else(|| submit_resp["event"]["task"]["task_id"].as_str())
        .unwrap()
        .parse()
        .unwrap();

    // OutboxRelay drains the FORGE_TASKS wakeup via PgKernelOutbox and prunes the confirmed row.
    assert_eq!(kernel_relay.run_once(16).unwrap(), 1);
    assert_eq!(kernel_relay.prune_confirmed(16).unwrap(), 1);
    {
        let sent = broker.published.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].kind,
            DeliveryKind::TaskDispatch {
                task_id,
                profile: "codex-author".into(),
            }
        );
    }

    // 2. Worker advertises, claims, renews, checkpoints, appends result, and publishes.
    let mut worker = WorkerApi::new(PgSession::connect(worker_pg).unwrap());
    let incarnation = Uuid::new_v4();
    worker
        .advertise(
            "worker-1",
            incarnation,
            &[AdvertisedProject {
                alias: "homelab".into(),
                base_revision: Some(base_rev.into()),
            }],
            &[AdvertisedProfile {
                alias: "codex-author".into(),
                backend: "codex".into(),
                model: "gpt-5".into(),
                modes: vec!["implement".into()],
            }],
            &policy_digest(POLICY_ID).unwrap(),
        )
        .unwrap();

    let claim = worker
        .claim("worker-1", incarnation, &["codex-author".to_string()])
        .unwrap()
        .expect("worker must claim submitted task");
    assert_eq!(claim.task_id, task_id.to_string());
    assert!(worker.renew(&claim).unwrap());
    worker
        .checkpoint(&claim, "Implemented kernel_dual_write hooks")
        .unwrap();
    let result_body = "{\"summary\":\"Slice 2 complete\"}";
    let result_sha = sha256_hex(result_body.as_bytes());
    worker.append_result(&claim, 0, result_body).unwrap();
    let stop_proof = StopProof {
        unit_name: claim.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true),
    };
    let pub_receipt = worker
        .publish(
            &claim,
            "awaiting_review",
            Some(&ResultManifest {
                sha256: result_sha,
                byte_count: result_body.len() as i64,
                chunk_count: 1,
            }),
            Some(json!({
                "input_tokens": 1800,
                "output_tokens": 650,
                "latency_ms": 3100,
                "model": "gpt-5"
            })),
            "Candidate published for review",
            &stop_proof,
            None,
        )
        .unwrap()
        .expect("publish receipt");
    assert_eq!(pub_receipt.status, "awaiting_review");

    // 3. Reconcile stopped attempt, queue child review, claim review, and finish review.
    let mut reconciler = ReconcilerApi::new(PgSession::connect(reconciler_pg.clone()).unwrap());
    let rec_lease = reconciler
        .pending_reconciliations(64)
        .unwrap()
        .into_iter()
        .find(|lease| lease.attempt_id == claim.attempt_id)
        .expect("pending reconciliation");
    let rec_receipt_id: Uuid = reconciler
        .reconcile(&rec_lease, &"e".repeat(64), &stop_proof)
        .unwrap()
        .parse()
        .unwrap();

    let review_id_str = worker
        .queue_review(&claim, rec_receipt_id)
        .unwrap()
        .expect("review queued");
    let review_id: Uuid = review_id_str.parse().unwrap();

    let pub_store = PgPublicationStore::new(reconciler_pg.clone());
    let review_job = pub_store
        .review_claim("reconciler-1")
        .unwrap()
        .expect("claimed review job");
    assert_eq!(
        review_job["review_id"].as_str(),
        Some(review_id_str.as_str())
    );

    let rev_store = PgReviewStore::new(DatabaseSessionFactory::new(reconciler_pg));
    assert!(rev_store.review_renew(&review_job).unwrap());
    let fin_receipt = rev_store
        .review_finish(
            &review_job,
            &json!({
                "disposition": "awaiting_review",
                "cleanup_confirmed": true,
                "candidate_commit": "1".repeat(40),
                "gate_manifest_sha256": "2".repeat(64),
                "summary": "All verification gates passed",
                "findings": [],
                "verification": {
                    "checks_passed": true,
                    "cleanup_confirmed": true
                }
            }),
        )
        .unwrap();
    assert_eq!(
        fin_receipt["review_id"].as_str(),
        Some(review_id_str.as_str())
    );

    // 4. Verify parent CodingTask timeline + child PeerReview timeline in forge_kernel!
    let KernelStoreResponse::Timeline {
        head: parent_head,
        events: parent_events,
    } = kernel_reader
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: task_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected parent Timeline");
    };
    assert_eq!(parent_head.lifecycle_kind, LifecycleKind::CodingTask);
    assert_eq!(parent_head.status, OrchestrationStatus::Blocked);
    assert_eq!(parent_events.len(), 4);
    assert_eq!(parent_events[0].node_role, NodeRole::Starting);
    assert_eq!(parent_events[1].node_kind, "stage.leased");
    assert_eq!(parent_events[2].node_kind, "stage.checkpoint");
    assert_eq!(parent_events[3].node_kind, "stage.blocked");

    let KernelStoreResponse::Children(children) = kernel_reader
        .execute(KernelStoreRequest::ListChildren {
            parent_correlation_id: task_id,
        })
        .unwrap()
    else {
        panic!("expected Children");
    };
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].correlation_id, review_id);
    assert_eq!(children[0].lifecycle_kind, LifecycleKind::PeerReview);
    assert_eq!(children[0].status, OrchestrationStatus::Succeeded);

    // 5. Cancel task via WorkApiService and verify kernel transitions atomically to Cancelled.
    let cancel_cmd = decode(
        WorkDestination::Cancel,
        "req-slice2-cancel",
        &json!({
            "kind": "work_cancel",
            "request_id": "req-slice2-cancel",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": pub_receipt.revision,
            "idempotency_key": "slice2-cancel-1"
        }),
    )
    .unwrap();
    runner
        .service
        .dispatch(
            WorkDestination::Cancel,
            "req-slice2-cancel",
            cancel_cmd,
            None,
        )
        .unwrap();

    let KernelStoreResponse::Timeline {
        head: cancelled_head,
        events: final_events,
    } = kernel_reader
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: task_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected cancelled Timeline");
    };
    assert_eq!(cancelled_head.status, OrchestrationStatus::Cancelled);
    assert_eq!(final_events.last().unwrap().node_role, NodeRole::Terminal);
}

#[test]
fn pre_slice2_external_task_review_claim_and_retired_profile_are_visible_to_external_timeline_on_pg16(
) {
    if !pg16_available() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let host = cluster.root.to_string_lossy().into_owned();

    // Current catalog only has internal codex-author; historical `retired-muse-v1` is absent.
    let work_cfg = parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            }
        }
    }))
    .unwrap();

    let agent_pg = PgConfig {
        host: host.clone(),
        user: "forge_agent".into(),
        ..PgConfig::new(owner)
    };
    let reconciler_pg = PgConfig {
        host,
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new(owner)
    };
    let runner = create_work_service(&work_cfg, &agent_pg).unwrap();
    let external_reader = PgKernelStore::new(agent_pg, VisibilityBoundary::External);

    let ext_recipe = json!({
        "version": 2,
        "backend": "muse",
        "model": "external-runner",
        "resource_profile": "forge-external-db-v2",
        "mode": "implement"
    });
    let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9";
    let digest = "a".repeat(64);
    let task_review_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let task_cancel_id = Uuid::new_v4();

    // Seed pre-Slice-2 legacy rows directly into forge_agent.* with ZERO forge_kernel.orchestrations rows.
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        // 1. Pre-Slice-2 external task whose first kernel touch is native review_claim.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required, latest_attempt_id \
                 ) VALUES ($1, 'homelab', $2, $2, 'legacy-ext-rev', $3, $4, 'implement', \
                           'retired-muse-v1', 'Legacy external task', 'Visible externally', \
                           $5, $3, 'awaiting_review', 2, true, $6)",
                &[&owner, &task_review_id, &digest, &base_rev, &ext_recipe, &attempt_id],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_attempts ( \
                    owner_id, project_alias, task_id, attempt_id, attempt_no, attempt_token, \
                    agent_profile, pinned_recipe, recipe_digest, worker_role, worker_id, \
                    worker_incarnation, unit_name, phase, reservation_active, lease_expires_at, \
                    deadline_at, published_at, result_sha256 \
                 ) VALUES ($1, 'homelab', $2, $3, 1, $4, 'retired-muse-v1', $5, $6, \
                           'forge_coding_worker', 'ext-w1', $4, 'unit-legacy-ext', 'stopped', \
                           false, NULL, clock_timestamp() + interval '1 hour', clock_timestamp(), $6)",
                &[&owner, &task_review_id, &attempt_id, &Uuid::new_v4(), &ext_recipe, &digest],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_reconciliation_receipts ( \
                    receipt_id, owner_id, project_alias, task_id, attempt_id, task_revision, \
                    workspace_digest, stop_proof \
                 ) VALUES ($1, $2, 'homelab', $3, $4, 2, $5, '{}'::jsonb)",
                &[&receipt_id, &owner, &task_review_id, &attempt_id, &digest],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_reviews ( \
                    review_id, owner_id, project_alias, task_id, attempt_id, \
                    reconciliation_receipt_id, base_revision, workspace_digest, \
                    parent_result_sha256, source_revision, review_no, round, status \
                 ) VALUES ($1, $2, 'homelab', $3, $4, $5, $6, $7, $7, 2, 1, 0, 'pending')",
                &[
                    &review_id,
                    &owner,
                    &task_review_id,
                    &attempt_id,
                    &receipt_id,
                    &base_rev,
                    &digest,
                ],
            )
            .await
            .unwrap();

        // 2. Pre-Slice-2 external task with retired profile whose first touch is WorkDestination::Cancel.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required \
                 ) VALUES ($1, 'homelab', $2, $2, 'legacy-ext-cancel', $3, $4, 'implement', \
                           'retired-muse-v1', 'Legacy retired task', 'Visible externally', \
                           $5, $3, 'queued', 1, true)",
                &[&owner, &task_cancel_id, &digest, &base_rev, &ext_recipe],
            )
            .await
            .unwrap();
    });

    // First touch via native review_claim -> parent and child must be visible to external reader!
    let pub_store = PgPublicationStore::new(reconciler_pg);
    let claimed_job = pub_store
        .review_claim("reconciler-ext-1")
        .unwrap()
        .expect("review_claim must claim pre-Slice-2 external review");
    assert_eq!(
        claimed_job["review_id"].as_str(),
        Some(review_id.to_string().as_str())
    );

    let KernelStoreResponse::Timeline {
        head: ext_parent, ..
    } = external_reader
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: task_review_id,
            after_seq: 0,
        })
        .expect("external reader must observe pre-Slice-2 external parent seeded via review_claim")
    else {
        panic!("expected Timeline");
    };
    assert_eq!(ext_parent.visibility_boundary, VisibilityBoundary::External);

    let KernelStoreResponse::Timeline {
        head: ext_review, ..
    } = external_reader
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: review_id,
            after_seq: 0,
        })
        .expect("external reader must observe child PeerReview seeded via review_claim")
    else {
        panic!("expected Timeline");
    };
    assert_eq!(ext_review.visibility_boundary, VisibilityBoundary::External);

    // First touch via Cancel on retired profile -> must be visible to external reader!
    let cancel_cmd = decode(
        WorkDestination::Cancel,
        "req-pg16-retired-cancel",
        &json!({
            "kind": "work_cancel",
            "request_id": "req-pg16-retired-cancel",
            "project_alias": "homelab",
            "task_id": task_cancel_id.to_string(),
            "expected_revision": 1,
            "idempotency_key": "pg16-retired-cancel-1"
        }),
    )
    .unwrap();
    runner
        .service
        .dispatch(
            WorkDestination::Cancel,
            "req-pg16-retired-cancel",
            cancel_cmd,
            None,
        )
        .unwrap();

    let KernelStoreResponse::Timeline {
        head: ext_cancelled,
        ..
    } = external_reader
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: task_cancel_id,
            after_seq: 0,
        })
        .expect("external reader must observe retired-profile task seeded via Cancel")
    else {
        panic!("expected Timeline");
    };
    assert_eq!(
        ext_cancelled.visibility_boundary,
        VisibilityBoundary::External
    );
    assert_eq!(ext_cancelled.status, OrchestrationStatus::Cancelled);
}

#[test]
fn round2_item_a_contrary_internal_alias_cannot_suppress_pinned_external_classification_on_pg16() {
    if !pg16_available() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let host = cluster.root.to_string_lossy().into_owned();

    // Today's catalog maps `codex-author` to INTERNAL settings.
    let work_cfg = parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            }
        }
    }))
    .unwrap();

    let agent_pg = PgConfig {
        host: host.clone(),
        user: "forge_agent".into(),
        ..PgConfig::new(owner)
    };
    let reconciler_pg = PgConfig {
        host,
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new(owner)
    };
    let runner = create_work_service(&work_cfg, &agent_pg).unwrap();
    let external_reader = PgKernelStore::new(agent_pg, VisibilityBoundary::External);

    let ext_recipe = json!({
        "version": 2,
        "backend": "muse",
        "model": "external-runner",
        "resource_profile": "forge-external-db-v2",
        "mode": "implement"
    });
    let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9";
    let digest = "b".repeat(64);
    let task_first_insert = Uuid::new_v4();
    let task_misseeded = Uuid::new_v4();
    let misseeded_review = Uuid::new_v4();
    let task_review_first = Uuid::new_v4();
    let attempt_review_first = Uuid::new_v4();
    let receipt_review_first = Uuid::new_v4();
    let review_first_id = Uuid::new_v4();

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        // 1. First-insert with contrary internal alias (`codex-author`), pinned external recipe.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2a-first-insert', $3, $4, 'implement', \
                           'codex-author', 'Historically external', 'Visible externally', \
                           $5, $3, 'queued', 1, true)",
                &[&owner, &task_first_insert, &digest, &base_rev, &ext_recipe],
            )
            .await
            .unwrap();

        // 2. Mis-seeded head (internal, seeded=true) + child review, final touch is Cancel with contrary internal alias.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2a-misseeded', $3, $4, 'implement', \
                           'codex-author', 'Historically external misseeded', 'Visible externally', \
                           $5, $3, 'queued', 1, true)",
                &[&owner, &task_misseeded, &digest, &base_rev, &ext_recipe],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.orchestrations ( \
                    correlation_id, owner_id, project_alias, lifecycle_kind, visibility_boundary, \
                    current_stage, status, assigned_queue, version, last_seq, overview \
                 ) VALUES ($1, $2, 'homelab', 'coding_task', 'internal', 'implement', 'queued', \
                           'coding.codex-author', 1, 1, '{\"seeded\": true}'::jsonb)",
                &[&task_misseeded, &owner],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                    idempotency_key, payload \
                 ) VALUES ($1, 1, $2, 'starting', 'lifecycle.started', 'coding.seeded', 'system', \
                           'seed_start_r2a', '{\"kind\":\"lifecycle.started\",\"title\":\"Seeded\",\"metadata\":{}}'::jsonb)",
                &[&task_misseeded, &Uuid::new_v4()],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.orchestrations ( \
                    correlation_id, parent_correlation_id, owner_id, project_alias, lifecycle_kind, \
                    visibility_boundary, current_stage, status, assigned_queue, version, last_seq, overview \
                 ) VALUES ($1, $2, $3, 'homelab', 'peer_review', 'internal', 'local', 'queued', \
                           'review.verify', 1, 1, '{}'::jsonb)",
                &[&misseeded_review, &task_misseeded, &owner],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                    idempotency_key, payload \
                 ) VALUES ($1, 1, $2, 'starting', 'lifecycle.started', 'review.queued', 'system', \
                           'seed_rev_r2a', '{\"kind\":\"lifecycle.started\",\"title\":\"Review\",\"metadata\":{}}'::jsonb)",
                &[&misseeded_review, &Uuid::new_v4()],
            )
            .await
            .unwrap();

        // 3. Review-claim first touch on historical external task with contrary alias.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required, latest_attempt_id \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2a-rev-first', $3, $4, 'implement', \
                           'codex-author', 'Historically external review', 'Visible externally', \
                           $5, $3, 'awaiting_review', 2, true, $6)",
                &[&owner, &task_review_first, &digest, &base_rev, &ext_recipe, &attempt_review_first],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_attempts ( \
                    owner_id, project_alias, task_id, attempt_id, attempt_no, attempt_token, \
                    agent_profile, pinned_recipe, recipe_digest, worker_role, worker_id, \
                    worker_incarnation, unit_name, phase, reservation_active, lease_expires_at, \
                    deadline_at, published_at, result_sha256 \
                 ) VALUES ($1, 'homelab', $2, $3, 1, $4, 'codex-author', $5, $6, \
                           'forge_coding_worker', 'ext-w2', $4, 'unit-r2a-rev', 'stopped', \
                           false, NULL, clock_timestamp() + interval '1 hour', clock_timestamp(), $6)",
                &[&owner, &task_review_first, &attempt_review_first, &Uuid::new_v4(), &ext_recipe, &digest],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_reconciliation_receipts ( \
                    receipt_id, owner_id, project_alias, task_id, attempt_id, task_revision, \
                    workspace_digest, stop_proof \
                 ) VALUES ($1, $2, 'homelab', $3, $4, 2, $5, '{}'::jsonb)",
                &[&receipt_review_first, &owner, &task_review_first, &attempt_review_first, &digest],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_reviews ( \
                    review_id, owner_id, project_alias, task_id, attempt_id, \
                    reconciliation_receipt_id, base_revision, workspace_digest, \
                    parent_result_sha256, source_revision, review_no, round, status \
                 ) VALUES ($1, $2, 'homelab', $3, $4, $5, $6, $7, $7, 2, 1, 0, 'pending')",
                &[
                    &review_first_id,
                    &owner,
                    &task_review_first,
                    &attempt_review_first,
                    &receipt_review_first,
                    &base_rev,
                    &digest,
                ],
            )
            .await
            .unwrap();
    });

    // Execute Cancel for cases 1 & 2, and review_claim for case 3.
    for (req_id, tid, idem) in [
        ("req-r2a-1", task_first_insert, "r2a-cancel-first"),
        ("req-r2a-2", task_misseeded, "r2a-cancel-misseeded"),
    ] {
        let cmd = decode(
            WorkDestination::Cancel,
            req_id,
            &json!({
                "kind": "work_cancel",
                "request_id": req_id,
                "project_alias": "homelab",
                "task_id": tid.to_string(),
                "expected_revision": 1,
                "idempotency_key": idem,
            }),
        )
        .unwrap();
        runner
            .service
            .dispatch(WorkDestination::Cancel, req_id, cmd, None)
            .unwrap();
    }
    let pub_store = PgPublicationStore::new(reconciler_pg);
    let claimed = pub_store
        .review_claim("reconciler-r2a")
        .unwrap()
        .expect("review_claim must claim pre-Slice-2 external review");
    assert_eq!(
        claimed["review_id"].as_str(),
        Some(review_first_id.to_string().as_str())
    );

    // All three tasks and their child reviews MUST be visible to external_reader!
    for id in [
        task_first_insert,
        task_misseeded,
        misseeded_review,
        task_review_first,
        review_first_id,
    ] {
        let KernelStoreResponse::Timeline { head, .. } = external_reader
            .execute(KernelStoreRequest::LoadTimeline {
                correlation_id: id,
                after_seq: 0,
            })
            .unwrap_or_else(|e| panic!("external reader must observe `{id}`: {e:?}"))
        else {
            panic!("expected Timeline for `{id}`");
        };
        assert_eq!(head.visibility_boundary, VisibilityBoundary::External);
    }
}

#[test]
fn round2_item_c_cancel_with_external_alias_keeps_internal_head_and_artifacts_invisible_externally_on_pg16(
) {
    if !pg16_available() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let host = cluster.root.to_string_lossy().into_owned();

    // Today's catalog configures `muse-db-primary` as EXTERNAL.
    let work_cfg = parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "muse-db-primary": {
                "backend": "muse",
                "model": "external-runner",
                "resource_profile": "forge-external-db-v2",
                "branch": "feature/muse",
                "execution_enabled": true
            }
        }
    }))
    .unwrap();

    let agent_pg = PgConfig {
        host,
        user: "forge_agent".into(),
        ..PgConfig::new(owner)
    };
    let runner = create_work_service(&work_cfg, &agent_pg).unwrap();
    let internal_reader = PgKernelStore::new(agent_pg.clone(), VisibilityBoundary::Internal);
    let external_reader = PgKernelStore::new(agent_pg, VisibilityBoundary::External);

    let int_recipe = json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": "forge-coding-v10",
        "mode": "implement"
    });
    let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9";
    let digest = "c".repeat(64);
    let task_id = Uuid::new_v4();
    let secret_body = b"internal secret artifact bytes".to_vec();
    let secret_sha = sha256_hex(&secret_body);

    // Seed a historically INTERNAL task + internal kernel head + internal artifact,
    // whose agent_profile alias (`muse-db-primary`) is now External in today's catalog.
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2c-int-task', $3, $4, 'implement', \
                           'muse-db-primary', 'Internal secret prompt', 'Stay internal', \
                           $5, $3, 'queued', 1, true)",
                &[&owner, &task_id, &digest, &base_rev, &int_recipe],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
                 VALUES ($1, 'text/plain', $2, $3)",
                &[&secret_sha, &(secret_body.len() as i32), &secret_body],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.orchestrations ( \
                    correlation_id, owner_id, project_alias, lifecycle_kind, visibility_boundary, \
                    current_stage, status, assigned_queue, version, last_seq, overview \
                 ) VALUES ($1, $2, 'homelab', 'coding_task', 'internal', 'implement', 'queued', \
                           'coding.muse-db-primary', 1, 1, '{\"seeded\": true}'::jsonb)",
                &[&task_id, &owner],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                    idempotency_key, artifact_sha256, payload \
                 ) VALUES ($1, 1, $2, 'starting', 'lifecycle.started', 'coding.admitted', 'operator', \
                           'r2c-start-int', $3, '{\"kind\":\"lifecycle.started\",\"title\":\"Internal\",\"metadata\":{}}'::jsonb)",
                &[&task_id, &Uuid::new_v4(), &secret_sha],
            )
            .await
            .unwrap();
    });

    // Cancel arrives carrying today's External catalog alias `muse-db-primary`.
    let cancel_cmd = decode(
        WorkDestination::Cancel,
        "req-r2c-cancel",
        &json!({
            "kind": "work_cancel",
            "request_id": "req-r2c-cancel",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 1,
            "idempotency_key": "r2c-cancel-1",
        }),
    )
    .unwrap();
    runner
        .service
        .dispatch(WorkDestination::Cancel, "req-r2c-cancel", cancel_cmd, None)
        .unwrap();

    // Head stays internal and cancelled; external reader MUST NOT observe timeline or artifact!
    let KernelStoreResponse::Timeline { head, .. } = internal_reader
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: task_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected internal Timeline");
    };
    assert_eq!(head.visibility_boundary, VisibilityBoundary::Internal);
    assert_eq!(head.status, OrchestrationStatus::Cancelled);

    assert!(
        external_reader
            .execute(KernelStoreRequest::LoadTimeline {
                correlation_id: task_id,
                after_seq: 0,
            })
            .is_err(),
        "Item C: external reader must NOT see cancelled historically internal task"
    );
    assert_eq!(
        external_reader
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: secret_sha,
            })
            .unwrap(),
        KernelStoreResponse::ArtifactLoaded(None),
        "Item C: internal artifact must remain invisible externally after cancel with External alias"
    );
}
