//! PostgreSQL 16 integration tests for defect round 2 (Item B lease authority reconciliation
//! & recovery paths, and Item D direct-SQL sub_events artifact entitlement).

#![cfg(feature = "test-support")]

use chrono::{DateTime, SecondsFormat, Utc};
use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::publication_store_adapter::PgPublicationStore;
use forge_postgres::review_store::PgReviewStore;
use forge_postgres::runner_composition::create_work_service;
use forge_postgres::{
    AdvertisedProfile, AdvertisedProject, PgConfig, PgSession, ReconcilerApi, ResultManifest,
    StopProof, WorkerApi,
};
use forge_work::canonical::sha256_hex;
use forge_work::publication::publication::PublicationClaimPort;
use forge_work::work_api::{decode, WorkDestination};
use forge_work::work_config::parse_work_config;
use forge_work::worker::policy::{policy_digest, POLICY_ID};
use forge_work::worker::review_ports::ReviewStorePort;
use serde_json::json;
use uuid::Uuid;

#[test]
fn round2_item_b_overlong_mirror_reconciles_down_and_publish_and_review_finish_recover_on_pg16() {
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
        host,
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new(owner)
    };

    let runner = create_work_service(&work_cfg, &agent_pg).unwrap();
    let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9";
    let submit_cmd = decode(
        WorkDestination::Submit,
        "req-r2b-1",
        &json!({
            "kind": "work_submit",
            "request_id": "req-r2b-1",
            "project_alias": "homelab",
            "base_revision": base_rev,
            "mode": "implement",
            "agent_profile": "codex-author",
            "prompt": "Verify Item B lease authority on PG16",
            "acceptance_criteria": "Overlong mirror reconciles down and recovery paths use SQL leases",
            "idempotency_key": "r2b-submit-1"
        }),
    )
    .unwrap();
    let (_, submit_resp) = runner
        .service
        .dispatch(WorkDestination::Submit, "req-r2b-1", submit_cmd, None)
        .unwrap();
    let task_id: Uuid = submit_resp["event"]["task_id"]
        .as_str()
        .or_else(|| submit_resp["event"]["task"]["task_id"].as_str())
        .unwrap()
        .parse()
        .unwrap();

    let mut worker = WorkerApi::new(PgSession::connect(worker_pg).unwrap());
    let incarnation = Uuid::new_v4();
    worker
        .advertise(
            "worker-r2b",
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
        .claim("worker-r2b", incarnation, &["codex-author".to_string()])
        .unwrap()
        .expect("worker claim");

    // 1. Simulate an overlong pre-fix coding mirror (+2 hours beyond SQL lease_expires_at).
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "UPDATE forge_kernel.orchestrations \
                    SET lease_expires_at = lease_expires_at + interval '2 hours' \
                  WHERE correlation_id = $1",
                &[&task_id],
            )
            .await
            .unwrap();
    });

    // Worker renew MUST reconcile the overlong mirror DOWN to exact coding_attempts.lease_expires_at.
    assert!(worker.renew(&claim).unwrap());
    let (sql_attempt_exp, mirror_exp): (DateTime<Utc>, DateTime<Utc>) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let att: DateTime<Utc> = admin
            .query_one(
                "SELECT LEAST(lease_expires_at, deadline_at) FROM forge_agent.coding_attempts WHERE attempt_id = $1",
                &[&claim.attempt_id],
            )
            .await
            .unwrap()
            .get(0);
        let mir: DateTime<Utc> = admin
            .query_one(
                "SELECT lease_expires_at FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                &[&task_id],
            )
            .await
            .unwrap()
            .get(0);
        (att, mir)
    });
    assert_eq!(
        mirror_exp, sql_attempt_exp,
        "Item B(3): WorkerApi::renew on PG16 must reconcile overlong mirror DOWN to exact SQL lease_expires_at"
    );

    // 2. Simulate missing leased mirror before publish (pre-cutover recovery path):
    // delete the mirror rows so publish must recover using the renewed SQL coding_attempts
    // lease_expires_at (never the stale original claim payload or a leftover claim sub_event).
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        for stmt in [
            "DELETE FROM forge_kernel.outbox WHERE correlation_id = $1",
            "DELETE FROM forge_kernel.sub_events WHERE correlation_id = $1",
            "DELETE FROM forge_kernel.orchestrations WHERE correlation_id = $1",
        ] {
            admin.execute(stmt, &[&task_id]).await.unwrap();
        }
    });

    let result_body = "{\"summary\":\"Item B PG16 publish recovery\"}";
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
            None,
            "Published via recovery path",
            &stop_proof,
            None,
        )
        .unwrap()
        .expect("publish receipt");
    assert_eq!(pub_receipt.status, "awaiting_review");
    let (pub_status, leased_events): (String, i64) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let st: String = admin
            .query_one(
                "SELECT status FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                &[&task_id],
            )
            .await
            .unwrap()
            .get(0);
        let cnt: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_kernel.sub_events \
                  WHERE correlation_id = $1 AND node_kind = 'stage.leased'",
                &[&task_id],
            )
            .await
            .unwrap()
            .get(0);
        (st, cnt)
    });
    assert_eq!(pub_status, "blocked");
    assert_eq!(
        leased_events, 1,
        "Item B(1): publish recovery must commit recovered stage.leased event on PG16"
    );

    // 3. Reconcile, queue review, claim review, set overlong review mirror, renew -> reconcile DOWN.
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
        .review_claim("reconciler-r2b")
        .unwrap()
        .expect("review claim");

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "UPDATE forge_kernel.orchestrations \
                    SET lease_expires_at = lease_expires_at + interval '2 hours' \
                  WHERE correlation_id = $1",
                &[&review_id],
            )
            .await
            .unwrap();
    });

    let rev_store = PgReviewStore::new(DatabaseSessionFactory::new(reconciler_pg));
    assert!(rev_store.review_renew(&review_job).unwrap());
    let (sql_rev_exp, mirror_rev_exp): (DateTime<Utc>, DateTime<Utc>) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let rev: DateTime<Utc> = admin
            .query_one(
                "SELECT lease_expires_at FROM forge_agent.coding_reviews WHERE review_id = $1",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0);
        let mir: DateTime<Utc> = admin
            .query_one(
                "SELECT lease_expires_at FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0);
        (rev, mir)
    });
    assert_eq!(
        mirror_rev_exp, sql_rev_exp,
        "Item B(3): review_renew on PG16 must reconcile overlong mirror DOWN to exact SQL lease_expires_at"
    );

    // 4. Simulate missing leased review mirror before review_finish (pre-cutover recovery path):
    // delete the review mirror rows so review_finish must recover using the pre-finish SQL
    // coding_reviews.lease_expires_at (never post-finish updated_at).
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        for stmt in [
            "DELETE FROM forge_kernel.outbox WHERE correlation_id = $1",
            "DELETE FROM forge_kernel.sub_events WHERE correlation_id = $1",
            "DELETE FROM forge_kernel.orchestrations WHERE correlation_id = $1",
        ] {
            admin.execute(stmt, &[&review_id]).await.unwrap();
        }
    });
    let fin = rev_store
        .review_finish(
            &review_job,
            &json!({
                "disposition": "awaiting_review",
                "cleanup_confirmed": true,
                "candidate_commit": "1".repeat(40),
                "gate_manifest_sha256": "2".repeat(64),
                "summary": "Review finish recovery on PG16",
                "findings": [],
                "verification": {
                    "checks_passed": true,
                    "cleanup_confirmed": true
                }
            }),
        )
        .unwrap();
    assert_eq!(fin["review_id"].as_str(), Some(review_id_str.as_str()));
    let (rev_status, rev_leased_events): (String, i64) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let st: String = admin
            .query_one(
                "SELECT status FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0);
        let cnt: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_kernel.sub_events \
                  WHERE correlation_id = $1 AND node_kind = 'stage.leased'",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0);
        (st, cnt)
    });
    assert_eq!(rev_status, "succeeded");
    assert_eq!(
        rev_leased_events, 1,
        "Item B(2): review_finish recovery must commit recovered stage.leased event on PG16"
    );
}

#[test]
fn round2_item_d_direct_sql_sub_events_insert_enforces_artifact_entitlement_on_pg16() {
    if !pg16_available() {
        return;
    }
    use forge_core::io_client::IoClient;
    use forge_postgres::PgKernelStore;
    use forge_work::kernel::{
        ArtifactBlob, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
        StartOrchestrationCommand, VisibilityBoundary,
    };
    use std::collections::BTreeMap;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let worker_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new(owner)
    };
    let other_owner_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("other-owner")
    };
    let internal_store = PgKernelStore::new(worker_cfg.clone(), VisibilityBoundary::Internal);
    let external_store = PgKernelStore::new(worker_cfg, VisibilityBoundary::External);
    let other_store = PgKernelStore::new(other_owner_cfg, VisibilityBoundary::Internal);

    let t0 = 1_796_870_000_000i64;
    let int_art =
        ArtifactBlob::from_bytes("text/plain", b"top secret internal artifact".to_vec()).unwrap();
    let int_id = Uuid::new_v4();
    let ext_id = Uuid::new_v4();
    let other_id = Uuid::new_v4();

    // Seed internal orchestration + secret artifact, external orchestration, and cross-owner orchestration.
    internal_store
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: int_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: owner.into(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::CodingTask,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "implement".into(),
                initial_queue: Some("q:r2d".into()),
                policy_digest: None,
                overview: json!({}),
                node_name: "task_admitted".into(),
                actor_id: "operator".into(),
                idempotency_key: "r2d-int-start".into(),
                causation_ids: Vec::new(),
                artifact_sha256: Some(int_art.sha256.clone()),
                title: "Internal secret task".into(),
                base_revision: None,
                metadata: BTreeMap::new(),
            },
            artifact: Some(int_art.clone()),
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    external_store
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: ext_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: owner.into(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::CodingTask,
                visibility_boundary: VisibilityBoundary::External,
                initial_stage: "implement".into(),
                initial_queue: Some("q:r2d".into()),
                policy_digest: None,
                overview: json!({}),
                node_name: "task_admitted".into(),
                actor_id: "operator".into(),
                idempotency_key: "r2d-ext-start".into(),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "External visible task".into(),
                base_revision: None,
                metadata: BTreeMap::new(),
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 1_000,
        })
        .unwrap();

    other_store
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: other_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: "other-owner".into(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::CodingTask,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "implement".into(),
                initial_queue: Some("q:r2d".into()),
                policy_digest: None,
                overview: json!({}),
                node_name: "task_admitted".into(),
                actor_id: "operator".into(),
                idempotency_key: "r2d-other-start".into(),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "Other owner task".into(),
                base_revision: None,
                metadata: BTreeMap::new(),
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 2_000,
        })
        .unwrap();

    let stage_payload = json!({
        "kind": "stage.blocked",
        "stage": "implement",
        "blocker_code": "direct_sql_test",
        "detail": "testing migration 0086"
    });

    let ext_art = ArtifactBlob::from_bytes(
        "text/plain",
        b"legitimate external direct artifact".to_vec(),
    )
    .unwrap();
    runtime.block_on(async {
        let mut client = cluster.connect("forge_coding_worker").await.unwrap();

        // 1. Direct SQL bypass: external writer links internal artifact to its own external orchestration -> REJECTED!
        {
            let tx = client.transaction().await.unwrap();
            tx.execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                        pg_catalog.set_config('forge.kernel_boundary', 'external', true)",
                &[&owner],
            )
            .await
            .unwrap();
            let bypass = tx
                .execute(
                    "INSERT INTO forge_kernel.sub_events ( \
                        correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                        actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
                     ) VALUES ($1, 2, $2, 'stage', 'stage.blocked', 'bypass', 'ext', 'bypass-1', '{}', $3, $4)",
                    &[&ext_id, &Uuid::new_v4(), &int_art.sha256, &stage_payload],
                )
                .await;
            assert!(
                bypass.is_err(),
                "Item D: direct INSERT into sub_events linking unentitled internal artifact must be rejected"
            );
            tx.rollback().await.unwrap();
        }

        // 2. Decoy bytes + ON CONFLICT DO NOTHING must be rejected by BEFORE INSERT trigger on artifacts.
        {
            let tx = client.transaction().await.unwrap();
            tx.execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                        pg_catalog.set_config('forge.kernel_boundary', 'external', true)",
                &[&owner],
            )
            .await
            .unwrap();
            let decoy = b"decoy".to_vec();
            let decoy_ins = tx
                .execute(
                    "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
                     VALUES ($1, 'text/plain', $2, $3) ON CONFLICT (sha256) DO NOTHING",
                    &[&int_art.sha256, &(decoy.len() as i32), &decoy],
                )
                .await;
            assert!(
                decoy_ins.is_err(),
                "Item D: decoy bytes with mismatched sha256 must be rejected even with ON CONFLICT DO NOTHING"
            );
            tx.rollback().await.unwrap();
        }

        // 3. Cross-owner direct SQL bypass -> REJECTED!
        {
            let tx = client.transaction().await.unwrap();
            tx.execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', 'other-owner', true), \
                        pg_catalog.set_config('forge.kernel_boundary', 'internal', true)",
                &[],
            )
            .await
            .unwrap();
            let cross = tx
                .execute(
                    "INSERT INTO forge_kernel.sub_events ( \
                        correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                        actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
                     ) VALUES ($1, 2, $2, 'stage', 'stage.blocked', 'cross', 'other', 'cross-1', '{}', $3, $4)",
                    &[&other_id, &Uuid::new_v4(), &int_art.sha256, &stage_payload],
                )
                .await;
            assert!(
                cross.is_err(),
                "Item D: cross-owner direct INSERT linking another owner's artifact must be rejected"
            );
            tx.rollback().await.unwrap();
        }

        // 4. Direct write to private proof table -> REJECTED (zero runtime privileges)!
        {
            let tx = client.transaction().await.unwrap();
            let forge_proof = tx
                .execute(
                    "INSERT INTO forge_kernel.artifact_tx_proofs (xact_id, owner_id, visibility_boundary, sha256) \
                     VALUES (pg_catalog.pg_current_xact_id(), $1, 'external', $2)",
                    &[&owner, &int_art.sha256],
                )
                .await;
            assert!(
                forge_proof.is_err(),
                "Item D: runtime roles must have zero privileges on forge_kernel.artifact_tx_proofs"
            );
            tx.rollback().await.unwrap();
        }

        // Confirm internal artifact is STILL completely invisible to external readers after all bypass attempts.
        {
            let tx = client.transaction().await.unwrap();
            tx.execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                        pg_catalog.set_config('forge.kernel_boundary', 'external', true)",
                &[&owner],
            )
            .await
            .unwrap();
            let leaked = tx
                .query(
                    "SELECT body FROM forge_kernel.artifacts WHERE sha256 = $1",
                    &[&int_art.sha256],
                )
                .await
                .unwrap();
            assert!(
                leaked.is_empty(),
                "Item D: internal artifact must remain invisible externally after blocked direct-SQL attacks"
            );
            tx.rollback().await.unwrap();
        }

        // 5. Legitimate direct SQL insert #1: writer supplies hash-matching bytes in the same tx -> SUCCEEDS!
        {
            let tx = client.transaction().await.unwrap();
            tx.execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                        pg_catalog.set_config('forge.kernel_boundary', 'external', true)",
                &[&owner],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT (sha256) DO NOTHING",
                &[&ext_art.sha256, &ext_art.media_type, &(ext_art.body.len() as i32), &ext_art.body],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                    actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
                 ) VALUES ($1, 2, $2, 'stage', 'stage.blocked', 'legit_new', 'ext', 'legit-new-1', '{}', $3, $4)",
                &[&ext_id, &Uuid::new_v4(), &ext_art.sha256, &stage_payload],
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }

        // 6. Legitimate direct SQL insert #2: entitled writer re-references already-visible artifact without bytes -> SUCCEEDS!
        {
            let tx = client.transaction().await.unwrap();
            tx.execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                        pg_catalog.set_config('forge.kernel_boundary', 'external', true)",
                &[&owner],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                    actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
                 ) VALUES ($1, 3, $2, 'stage', 'stage.blocked', 'legit_reuse', 'ext', 'legit-reuse-1', '{}', $3, $4)",
                &[&ext_id, &Uuid::new_v4(), &ext_art.sha256, &stage_payload],
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }

        // 7. Legitimate direct SQL insert #3: content-addressed deduplication (exact hash-matching bytes for existing artifact) -> SUCCEEDS!
        {
            let tx = client.transaction().await.unwrap();
            tx.execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                        pg_catalog.set_config('forge.kernel_boundary', 'external', true)",
                &[&owner],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT (sha256) DO NOTHING",
                &[&int_art.sha256, &int_art.media_type, &(int_art.body.len() as i32), &int_art.body],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                    actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
                 ) VALUES ($1, 4, $2, 'stage', 'stage.blocked', 'legit_dedup', 'ext', 'legit-dedup-1', '{}', $3, $4)",
                &[&ext_id, &Uuid::new_v4(), &int_art.sha256, &stage_payload],
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
    });

    // External store loads both ext_art and dedup-supplied int_art cleanly; store paths remain unaffected.
    assert_eq!(
        external_store
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: ext_art.sha256.clone(),
            })
            .unwrap(),
        KernelStoreResponse::ArtifactLoaded(Some(ext_art))
    );
    assert_eq!(
        external_store
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: int_art.sha256.clone(),
            })
            .unwrap(),
        KernelStoreResponse::ArtifactLoaded(Some(int_art))
    );
}
