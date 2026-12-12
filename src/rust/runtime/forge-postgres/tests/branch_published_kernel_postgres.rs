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

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory, task::Task};
use forge_postgres::boot::{
    installed_workspace_proxy, installed_workspace_proxy_with_verifier,
    installed_workspace_publish_handoff, register_workspace_store, register_workspace_supervisor,
    DatabaseSessionFactory, PgWriterGrants, PublishOrderObservation,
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
    Assignment, BundleVerificationCompletion, FsVerificationReceiptReader, GrantClusterRequest,
    GrantClusterResult, GrantStoreRequest, GrantStoreResult, SyncOutcome, SyncScope, Target, Turn,
    VerifiedPublishReceipt,
};
use serde_json::json;
use sha2::{Digest, Sha256};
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
                .map(|db| db
                    .message()
                    .contains("missing verified publication receipt"))
                .unwrap_or(false),
            "unexpected SQL error: {err}"
        );
        tx.rollback().await.unwrap();
    });
    assert!(ws_store.settle_publish(forged_lease.lease).unwrap());

    // 3. Mismatched candidate_commit or candidate_tree fails closed with 42501; matching
    //    candidate records an independently verified receipt derived from `prep_lease` and admits Publish.
    let wrong_commit_err = ws_store
        .record_verified_publish_receipt(
            prep_lease,
            &verification_digest,
            "forge-ci-verifier",
            &"9".repeat(40),
            &tree_sha,
        )
        .unwrap_err();
    assert!(
        wrong_commit_err.contains("access denied:")
            && wrong_commit_err.contains("candidate mismatch"),
        "expected 42501 candidate_commit mismatch refusal, got: {wrong_commit_err}"
    );
    let wrong_tree_err = ws_store
        .record_verified_publish_receipt(
            prep_lease,
            &verification_digest,
            "forge-ci-verifier",
            &candidate_oid,
            &"8".repeat(40),
        )
        .unwrap_err();
    assert!(
        wrong_tree_err.contains("access denied:") && wrong_tree_err.contains("candidate mismatch"),
        "expected 42501 candidate_tree mismatch refusal, got: {wrong_tree_err}"
    );
    let receipt_id = ws_store
        .record_verified_publish_receipt(
            prep_lease,
            &verification_digest,
            "forge-ci-verifier",
            &candidate_oid,
            &tree_sha,
        )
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

#[derive(Clone, Default)]
struct ProductionClusterDouble {
    state: Arc<Mutex<ClusterDoubleState>>,
}

#[derive(Default)]
struct ClusterDoubleState {
    jobs: std::collections::BTreeMap<Uuid, (Uuid, Uuid, serde_json::Value)>,
    delivered_grants: Vec<(String, serde_json::Value, Option<serde_json::Value>)>,
}

impl ProductionClusterDouble {
    fn complete_pod(&self, lease: Uuid, outcome: serde_json::Value) {
        let mut guard = self.state.lock().unwrap();
        let (job, pod, specimen) = guard
            .jobs
            .get_mut(&lease)
            .expect("cluster double has bound job for lease");
        let (job, pod) = (*job, *pod);
        *specimen = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "cicd",
                "uid": pod,
                "ownerReferences": [{
                    "apiVersion": "batch/v1",
                    "kind": "Job",
                    "uid": job,
                    "controller": true
                }]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {
                "phase": "Succeeded",
                "containerStatuses": [{
                    "name": "writer",
                    "state": {"terminated": {
                        "exitCode": 0,
                        "finishedAt": "2026-12-11T12:15:00Z",
                        "message": outcome.to_string()
                    }}
                }]
            }
        });
    }
}

impl IoClient for ProductionClusterDouble {
    type Request = GrantClusterRequest;
    type Response = GrantClusterResult;
    type Error = String;

    fn execute(&self, request: GrantClusterRequest) -> Result<GrantClusterResult, String> {
        let mut guard = self.state.lock().unwrap();
        match request {
            GrantClusterRequest::EnsureJob { intent, bound } => {
                let entry = guard.jobs.entry(intent.lease).or_insert_with(|| {
                    let job = bound.unwrap_or_else(Uuid::new_v4);
                    let pod = Uuid::new_v4();
                    let specimen = json!({
                        "apiVersion": "v1",
                        "kind": "Pod",
                        "metadata": {"namespace": "cicd", "uid": pod},
                        "status": {"phase": "Running"}
                    });
                    (job, pod, specimen)
                });
                Ok(GrantClusterResult::Job(entry.0))
            }
            GrantClusterRequest::ObservePods { intent, .. } => {
                let (_, pod, specimen) = guard
                    .jobs
                    .get(&intent.lease)
                    .expect("EnsureJob runs before ObservePods");
                Ok(GrantClusterResult::Pods(vec![(*pod, specimen.clone())]))
            }
            GrantClusterRequest::Deliver {
                intent,
                grant,
                verified_receipt,
                ..
            } => {
                guard
                    .delivered_grants
                    .push((intent.kind, grant, verified_receipt));
                Ok(GrantClusterResult::Delivered)
            }
            GrantClusterRequest::ReadAttachment { .. } => {
                Err("unexpected attachment read in publish handoff test".into())
            }
        }
    }
}

#[test]
fn production_verification_handoff_records_receipt_admits_publish_and_refuses_unrecorded_in_pg16() {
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
    let agy_assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "agy".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-agy-proxy-smoke-workspace".into(),
        branch: "feature/agy".into(),
    };
    let agy_holder = agy_assignment.coordinator_id().unwrap();
    let main_rev = "e".repeat(40);
    let before_oid = "1".repeat(40);
    let checkpoint_oid = "2".repeat(40);
    let candidate_oid = "3".repeat(40);
    let tree_sha = "4".repeat(40);
    let verification_digest = "f".repeat(64);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Seed confirmed main target so the installed proxy discovers it on its first turn.
    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let seed_task = Uuid::new_v4();
        let seed_digest = "0".repeat(64);
        let seed_recipe = json!({
            "version": 2,
            "backend": "muse",
            "model": "external-runner",
            "resource_profile": "forge-external-db-v2",
            "mode": "implement",
            "generation_token_limit": null,
            "policy_digest": seed_digest
        });
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks (owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, recipe_digest, status, revision, review_required)
                 VALUES ('mission-control', 'homelab', $1, $1, 'handoff-target-seed', $2, $3, 'implement', 'codex-author', 'Seed', 'Seed', $4, $2, 'queued', 1, true)",
                &[&seed_task, &seed_digest, &main_rev, &seed_recipe],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.post_merge_verifications (owner_id, project_alias, source_kind, workflow_id, source_action_id, root_task_id, merge_commit, merge_tree, merge_receipt)
                 VALUES ('mission-control', 'homelab', 'external', gen_random_uuid(), gen_random_uuid(), $1, $2, repeat('f', 40), jsonb_build_object('receipt', jsonb_build_object('expected_main', $2::text)))",
                &[&seed_task, &main_rev],
            )
            .await
            .unwrap();
    });

    // Compose ONLY production entry points: installed proxy with verifier-receipt reader,
    // installed supervisor, and installed CLI handoff task.
    let results_dir = cluster.root.join("verification-results");
    std::fs::create_dir_all(&results_dir).unwrap();
    let verifier = FsVerificationReceiptReader::new(results_dir.clone()).unwrap();
    let proxy = installed_workspace_proxy_with_verifier(
        agent_pg.clone(),
        agy_assignment.clone(),
        agy_holder,
        verifier,
    )
    .unwrap();
    let handoff =
        installed_workspace_publish_handoff(agent_pg.clone(), agy_assignment.clone(), agy_holder)
            .unwrap();
    let fake_cluster = ProductionClusterDouble::default();
    let supervisor = Registry::new()
        .register(
            register_workspace_supervisor(
                DatabaseSessionFactory::new(supervisor_pg),
                fake_cluster.clone(),
            )
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();

    // 1. Production proxy admits Sync order; production supervisor binds and delivers Sync grant.
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);

    let prep_lease: Uuid = rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .query_one(
                "SELECT lease FROM forge_agent.workspace_job_orders WHERE agent='agy' AND intent->>'kind'='Sync'",
                &[],
            )
            .await
            .unwrap()
            .get(0)
    });

    // 2. Refusal proof A: driving the production completion entry point BEFORE `bundle_ready`
    //    fails closed and admits zero receipts and zero Publish orders.
    let early_err = handoff
        .run(BundleVerificationCompletion {
            source_lease: prep_lease,
            verification_digest: verification_digest.clone(),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: candidate_oid.clone(),
            candidate_tree: tree_sha.clone(),
        })
        .unwrap_err();
    assert!(
        early_err.contains("missing bundle-ready workspace verification input"),
        "expected missing bundle-ready refusal, got: {early_err}"
    );

    // 3. Refusal proof B: admission via the production installed proxy refuses a Publish lease
    //    whose receipt the verifier never recorded (no Publish order enters workspace_job_orders).
    let codex_assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-codex-proxy-smoke-workspace".into(),
        branch: "feature/codex".into(),
    };
    let codex_holder = codex_assignment.coordinator_id().unwrap();
    let unrecorded_receipt = Uuid::new_v4();
    let forged_publish_lease = Uuid::new_v4();
    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let forged_state = json!({
            "assignment": codex_assignment,
            "desired": {"sequence": 1, "revision": main_rev},
            "synced": null,
            "writer": {
                "Publish": {
                    "lease": forged_publish_lease,
                    "holder": codex_holder,
                    "target": {"sequence": 1, "revision": main_rev},
                    "verification_receipt_id": unrecorded_receipt
                }
            },
            "repair": null,
            "last_sync": null,
            "failures": 0
        });
        admin
            .execute(
                "INSERT INTO forge_agent.workspace_sync (owner_id, project_alias, agent, namespace, claim, state)
                 VALUES ('mission-control', 'homelab', 'codex', 'cicd', 'forge-codex-proxy-smoke-workspace', $1)",
                &[&forged_state],
            )
            .await
            .unwrap();
    });
    let codex_proxy =
        installed_workspace_proxy(agent_pg.clone(), codex_assignment, codex_holder).unwrap();
    let codex_err = codex_proxy.run(()).unwrap_err();
    assert!(
        codex_err
            .to_string()
            .contains("missing verified publication receipt"),
        "expected production proxy admission refusal for unrecorded receipt, got: {codex_err}"
    );
    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let count: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.workspace_job_orders WHERE agent='codex'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            count, 0,
            "forged Publish must not enter workspace_job_orders"
        );
    });

    // 4. Sync writer stops with `prepared` + VerificationBundle -> production supervisor records
    //    `bundle_ready` into `forge_agent.workspace_verification_inputs`.
    fake_cluster.complete_pod(
        prep_lease,
        json!({
            "status": "prepared",
            "checkout": {
                "attempt": {
                    "scope": agy_assignment.scope,
                    "lease": prep_lease,
                    "main_revision": main_rev
                },
                "assigned_branch": "feature/agy",
                "fetched_feature": before_oid,
                "checkpoint": checkpoint_oid,
                "candidate": candidate_oid,
                "candidate_tree": tree_sha,
                "bundle": {"bytes": 4096, "sha256": "b".repeat(64)}
            }
        }),
    );
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);
    // Sync lease stays fenced until verification completes.
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // 5. Verifier writes a genuine v4 pass receipt file (`branch/<canonical-slug>`, full
    //    native phase evidence) -> normal production `proxy.run(())` turn automatically derives
    //    the verifier-produced SHA-256 digest and verifier identity, invokes
    //    WorkspacePublishHandoffTask, promotes the fenced Sync lease to Publish, and admits the
    //    Publish order without any manual handoff call.
    let canonical_scope =
        forge_work::worker::agent_branch::branch_scope_for_branch(&agy_assignment.branch).unwrap();
    let phases = forge_ci_common::native_policy::native_phases_for_scope(&canonical_scope).unwrap();
    let checks: Vec<serde_json::Value> = phases
        .iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect();
    let evidence = forge_ci_common::native_policy::native_stage_evidence(
        &canonical_scope,
        &json!(checks),
        None,
    )
    .unwrap();
    let mut verifier_receipt_val = json!({
        "version": 4,
        "action_id": prep_lease.to_string(),
        "workflow_id": Uuid::new_v4().to_string(),
        "candidate_commit": candidate_oid,
        "candidate_tree": tree_sha,
        "expected_main": main_rev,
        "gate_manifest_sha256": forge_ci_common::native_policy::native_gate_contract(&canonical_scope).unwrap(),
        "verification_profile": forge_ci_common::native_policy::NATIVE_PROFILE,
        "correlation_id": Uuid::new_v4().to_string(),
        "branch_scope": canonical_scope,
        "request_sha256": "c".repeat(64),
        "checks": checks,
        "stages": [{"name": "cleanup", "status": "passed"}],
        "status": "passed",
        "failure": null,
        "cleanup_confirmed": true,
        "log_sha256": "d".repeat(64),
        "elapsed_ms": 1,
        "coverage": forge_ci_common::native_policy::native_coverage(&canonical_scope).unwrap(),
    });
    for (k, v) in evidence.as_object().unwrap() {
        verifier_receipt_val[k] = v.clone();
    }
    let receipt_path = results_dir.join(format!("{prep_lease}.json"));

    // 5a. Well-formed v4 pass receipts naming a DIFFERENT candidate_commit or candidate_tree
    //     fail closed at M0089 PostgreSQL candidate binding with zero Publish orders admitted.
    for (field, wrong_oid) in [
        ("candidate_commit", "9".repeat(40)),
        ("candidate_tree", "8".repeat(40)),
    ] {
        let mut wrong_receipt_val = verifier_receipt_val.clone();
        wrong_receipt_val[field] = json!(wrong_oid);
        std::fs::write(
            &receipt_path,
            serde_json::to_vec(&wrong_receipt_val).unwrap(),
        )
        .unwrap();
        let mismatch_err = proxy.run(()).unwrap_err();
        assert!(
            mismatch_err.to_string().contains("candidate mismatch"),
            "expected M0089 candidate mismatch for {field}, got: {mismatch_err}"
        );
        rt.block_on(async {
            let admin = cluster.connect("postgres").await.unwrap();
            let publish_count: i64 = admin
                .query_one(
                    "SELECT count(*) FROM forge_agent.workspace_job_orders WHERE agent='agy' AND intent->>'kind'='Publish'",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(
                publish_count, 0,
                "mismatched {field} must admit zero Publish orders"
            );
            let receipt_count: i64 = admin
                .query_one(
                    "SELECT count(*) FROM forge_kernel.workspace_publish_receipts WHERE source_lease=$1",
                    &[&prep_lease],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(
                receipt_count, 0,
                "mismatched {field} must record zero publish receipts"
            );
        });
    }

    let verifier_receipt = serde_json::to_vec(&verifier_receipt_val).unwrap();
    let verifier_digest = format!("{:x}", Sha256::digest(&verifier_receipt));
    std::fs::write(&receipt_path, &verifier_receipt).unwrap();
    let Turn::PublishPending(pub_lease) = proxy.run(()).unwrap() else {
        panic!("expected automatic PublishPending turn from verifier pass receipt");
    };
    assert_eq!(pub_lease.main_revision, main_rev);
    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin
            .query_one(
                "SELECT verification_digest, verified_by FROM forge_kernel.workspace_publish_receipts WHERE receipt_id=$1",
                &[&pub_lease.verification_receipt_id],
            )
            .await
            .unwrap();
        let stored_digest: String = row.get(0);
        let stored_verifier: String = row.get(1);
        assert_eq!(stored_digest, verifier_digest);
        assert_eq!(stored_verifier, "forge-ci-verifier:forge-sdlc-jenkins-v4");
    });

    // 6. Production supervisor binds Publish Pod and delivers order.json + DB-sourced receipt.
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    {
        let guard = fake_cluster.state.lock().unwrap();
        let (kind, _, projected_receipt) = guard
            .delivered_grants
            .last()
            .expect("delivered publish grant");
        assert_eq!(kind, "Publish");
        let verified: VerifiedPublishReceipt =
            serde_json::from_value(projected_receipt.clone().expect("DB-sourced receipt")).unwrap();
        assert_eq!(verified.receipt_id, pub_lease.verification_receipt_id);
        assert_eq!(verified.source_lease, prep_lease);
        assert_eq!(verified.receipt.candidate, candidate_oid);
        assert_eq!(verified.verification_digest, verifier_digest);
    }

    // 7. Publish Pod finishes -> production supervisor settles atomically -> production proxy
    //    observes Published and marks workspace synced -> PgKernelOutbox relays guardian wake.
    fake_cluster.complete_pod(
        pub_lease.lease,
        json!({
            "status": "published",
            "ref_name": "refs/heads/feature/agy",
            "before_oid": before_oid,
            "after_oid": candidate_oid,
            "tree_sha": tree_sha,
            "verification_digest": verifier_digest,
        }),
    );
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);
    assert_eq!(
        proxy.run(()).unwrap(),
        Turn::PublishFinished { current: true }
    );
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::UpToDate));

    let spy = SpyGuardianPublisher::default();
    let relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);
    let delivered = spy.0.lock().unwrap();
    assert_eq!(delivered.len(), 1);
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
