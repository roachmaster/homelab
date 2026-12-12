//! End-to-end offline proof of the production verification-completion -> Publish-order
//! handoff through `installed_workspace_proxy_with`, `register_workspace_supervisor`,
//! and `installed_workspace_publish_handoff_with` over `WorkspaceDatabase` + `SupervisorWire`.

use crate::boot::{
    installed_workspace_proxy_with, installed_workspace_proxy_with_verifier_transactions,
    installed_workspace_publish_handoff_with, register_workspace_supervisor,
    DatabaseSessionFactory, PublishOrderObservation,
};
use crate::io_client::workspace_fixture::{SupervisorWire, WorkspaceDatabase};
use crate::PgConfig;
use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory, task::Task};
use forge_work::worker::workspace_sync::{
    Assignment, BundleVerificationCompletion, FsVerificationReceiptReader, GrantClusterRequest,
    GrantClusterResult, SyncOutcome, SyncScope, Target, Turn, VerifiedPublishReceipt,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct FakeCluster {
    state: Arc<Mutex<FakeClusterState>>,
}

#[derive(Default)]
struct FakeClusterState {
    jobs: BTreeMap<Uuid, (Uuid, Uuid, Value)>,
    delivered: Vec<(String, Value, Option<Value>)>,
}

impl FakeCluster {
    fn complete_pod(&self, lease: Uuid, outcome: Value) {
        let mut guard = self.state.lock().unwrap();
        let (job, pod, specimen) = guard.jobs.get_mut(&lease).expect("bound lease");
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
                        "finishedAt": "2026-12-11T12:20:00Z",
                        "message": outcome.to_string()
                    }}
                }]
            }
        });
    }
}

impl IoClient for FakeCluster {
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
                let (_, pod, specimen) = guard.jobs.get(&intent.lease).expect("known job");
                Ok(GrantClusterResult::Pods(vec![(*pod, specimen.clone())]))
            }
            GrantClusterRequest::Deliver {
                intent,
                grant,
                verified_receipt,
                ..
            } => {
                guard.delivered.push((intent.kind, grant, verified_receipt));
                Ok(GrantClusterResult::Delivered)
            }
            GrantClusterRequest::ReadAttachment { .. } => Err("unexpected attachment read".into()),
        }
    }
}

#[test]
fn production_handoff_records_receipt_admits_publish_and_settles_through_installed_tasks() {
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
    let holder = assignment.coordinator_id().unwrap();
    let main_rev = "d".repeat(40);
    let before_oid = "1".repeat(40);
    let checkpoint_oid = "2".repeat(40);
    let candidate_oid = "3".repeat(40);
    let tree_sha = "4".repeat(40);
    let verification_digest = "a".repeat(64);

    let db = Arc::new(WorkspaceDatabase::assigned(assignment.clone()));
    db.desire(Target {
        sequence: 1,
        revision: main_rev.clone(),
    });
    let proxy = installed_workspace_proxy_with(assignment.clone(), holder, db.clone()).unwrap();
    let handoff =
        installed_workspace_publish_handoff_with(assignment.clone(), holder, db.clone()).unwrap();
    let cluster = FakeCluster::default();
    let supervisor = Registry::new()
        .register(
            register_workspace_supervisor(
                DatabaseSessionFactory::with_transport(
                    PgConfig {
                        user: "forge_workspace_supervisor".into(),
                        ..PgConfig::new("mission-control")
                    },
                    Arc::new(SupervisorWire(db.clone())),
                ),
                cluster.clone(),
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

    // 1. Proxy admits Sync; supervisor binds and delivers Sync grant.
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    let prep_lease = *db.orders().keys().next().unwrap();

    // 2. Refusal: completion before `bundle_ready` fails closed and creates no Publish order.
    let early = handoff
        .run(BundleVerificationCompletion {
            source_lease: prep_lease,
            verification_digest: verification_digest.clone(),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: candidate_oid.clone(),
            candidate_tree: tree_sha.clone(),
        })
        .unwrap_err();
    assert!(early.contains("missing bundle-ready"), "{early}");
    assert_eq!(db.orders().len(), 1);

    // 3. Supervisor records `prepared` with bundle -> `bundle_ready`.
    cluster.complete_pod(
        prep_lease,
        json!({
            "status": "prepared",
            "checkout": {
                "attempt": {
                    "scope": assignment.scope,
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
    assert!(db.verification_input(prep_lease).is_some());
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // 4. Candidate mismatch fails closed with zero Publish orders admitted; then matching
    //    production handoff records receipt, promotes lease to Publish, and admits Publish order.
    let wrong_commit = handoff
        .run(BundleVerificationCompletion {
            source_lease: prep_lease,
            verification_digest: verification_digest.clone(),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: "9".repeat(40),
            candidate_tree: tree_sha.clone(),
        })
        .unwrap_err();
    assert!(
        wrong_commit.contains("candidate mismatch"),
        "{wrong_commit}"
    );
    assert_eq!(db.orders().len(), 1);

    let wrong_tree = handoff
        .run(BundleVerificationCompletion {
            source_lease: prep_lease,
            verification_digest: verification_digest.clone(),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: candidate_oid.clone(),
            candidate_tree: "8".repeat(40),
        })
        .unwrap_err();
    assert!(wrong_tree.contains("candidate mismatch"), "{wrong_tree}");
    assert_eq!(db.orders().len(), 1);

    let outcome = handoff
        .run(BundleVerificationCompletion {
            source_lease: prep_lease,
            verification_digest: verification_digest.clone(),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: candidate_oid.clone(),
            candidate_tree: tree_sha.clone(),
        })
        .unwrap();
    let PublishOrderObservation::Pending { grant } = &outcome.observation else {
        panic!("expected Pending publish order");
    };
    assert_eq!(grant.receipt_id, outcome.receipt_id);
    assert_eq!(grant.target_ref, "refs/heads/feature/agy");
    assert_eq!(grant.verification_digest, verification_digest);
    assert_eq!(
        proxy.run(()).unwrap(),
        Turn::PublishPending(outcome.lease.clone())
    );

    // 5. Supervisor delivers Publish order + DB-sourced VerifiedPublishReceipt.
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    {
        let guard = cluster.state.lock().unwrap();
        let (kind, _, receipt_val) = guard.delivered.last().unwrap();
        assert_eq!(kind, "Publish");
        let verified: VerifiedPublishReceipt =
            serde_json::from_value(receipt_val.clone().expect("DB-sourced receipt")).unwrap();
        assert_eq!(verified.receipt_id, outcome.receipt_id);
        assert_eq!(verified.source_lease, prep_lease);
        assert_eq!(verified.receipt.candidate, candidate_oid);
    }

    // 6. Publish Pod succeeds -> supervisor records atomic settlement -> proxy marks synced.
    cluster.complete_pod(
        outcome.lease.lease,
        json!({
            "status": "published",
            "ref_name": "refs/heads/feature/agy",
            "before_oid": before_oid,
            "after_oid": candidate_oid,
            "tree_sha": tree_sha,
            "verification_digest": verification_digest,
        }),
    );
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);
    assert_eq!(
        proxy.run(()).unwrap(),
        Turn::PublishFinished { current: true }
    );
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::UpToDate));
}

#[test]
fn installed_proxy_automatically_triggers_handoff_from_verifier_receipt_without_manual_call() {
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
    let holder = assignment.coordinator_id().unwrap();
    let main_rev = "d".repeat(40);
    let before_oid = "1".repeat(40);
    let checkpoint_oid = "2".repeat(40);
    let candidate_oid = "3".repeat(40);
    let tree_sha = "4".repeat(40);

    let results_dir = std::env::temp_dir().join(format!(
        "forge-auto-handoff-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    std::fs::create_dir_all(&results_dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(results_dir.clone());

    let db = Arc::new(WorkspaceDatabase::assigned(assignment.clone()));
    db.desire(Target {
        sequence: 1,
        revision: main_rev.clone(),
    });
    let verifier = FsVerificationReceiptReader::new(results_dir.clone()).unwrap();
    let proxy = installed_workspace_proxy_with_verifier_transactions(
        assignment.clone(),
        holder,
        db.clone(),
        verifier,
    )
    .unwrap();
    let cluster = FakeCluster::default();
    let supervisor = Registry::new()
        .register(
            register_workspace_supervisor(
                DatabaseSessionFactory::with_transport(
                    PgConfig {
                        user: "forge_workspace_supervisor".into(),
                        ..PgConfig::new("mission-control")
                    },
                    Arc::new(SupervisorWire(db.clone())),
                ),
                cluster.clone(),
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

    // 1. Proxy admits Sync; supervisor binds and delivers Sync grant.
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    let prep_lease = *db.orders().keys().next().unwrap();

    // 2. A verifier receipt arriving BEFORE `bundle_ready` fails closed with zero Publish orders.
    let canonical_scope =
        forge_work::worker::agent_branch::branch_scope_for_branch(&assignment.branch).unwrap();
    let phases = forge_ci_common::native_policy::native_phases_for_scope(&canonical_scope).unwrap();
    let checks: Vec<Value> = phases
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
    let mut pass_receipt_val = json!({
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
        "request_sha256": "e".repeat(64),
        "checks": checks,
        "stages": [{"name": "cleanup", "status": "passed"}],
        "status": "passed",
        "failure": null,
        "cleanup_confirmed": true,
        "log_sha256": "f".repeat(64),
        "elapsed_ms": 1,
        "coverage": forge_ci_common::native_policy::native_coverage(&canonical_scope).unwrap(),
    });
    for (k, v) in evidence.as_object().unwrap() {
        pass_receipt_val[k] = v.clone();
    }
    let pass_receipt = serde_json::to_vec(&pass_receipt_val).unwrap();
    let expected_digest = format!("{:x}", Sha256::digest(&pass_receipt));
    let receipt_path = results_dir.join(format!("{prep_lease}.json"));
    std::fs::write(&receipt_path, &pass_receipt).unwrap();
    let early_err = proxy.run(()).unwrap_err();
    assert!(
        early_err.to_string().contains("missing bundle-ready"),
        "{early_err}"
    );
    assert_eq!(db.orders().len(), 1);
    std::fs::remove_file(&receipt_path).unwrap();

    // 3. Supervisor records `prepared` + bundle (`bundle_ready`).
    cluster.complete_pod(
        prep_lease,
        json!({
            "status": "prepared",
            "checkout": {
                "attempt": {
                    "scope": assignment.scope,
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
    assert!(db.verification_input(prep_lease).is_some());

    // 4. Failed verifier receipt leaves Sync fenced and admits zero Publish orders.
    let mut failed_receipt_val = pass_receipt_val.clone();
    failed_receipt_val["status"] = json!("failed");
    failed_receipt_val["failure"] = json!("unit_tests_failed");
    let failed_receipt = serde_json::to_vec(&failed_receipt_val).unwrap();
    std::fs::write(&receipt_path, &failed_receipt).unwrap();
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    assert_eq!(db.orders().len(), 1);

    // 4b. Well-formed v4 pass receipts naming a DIFFERENT candidate_commit or candidate_tree
    //     fail closed at the M0089 SQL boundary with zero Publish orders admitted.
    let mut wrong_commit_val = pass_receipt_val.clone();
    wrong_commit_val["candidate_commit"] = json!("9".repeat(40));
    std::fs::write(
        &receipt_path,
        serde_json::to_vec(&wrong_commit_val).unwrap(),
    )
    .unwrap();
    let wrong_commit_err = proxy.run(()).unwrap_err();
    assert!(
        wrong_commit_err.to_string().contains("candidate mismatch"),
        "{wrong_commit_err}"
    );
    assert_eq!(db.orders().len(), 1);

    let mut wrong_tree_val = pass_receipt_val.clone();
    wrong_tree_val["candidate_tree"] = json!("8".repeat(40));
    std::fs::write(&receipt_path, serde_json::to_vec(&wrong_tree_val).unwrap()).unwrap();
    let wrong_tree_err = proxy.run(()).unwrap_err();
    assert!(
        wrong_tree_err.to_string().contains("candidate mismatch"),
        "{wrong_tree_err}"
    );
    assert_eq!(db.orders().len(), 1);

    // 5. Genuine verifier-produced pass receipt causes normal `proxy.run(())` turn to
    //    automatically invoke WorkspacePublishHandoffTask with verifier-produced digest & identity.
    std::fs::write(&receipt_path, &pass_receipt).unwrap();
    let Turn::PublishPending(pub_lease) = proxy.run(()).unwrap() else {
        panic!("expected automatic PublishPending turn on passing verifier receipt");
    };
    assert_ne!(pub_lease.lease, prep_lease);
    assert_eq!(pub_lease.main_revision, main_rev);

    // 6. Supervisor delivers Publish order + DB-sourced VerifiedPublishReceipt carrying the
    //    exact verifier-produced digest, then settles `published` atomically.
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    {
        let guard = cluster.state.lock().unwrap();
        let (kind, _, receipt_val) = guard.delivered.last().unwrap();
        assert_eq!(kind, "Publish");
        let verified: VerifiedPublishReceipt =
            serde_json::from_value(receipt_val.clone().expect("DB-sourced receipt")).unwrap();
        assert_eq!(verified.receipt_id, pub_lease.verification_receipt_id);
        assert_eq!(verified.source_lease, prep_lease);
        assert_eq!(verified.verification_digest, expected_digest);
        assert_eq!(verified.receipt.candidate, candidate_oid);
    }

    cluster.complete_pod(
        pub_lease.lease,
        json!({
            "status": "published",
            "ref_name": "refs/heads/feature/agy",
            "before_oid": before_oid,
            "after_oid": candidate_oid,
            "tree_sha": tree_sha,
            "verification_digest": expected_digest,
        }),
    );
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);
    assert_eq!(
        proxy.run(()).unwrap(),
        Turn::PublishFinished { current: true }
    );
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::UpToDate));
}
