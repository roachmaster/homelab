//! PostgreSQL 16 integration tests for Slice 3:
//! 1. `branch.published` kernel outbox commit, cross-feed `(ref_name, after_oid)`
//!    deduplication, and `PgKernelOutbox` relay drain under `0083`/`0084` RLS.
//! 2. End-to-end M0088 publish order authority + atomic publication settlement:
//!    - Publish orders without an independently verified receipt in
//!      `forge_kernel.workspace_publish_receipts` are rejected (cannot self-supply).
//!    - Prepared checkout -> `record_verified_publish_receipt` -> `admit_workspace_job(..., 'Publish', ...)`
//!      -> `writer_grant` -> `verified_publish_receipt` -> `PgWriterGrants::Record(published)`
//!      atomically commits `workspace_job_orders` terminal result + `branch.published`
//!      kernel event + `FORGE_GUARDIANS` outbox wake in ONE transaction.

#![cfg(feature = "test-support")]

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use forge_postgres::boot::{
    register_workspace_store, DatabaseSessionFactory, PgWriterGrants, PublishOrderObservation,
};
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::record_branch_published_pg;
use forge_postgres::{PgConfig, PgKernelOutbox, PgKernelStore};
use forge_work::branch_publish::{
    BranchPublishRecordInput, SOURCE_GITHUB_OBSERVER, SOURCE_WORKSPACE_PUBLISH,
};
use forge_work::event_delivery::{
    BranchPublishedEvent, DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt,
    GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_STREAM,
};
use forge_work::kernel::VisibilityBoundary;
use forge_work::worker::workspace_sync::{
    Assignment, GrantStoreRequest, GrantStoreResult, SyncScope, Target, VerifiedPublishReceipt,
};
use serde_json::json;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct SpyGuardianPublisher(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for SpyGuardianPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut guard = self.0.lock().unwrap();
        guard.push(event);
        Ok(PublishReceipt {
            stream: GUARDIAN_STREAM.into(),
            sequence: u64::try_from(guard.len()).unwrap(),
        })
    }
}

#[test]
fn branch_published_commits_to_pg16_kernel_outbox_deduplicates_and_relays() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let agent_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let relay_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_event_relay".into(),
        ..PgConfig::new("mission-control")
    };

    let store = PgKernelStore::new(agent_pg, VisibilityBoundary::Internal);
    let before = "1".repeat(40);
    let after = "2".repeat(40);

    let first = record_branch_published_pg(
        &store,
        BranchPublishRecordInput {
            project_alias: "homelab".into(),
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: before.clone(),
            after_oid: after.clone(),
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("agy".into()),
            actor_id: "forge-ws-agy".into(),
            tree_sha: Some("3".repeat(40)),
            verification_digest: Some("4".repeat(64)),
            delivery_id: None,
        },
        1_796_950_000_000,
    )
    .unwrap();
    assert!(!first.replayed);
    assert_eq!(first.stream_name, GUARDIAN_STREAM);
    assert_eq!(first.subject, GUARDIAN_MAIN_EVALUATE_SUBJECT);

    // Observer echo for same (ref_name, after_oid) deduplicates cleanly in PG16.
    let echo = record_branch_published_pg(
        &store,
        BranchPublishRecordInput {
            project_alias: "homelab".into(),
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: "0".repeat(40),
            after_oid: after.clone(),
            source: SOURCE_GITHUB_OBSERVER.into(),
            agent: Some("agy".into()),
            actor_id: "forge_github_observer".into(),
            tree_sha: None,
            verification_digest: None,
            delivery_id: Some("etag-pg16-1".into()),
        },
        1_796_950_003_000,
    )
    .unwrap();
    assert!(echo.replayed);
    assert_eq!(echo.correlation_id, first.correlation_id);
    assert_eq!(echo.sub_event_id, first.sub_event_id);

    let spy = SpyGuardianPublisher::default();
    let relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);

    let delivered = spy.0.lock().unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].event_id, first.sub_event_id);
    assert_eq!(
        delivered[0].kind,
        DeliveryKind::BranchPublished(BranchPublishedEvent {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: before,
            after_oid: after,
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("agy".into()),
        })
    );
}

#[test]
fn publish_order_authority_requires_independent_receipt_and_settles_atomically_in_pg16() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let agent_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let supervisor_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_workspace_supervisor".into(),
        ..PgConfig::new("mission-control")
    };
    let relay_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_event_relay".into(),
        ..PgConfig::new("mission-control")
    };
    let assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "agy".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-agy-proxy-smoke-workspace".into(),
        branch: "feature/agy".into(),
    };
    let holder = Uuid::new_v4();
    let ws_store = Registry::new()
        .register(register_workspace_store(agent_pg.clone(), assignment.clone(), holder).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();
    let grants = PgWriterGrants::new(DatabaseSessionFactory::new(supervisor_pg));

    let main_rev = "d".repeat(40);
    let before_oid = "1".repeat(40);
    let checkpoint_oid = "2".repeat(40);
    let candidate_oid = "3".repeat(40);
    let tree_sha = "4".repeat(40);
    let verification_digest = "a".repeat(64);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // 1. Seed a real prepared Sync checkout and queue its bundle-ready verification input (M80).
    ws_store
        .desire(Target {
            sequence: 1,
            revision: main_rev.clone(),
        })
        .unwrap();
    // Run the synchronous proxy outside `rt.block_on` so `NativeSession` does not
    // nest its own Tokio runtime inside this current-thread runtime.
    let proxy = forge_postgres::boot::installed_workspace_proxy(
        agent_pg.clone(),
        assignment.clone(),
        holder,
    )
    .unwrap();
    let _ = forge_core::task::Task::run(&proxy, ()).unwrap();
    let prep_lease = rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let prep_lease: Uuid = admin
            .query_one(
                "SELECT lease FROM forge_agent.workspace_job_orders WHERE agent='agy'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let prep_job = Uuid::new_v4();
        let prep_pod = Uuid::new_v4();
        let sup = cluster.connect("forge_workspace_supervisor").await.unwrap();
        let _: serde_json::Value = sup
            .query_one(
                "SELECT forge_workspace_supervisor_api.writer_grant($1,$2,$3)",
                &[&prep_lease, &prep_job, &prep_pod],
            )
            .await
            .unwrap()
            .get(0);
        let checkout = json!({
            "attempt": {"scope": assignment.scope, "lease": prep_lease, "main_revision": main_rev},
            "assigned_branch": "feature/agy",
            "fetched_feature": before_oid,
            "checkpoint": checkpoint_oid,
            "candidate": candidate_oid,
            "candidate_tree": tree_sha,
            "bundle": {"bytes": 4096, "sha256": "b".repeat(64)}
        });
        let outcome = json!({"status": "prepared", "checkout": checkout});
        let evidence = json!({
            "pod": {
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": {
                    "namespace": "cicd",
                    "uid": prep_pod,
                    "ownerReferences": [{
                        "apiVersion": "batch/v1", "kind": "Job", "uid": prep_job, "controller": true
                    }]
                },
                "spec": {"containers": [{"name": "writer"}]},
                "status": {
                    "phase": "Succeeded",
                    "containerStatuses": [{
                        "name": "writer",
                        "state": {"terminated": {
                            "exitCode": 0,
                            "finishedAt": "2026-12-11T12:00:00Z",
                            "message": outcome.to_string()
                        }}
                    }]
                }
            },
            "outcome": outcome
        });
        assert!(sup
            .query_one(
                "SELECT forge_workspace_supervisor_api.record_prepared($1,$2,$3,$4)",
                &[&prep_lease, &prep_job, &prep_pod, &evidence],
            )
            .await
            .unwrap()
            .get::<_, bool>(0));
        // Release the finished Sync writer so a Publish lease can be acquired.
        admin
            .execute(
                "UPDATE forge_agent.workspace_sync SET state = jsonb_set(state, '{writer}', 'null'::jsonb) WHERE agent='agy'",
                &[],
            )
            .await
            .unwrap();
        prep_lease
    });

    // 2. Attempting to admit a Publish order with a forged / non-existent receipt_id MUST FAIL.
    let forged_receipt_id = Uuid::new_v4();
    let forged_lease = ws_store
        .acquire_publish(
            Target {
                sequence: 1,
                revision: main_rev.clone(),
            },
            forged_receipt_id,
        )
        .unwrap()
        .unwrap();
    rt.block_on(async {
        let mut agent_conn = cluster.connect("forge_agent").await.unwrap();
        let tx = agent_conn.transaction().await.unwrap();
        tx.execute(
            "SELECT set_config('forge.coding_owner', 'mission-control', true)",
            &[],
        )
        .await
        .unwrap();
        let err = tx
            .query_one(
                "SELECT forge_agent.admit_workspace_job($1,$2,$3,$4,$5,'Publish',$6)",
                &[
                    &"mission-control",
                    &"homelab",
                    &"agy",
                    &holder,
                    &forged_lease.lease,
                    &main_rev,
                ],
            )
            .await
            .unwrap_err();
        assert!(
            err.as_db_error()
                .map(|db| db.message().contains("missing verified publication receipt"))
                .unwrap_or(false),
            "unexpected SQL error: {err}"
        );
        tx.rollback().await.unwrap();
    });
    assert!(ws_store.settle_publish(forged_lease.lease).unwrap());

    // 3. Record an independently verified receipt derived from `prep_lease` and admit Publish order.
    let receipt_id = ws_store
        .record_verified_publish_receipt(prep_lease, &verification_digest, "forge-ci-verifier")
        .unwrap();
    let pub_lease = ws_store
        .acquire_publish(
            Target {
                sequence: 1,
                revision: main_rev.clone(),
            },
            receipt_id,
        )
        .unwrap()
        .unwrap();
    let (pub_job, pub_pod) = (Uuid::new_v4(), Uuid::new_v4());
    let publish_orders = ws_store.publish_orders();
    let PublishOrderObservation::Pending { grant } =
        publish_orders.admit_or_observe(&pub_lease).unwrap()
    else {
        panic!("expected Pending publish order from PublishOrders::admit_or_observe");
    };
    assert_eq!(grant.receipt_id, receipt_id);
    assert_eq!(grant.target_ref, "refs/heads/feature/agy");
    assert_eq!(grant.verification_digest, verification_digest);

    // 4. Supervisor binds the Publish Pod and resolves the independent VerifiedPublishReceipt.
    let GrantStoreResult::Bound(Some(bound)) = grants
        .execute(GrantStoreRequest::Bind {
            lease: pub_lease.lease,
            job: pub_job,
            pod: pub_pod,
        })
        .unwrap()
    else {
        panic!("expected Publish order to bind");
    };
    assert_eq!(bound["kind"], "Publish");
    let GrantStoreResult::VerifiedPublishReceipt(Some(raw_receipt)) = grants
        .execute(GrantStoreRequest::VerifiedPublishReceipt {
            lease: pub_lease.lease,
            job: pub_job,
            pod: pub_pod,
        })
        .unwrap()
    else {
        panic!("expected authoritative verified receipt");
    };
    let verified: VerifiedPublishReceipt = serde_json::from_value(raw_receipt).unwrap();
    assert_eq!(verified.receipt_id, receipt_id);
    assert_eq!(verified.source_lease, prep_lease);
    assert_eq!(verified.receipt.candidate, candidate_oid);

    // 5. Supervisor settles `published` via PgWriterGrants::Record (atomic order + kernel + outbox!).
    let outcome = json!({
        "status": "published",
        "ref_name": "refs/heads/feature/agy",
        "before_oid": before_oid,
        "after_oid": candidate_oid,
        "tree_sha": tree_sha,
        "verification_digest": verification_digest,
    });
    let evidence = json!({
        "pod": {
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "cicd",
                "uid": pub_pod,
                "ownerReferences": [{
                    "apiVersion": "batch/v1", "kind": "Job", "uid": pub_job, "controller": true
                }]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {
                "phase": "Succeeded",
                "containerStatuses": [{
                    "name": "writer",
                    "state": {"terminated": {
                        "exitCode": 0,
                        "finishedAt": "2026-12-11T12:05:00Z",
                        "message": outcome.to_string()
                    }}
                }]
            }
        },
        "outcome": outcome
    });
    assert!(matches!(
        grants
            .execute(GrantStoreRequest::Record {
                lease: pub_lease.lease,
                job: pub_job,
                pod: pub_pod,
                evidence: evidence.clone(),
            })
            .unwrap(),
        GrantStoreResult::Recorded(true)
    ));
    // Replay is idempotent and writes zero duplicate kernel/outbox rows.
    assert!(matches!(
        grants
            .execute(GrantStoreRequest::Record {
                lease: pub_lease.lease,
                job: pub_job,
                pod: pub_pod,
                evidence,
            })
            .unwrap(),
        GrantStoreResult::Recorded(true)
    ));

    let PublishOrderObservation::Published {
        ref_name,
        before_oid: obs_before,
        after_oid: obs_after,
        tree_sha: obs_tree,
        verification_digest: obs_digest,
    } = publish_orders.admit_or_observe(&pub_lease).unwrap()
    else {
        panic!("expected Published observation after atomic settlement");
    };
    assert_eq!(ref_name, "refs/heads/feature/agy");
    assert_eq!(obs_before, before_oid);
    assert_eq!(obs_after, candidate_oid);
    assert_eq!(obs_tree, tree_sha);
    assert_eq!(obs_digest, verification_digest);

    // Verify order is terminal AND PgKernelOutbox delivers exactly 1 branch.published guardian wakeup.
    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let result_status: String = admin
            .query_one(
                "SELECT result#>>'{outcome,status}' FROM forge_agent.workspace_job_orders WHERE lease=$1",
                &[&pub_lease.lease],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(result_status, "published");
    });

    let spy = SpyGuardianPublisher::default();
    let relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);
    let delivered = spy.0.lock().unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].stream(), GUARDIAN_STREAM);
    assert_eq!(delivered[0].subject(), GUARDIAN_MAIN_EVALUATE_SUBJECT);
    assert_eq!(
        delivered[0].kind,
        DeliveryKind::BranchPublished(BranchPublishedEvent {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid,
            after_oid: candidate_oid,
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("agy".into()),
        })
    );
}
