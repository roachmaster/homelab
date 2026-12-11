//! PostgreSQL 16 integration tests for kernel round 3 (Codex confirm158 Item B residuals):
//! - B1: concurrent same-token lease renewal interleaved between the pre-clear recovery read
//!   and legacy `publish` / `review_finish` completion must produce a recovered kernel claim
//!   carrying the renewed SQL expiry (never the stale pre-renewal snapshot).
//! - B2: requeued coding and review mirrors whose original `stage.leased` claim events remain
//!   intact in `forge_kernel.sub_events` must recover cleanly on `publish`, `review_renew`,
//!   and `review_finish` with matching holder identity and exact authoritative SQL expiry.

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
use std::time::{Duration as StdDuration, Instant};
use tokio_postgres::Client;
use uuid::Uuid;

async fn install_lease_audit_trigger(admin: &Client) {
    admin
        .batch_execute(
            "CREATE TABLE IF NOT EXISTS public.round3_lease_audit ( \
                 audit_id bigserial PRIMARY KEY, \
                 correlation_id uuid NOT NULL, \
                 status text NOT NULL, \
                 lease_holder text, \
                 lease_token uuid, \
                 lease_expires_at timestamptz NOT NULL \
             ); \
             CREATE OR REPLACE FUNCTION public.round3_record_lease_audit() \
             RETURNS trigger \
             LANGUAGE plpgsql \
             SECURITY DEFINER \
             SET search_path = pg_catalog, pg_temp \
             AS $fn$ \
             BEGIN \
                 IF NEW.status = 'leased' AND NEW.lease_expires_at IS NOT NULL THEN \
                     INSERT INTO public.round3_lease_audit ( \
                         correlation_id, status, lease_holder, lease_token, lease_expires_at \
                     ) VALUES ( \
                         NEW.correlation_id, NEW.status, NEW.lease_holder, NEW.lease_token, NEW.lease_expires_at \
                     ); \
                 END IF; \
                 RETURN NEW; \
             END; \
             $fn$; \
             DROP TRIGGER IF EXISTS round3_orchestrations_lease_audit ON forge_kernel.orchestrations; \
             CREATE TRIGGER round3_orchestrations_lease_audit \
                 AFTER UPDATE ON forge_kernel.orchestrations \
                 FOR EACH ROW \
                 EXECUTE FUNCTION public.round3_record_lease_audit();",
        )
        .await
        .unwrap();
}

async fn requeue_head_preserving_history(admin: &Client, correlation_id: Uuid) {
    let row = admin
        .query_one(
            "UPDATE forge_kernel.orchestrations \
                SET status = 'queued', \
                    lease_holder = NULL, \
                    lease_token = NULL, \
                    lease_expires_at = NULL, \
                    version = version + 1, \
                    last_seq = last_seq + 1 \
              WHERE correlation_id = $1 \
          RETURNING current_stage, assigned_queue, last_seq",
            &[&correlation_id],
        )
        .await
        .unwrap();
    let stage: String = row.get(0);
    let queue: String = row.get(1);
    let seq: i64 = row.get(2);
    let ev_id = Uuid::new_v4();
    let idem = format!("test_requeue:{ev_id}");
    let payload = json!({
        "stage": stage,
        "queue": queue,
        "reason": "round3_requeue_preserving_history"
    });
    admin
        .execute(
            "INSERT INTO forge_kernel.sub_events ( \
                 correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                 idempotency_key, causation_ids, artifact_sha256, payload, created_at \
             ) VALUES ( \
                 $1, $2, $3, 'stage', 'stage.queued', 'test.requeued', 'reconciler', \
                 $4, '{}'::uuid[], NULL, $5, pg_catalog.clock_timestamp() \
             )",
            &[&correlation_id, &seq, &ev_id, &idem, &payload],
        )
        .await
        .unwrap();
}

async fn wait_until_blocked_on(admin: &Client, blocker_pid: i32, waiter_role: &str) {
    let deadline = Instant::now() + StdDuration::from_secs(5);
    loop {
        let blocked: bool = admin
            .query_one(
                "SELECT EXISTS ( \
                     SELECT 1 \
                       FROM pg_catalog.pg_stat_activity act \
                      WHERE act.pid <> $1 \
                        AND act.usename = $2 \
                        AND $1 = ANY(pg_catalog.pg_blocking_pids(act.pid)) \
                 )",
                &[&blocker_pid, &waiter_role],
            )
            .await
            .unwrap()
            .get(0);
        if blocked {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for `{waiter_role}` backend to block on blocker pid {blocker_pid}"
        );
        tokio::time::sleep(StdDuration::from_millis(10)).await;
    }
}

fn setup_task_and_claim(
    runtime: &tokio::runtime::Runtime,
    cluster: &DisposablePostgresCluster,
    owner: &str,
    idem_suffix: &str,
    worker_id: &str,
) -> (
    Uuid,
    forge_postgres::Claim,
    PgConfig,
    PgConfig,
    StopProof,
    String,
    i64,
) {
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
    let req_id = format!("req-{idem_suffix}");
    let submit_cmd = decode(
        WorkDestination::Submit,
        &req_id,
        &json!({
            "kind": "work_submit",
            "request_id": req_id,
            "project_alias": "homelab",
            "base_revision": base_rev,
            "mode": "implement",
            "agent_profile": "codex-author",
            "prompt": "Verify kernel round 3 Item B residuals on PG16",
            "acceptance_criteria": "Recovered claims carry exact renewed SQL expiry with history intact",
            "idempotency_key": format!("r3-submit-{idem_suffix}")
        }),
    )
    .unwrap();
    let (_, submit_resp) = runner
        .service
        .dispatch(WorkDestination::Submit, &req_id, submit_cmd, None)
        .unwrap();
    let task_id: Uuid = submit_resp["event"]["task_id"]
        .as_str()
        .or_else(|| submit_resp["event"]["task"]["task_id"].as_str())
        .unwrap()
        .parse()
        .unwrap();

    let mut worker = WorkerApi::new(PgSession::connect(worker_pg.clone()).unwrap());
    let incarnation = Uuid::new_v4();
    worker
        .advertise(
            worker_id,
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
        .claim(worker_id, incarnation, &["codex-author".to_string()])
        .unwrap()
        .expect("worker claim");

    let result_body = format!("{{\"summary\":\"Round 3 PG16 {idem_suffix}\"}}");
    let result_len = result_body.len() as i64;
    let result_sha = sha256_hex(result_body.as_bytes());
    worker.append_result(&claim, 0, &result_body).unwrap();
    let stop_proof = StopProof {
        unit_name: claim.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true),
    };
    (
        task_id,
        claim,
        worker_pg,
        reconciler_pg,
        stop_proof,
        result_sha,
        result_len,
    )
}

#[test]
fn round3_b1_publish_and_review_finish_recovery_interleaved_renewal_on_pg16() {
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
    let (task_id, claim, worker_pg, reconciler_pg, stop_proof, result_sha, result_len) =
        setup_task_and_claim(&runtime, &cluster, owner, "b1", "worker-r3-b1");

    let initial_attempt_exp: DateTime<Utc> = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        install_lease_audit_trigger(&admin).await;
        requeue_head_preserving_history(&admin, task_id).await;
        admin
            .execute("TRUNCATE public.round3_lease_audit", &[])
            .await
            .unwrap();
        admin
            .query_one(
                "SELECT LEAST(lease_expires_at, deadline_at) \
                   FROM forge_agent.coding_attempts \
                  WHERE attempt_id = $1",
                &[&claim.attempt_id],
            )
            .await
            .unwrap()
            .get(0)
    });

    // 1. Hold an uncommitted same-token worker renewal (`renew` locks coding_tasks + coding_attempts),
    //    let `WorkerApi::publish` read the pre-renewal snapshot and block on the lock, then commit
    //    the renewal. Post-fix RepeatableRead hits 40001 and retries, recovering the renewed expiry.
    let renewed_attempt_exp: DateTime<Utc> = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let mut renewer = cluster.connect("forge_coding_worker").await.unwrap();
        renewer
            .execute("SELECT pg_catalog.pg_sleep(0.05)", &[])
            .await
            .unwrap();
        let renew_tx = renewer.transaction().await.unwrap();
        renew_tx
            .execute(
                "SELECT set_config('forge.coding_owner', $1, true)",
                &[&owner],
            )
            .await
            .unwrap();
        let ok: bool = renew_tx
            .query_one(
                "SELECT forge_coding_worker_api.renew($1, $2)",
                &[&claim.attempt_id, &claim.attempt_token],
            )
            .await
            .unwrap()
            .get(0);
        assert!(ok, "concurrent same-token worker renew must succeed");
        let renewed_exp: DateTime<Utc> = renew_tx
            .query_one(
                "SELECT LEAST(lease_expires_at, deadline_at) \
                   FROM forge_agent.coding_attempts \
                  WHERE attempt_id = $1",
                &[&claim.attempt_id],
            )
            .await
            .unwrap()
            .get(0);
        assert!(
            renewed_exp > initial_attempt_exp,
            "renewed attempt expiry must strictly advance beyond initial expiry"
        );
        let renewer_pid: i32 = renew_tx
            .query_one("SELECT pg_catalog.pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0);

        let w_pg = worker_pg.clone();
        let w_claim = claim.clone();
        let w_proof = stop_proof.clone();
        let w_sha = result_sha.clone();
        let pub_handle = std::thread::spawn(move || {
            let mut worker = WorkerApi::new(PgSession::connect(w_pg).unwrap());
            worker.publish(
                &w_claim,
                "awaiting_review",
                Some(&ResultManifest {
                    sha256: w_sha,
                    byte_count: result_len,
                    chunk_count: 1,
                }),
                None,
                "Published under interleaved renewal",
                &w_proof,
                None,
            )
        });

        wait_until_blocked_on(&admin, renewer_pid, "forge_coding_worker").await;
        renew_tx.commit().await.unwrap();

        let receipt = pub_handle
            .join()
            .unwrap()
            .expect("B1: publish recovery after interleaved renewal must succeed")
            .expect("publish receipt");
        assert_eq!(receipt.status, "awaiting_review");
        renewed_exp
    });

    let (audited_holder, audited_token, audited_exp): (
        Option<String>,
        Option<Uuid>,
        DateTime<Utc>,
    ) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin
            .query_one(
                "SELECT lease_holder, lease_token, lease_expires_at \
                       FROM public.round3_lease_audit \
                      WHERE correlation_id = $1 \
                      ORDER BY audit_id DESC \
                      LIMIT 1",
                &[&task_id],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1), row.get(2))
    });
    assert_eq!(audited_holder.as_deref(), Some("worker-r3-b1"));
    assert_eq!(audited_token, Some(claim.attempt_token));
    assert_eq!(
        audited_exp, renewed_attempt_exp,
        "B1: recovered publish lease_expires_at must equal the concurrently renewed SQL expiry"
    );

    // 2. Reconcile, queue review, claim review as "reconciler-r3-b1", requeue preserving history,
    //    and interleave same-token `review_renew` with `PgReviewStore::review_finish`.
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
    let mut worker = WorkerApi::new(PgSession::connect(worker_pg).unwrap());
    let review_id_str = worker
        .queue_review(&claim, rec_receipt_id)
        .unwrap()
        .expect("review queued");
    let review_id: Uuid = review_id_str.parse().unwrap();

    let pub_store = PgPublicationStore::new(reconciler_pg.clone());
    let review_job = pub_store
        .review_claim("reconciler-r3-b1")
        .unwrap()
        .expect("review claim");
    let review_token: Uuid = review_job["lease_token"].as_str().unwrap().parse().unwrap();

    let initial_review_exp: DateTime<Utc> = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        requeue_head_preserving_history(&admin, review_id).await;
        admin
            .execute("TRUNCATE public.round3_lease_audit", &[])
            .await
            .unwrap();
        admin
            .query_one(
                "SELECT lease_expires_at FROM forge_agent.coding_reviews WHERE review_id = $1",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0)
    });

    let renewed_review_exp: DateTime<Utc> = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let mut rev_renewer = cluster.connect("forge_coding_reconciler").await.unwrap();
        rev_renewer
            .execute("SELECT pg_catalog.pg_sleep(0.05)", &[])
            .await
            .unwrap();
        let rev_tx = rev_renewer.transaction().await.unwrap();
        rev_tx
            .execute(
                "SELECT set_config('forge.coding_owner', $1, true)",
                &[&owner],
            )
            .await
            .unwrap();
        let ok: bool = rev_tx
            .query_one(
                "SELECT forge_coding_reconciler_api.review_renew($1, $2)",
                &[&review_id, &review_token],
            )
            .await
            .unwrap()
            .get(0);
        assert!(ok, "concurrent same-token review_renew must succeed");
        let renewed_exp: DateTime<Utc> = rev_tx
            .query_one(
                "SELECT lease_expires_at FROM forge_agent.coding_reviews WHERE review_id = $1",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0);
        assert!(
            renewed_exp > initial_review_exp,
            "renewed review expiry must strictly advance beyond initial expiry"
        );
        let rev_pid: i32 = rev_tx
            .query_one("SELECT pg_catalog.pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0);

        let r_pg = reconciler_pg.clone();
        let r_job = review_job.clone();
        let fin_handle = std::thread::spawn(move || {
            let rev_store = PgReviewStore::new(DatabaseSessionFactory::new(r_pg));
            rev_store.review_finish(
                &r_job,
                &json!({
                    "disposition": "awaiting_review",
                    "cleanup_confirmed": true,
                    "candidate_commit": "1".repeat(40),
                    "gate_manifest_sha256": "2".repeat(64),
                    "summary": "Review finish under interleaved renewal on PG16",
                    "findings": [],
                    "verification": {
                        "checks_passed": true,
                        "cleanup_confirmed": true
                    }
                }),
            )
        });

        wait_until_blocked_on(&admin, rev_pid, "forge_coding_reconciler").await;
        rev_tx.commit().await.unwrap();

        let fin = fin_handle
            .join()
            .unwrap()
            .expect("B1: review_finish recovery after interleaved renewal must succeed");
        assert_eq!(fin["review_id"].as_str(), Some(review_id_str.as_str()));
        renewed_exp
    });

    let (rev_holder, rev_tok, rev_exp): (Option<String>, Option<Uuid>, DateTime<Utc>) = runtime
        .block_on(async {
            let admin = cluster.connect("postgres").await.unwrap();
            let row = admin
                .query_one(
                    "SELECT lease_holder, lease_token, lease_expires_at \
                       FROM public.round3_lease_audit \
                      WHERE correlation_id = $1 \
                      ORDER BY audit_id DESC \
                      LIMIT 1",
                    &[&review_id],
                )
                .await
                .unwrap();
            (row.get(0), row.get(1), row.get(2))
        });
    assert_eq!(rev_holder.as_deref(), Some("reconciler-r3-b1"));
    assert_eq!(rev_tok, Some(review_token));
    assert_eq!(
        rev_exp, renewed_review_exp,
        "B1: recovered review_finish lease_expires_at must equal the concurrently renewed SQL expiry"
    );
}

#[test]
fn round3_b2_requeued_mirrors_with_retained_claim_history_recover_on_pg16() {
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
    let (task_id, claim, worker_pg, reconciler_pg, stop_proof, result_sha, result_len) =
        setup_task_and_claim(&runtime, &cluster, owner, "b2", "worker-r3-b2");

    // 1. Renew coding lease so SQL expiry differs from initial claim, then requeue mirror
    //    WITHOUT deleting sub_events (retaining original `claim:{attempt_id}` event).
    let mut worker = WorkerApi::new(PgSession::connect(worker_pg).unwrap());
    assert!(worker.renew(&claim).unwrap());
    let sql_attempt_exp: DateTime<Utc> = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        install_lease_audit_trigger(&admin).await;
        requeue_head_preserving_history(&admin, task_id).await;
        admin
            .execute("TRUNCATE public.round3_lease_audit", &[])
            .await
            .unwrap();
        admin
            .query_one(
                "SELECT LEAST(lease_expires_at, deadline_at) \
                   FROM forge_agent.coding_attempts \
                  WHERE attempt_id = $1",
                &[&claim.attempt_id],
            )
            .await
            .unwrap()
            .get(0)
    });

    let pub_receipt = worker
        .publish(
            &claim,
            "awaiting_review",
            Some(&ResultManifest {
                sha256: result_sha,
                byte_count: result_len,
                chunk_count: 1,
            }),
            None,
            "Published after requeue with retained claim history",
            &stop_proof,
            None,
        )
        .expect("B2: publish recovery with retained claim event must succeed on PG16")
        .expect("publish receipt");
    assert_eq!(pub_receipt.status, "awaiting_review");

    let (pub_status, leased_keys, audited_exp): (String, Vec<String>, DateTime<Utc>) = runtime
        .block_on(async {
            let admin = cluster.connect("postgres").await.unwrap();
            let st: String = admin
                .query_one(
                    "SELECT status FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                    &[&task_id],
                )
                .await
                .unwrap()
                .get(0);
            let rows = admin
                .query(
                    "SELECT idempotency_key FROM forge_kernel.sub_events \
                      WHERE correlation_id = $1 AND node_kind = 'stage.leased' \
                      ORDER BY seq ASC",
                    &[&task_id],
                )
                .await
                .unwrap();
            let keys: Vec<String> = rows.into_iter().map(|r| r.get(0)).collect();
            let exp: DateTime<Utc> = admin
                .query_one(
                    "SELECT lease_expires_at FROM public.round3_lease_audit \
                      WHERE correlation_id = $1 ORDER BY audit_id DESC LIMIT 1",
                    &[&task_id],
                )
                .await
                .unwrap()
                .get(0);
            (st, keys, exp)
        });
    assert_eq!(pub_status, "blocked");
    assert_eq!(leased_keys.len(), 2);
    assert_eq!(leased_keys[0], format!("claim:{}", claim.attempt_id));
    assert!(leased_keys[1].starts_with(&format!("claim:{}:recover:", claim.attempt_id)));
    assert_eq!(
        audited_exp, sql_attempt_exp,
        "B2: recovered publish claim on PG16 must write exact authoritative SQL expiry"
    );

    // 2. Reconcile, queue review, claim review as "reconciler-r3-b2", requeue review head
    //    WITHOUT deleting sub_events, then recover through review_renew AND review_finish.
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
        .review_claim("reconciler-r3-b2")
        .unwrap()
        .expect("review claim");
    let review_token: Uuid = review_job["lease_token"].as_str().unwrap().parse().unwrap();

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        requeue_head_preserving_history(&admin, review_id).await;
    });

    let rev_store = PgReviewStore::new(DatabaseSessionFactory::new(reconciler_pg));
    assert!(
        rev_store
            .review_renew(&review_job)
            .expect("B2: review_renew recovery with retained claim event must succeed on PG16"),
        "review_renew must succeed"
    );
    let (sql_rev_exp, mir_rev_holder, mir_rev_exp): (
        DateTime<Utc>,
        Option<String>,
        Option<DateTime<Utc>>,
    ) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let sql_exp: DateTime<Utc> = admin
            .query_one(
                "SELECT lease_expires_at FROM forge_agent.coding_reviews WHERE review_id = $1",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0);
        let row = admin
            .query_one(
                "SELECT lease_holder, lease_expires_at FROM forge_kernel.orchestrations \
                  WHERE correlation_id = $1",
                &[&review_id],
            )
            .await
            .unwrap();
        (sql_exp, row.get(0), row.get(1))
    });
    assert_eq!(mir_rev_holder.as_deref(), Some("reconciler-r3-b2"));
    assert_eq!(mir_rev_exp, Some(sql_rev_exp));

    // Requeue review head a second time while keeping all sub_events intact, then run review_finish.
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        requeue_head_preserving_history(&admin, review_id).await;
        admin
            .execute("TRUNCATE public.round3_lease_audit", &[])
            .await
            .unwrap();
    });
    let fin = rev_store
        .review_finish(
            &review_job,
            &json!({
                "disposition": "awaiting_review",
                "cleanup_confirmed": true,
                "candidate_commit": "1".repeat(40),
                "gate_manifest_sha256": "2".repeat(64),
                "summary": "Review finish after requeue with retained claim history on PG16",
                "findings": [],
                "verification": {
                    "checks_passed": true,
                    "cleanup_confirmed": true
                }
            }),
        )
        .expect("B2: review_finish recovery with retained claim event must succeed on PG16");
    assert_eq!(fin["review_id"].as_str(), Some(review_id_str.as_str()));

    let (rev_status, rev_keys, rev_audited_holder, rev_audited_exp): (
        String,
        Vec<String>,
        Option<String>,
        DateTime<Utc>,
    ) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let st: String = admin
            .query_one(
                "SELECT status FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                &[&review_id],
            )
            .await
            .unwrap()
            .get(0);
        let rows = admin
            .query(
                "SELECT idempotency_key FROM forge_kernel.sub_events \
                  WHERE correlation_id = $1 AND node_kind = 'stage.leased' \
                  ORDER BY seq ASC",
                &[&review_id],
            )
            .await
            .unwrap();
        let keys: Vec<String> = rows.into_iter().map(|r| r.get(0)).collect();
        let audit = admin
            .query_one(
                "SELECT lease_holder, lease_expires_at FROM public.round3_lease_audit \
                  WHERE correlation_id = $1 ORDER BY audit_id DESC LIMIT 1",
                &[&review_id],
            )
            .await
            .unwrap();
        (st, keys, audit.get(0), audit.get(1))
    });
    assert_eq!(rev_status, "succeeded");
    assert_eq!(rev_keys.len(), 3);
    assert_eq!(rev_keys[0], format!("review_claim:{review_token}"));
    assert!(rev_keys[1].starts_with(&format!("review_claim:{review_token}:recover:")));
    assert!(rev_keys[2].starts_with(&format!("review_claim:{review_token}:recover:")));
    assert_eq!(rev_audited_holder.as_deref(), Some("reconciler-r3-b2"));
    assert_eq!(
        rev_audited_exp, sql_rev_exp,
        "B2: recovered review_finish claim on PG16 must write exact authoritative SQL expiry"
    );
}
