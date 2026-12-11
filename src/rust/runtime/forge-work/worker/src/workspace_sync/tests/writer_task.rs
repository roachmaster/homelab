//! Validate the read-only controller projection before constructing a Git writer.
use super::WorkspaceJobOrder;
use serde_json::json;
use uuid::Uuid;
const JOB: &str = "11200000-0000-4000-8000-000000000001";
const POD: &str = "11200000-0000-4000-8000-000000000002";

#[test]
fn corrupted_foreign_and_unbounded_orders_are_refused_at_admission() {
    let lease = Uuid::new_v4();
    let scope = json!({"owner":"mission-control","project":"homelab","agent":"codex"});
    let assignment = json!({"scope":scope,"namespace":"cicd","claim":"forge-codex-proxy-smoke-workspace","branch":"feature/codex"});
    let order = json!({"generation":1,"job_uid":JOB,"pod_uid":POD,"assignment":assignment,"lease":lease,"kind":"Sync","main":"a".repeat(40)});
    let parse = |bytes: &[u8], role: &str, agent: &str, id: Uuid| {
        WorkspaceJobOrder::read(bytes, role, agent, &id.to_string(), JOB, POD)
    };
    let bytes = serde_json::to_vec(&order).unwrap();
    assert!(
        WorkspaceJobOrder::read(
            &bytes[..],
            "workspace-job",
            "codex",
            &lease.to_string(),
            JOB,
            &Uuid::new_v4().to_string()
        )
        .is_err(),
        "recreated Pod reused the predecessor's grant"
    );
    assert!(
        WorkspaceJobOrder::read(
            &bytes[..],
            "workspace-job",
            "codex",
            &lease.to_string(),
            &Uuid::new_v4().to_string(),
            POD
        )
        .is_err(),
        "recreated Job reused the predecessor's grant"
    );
    assert!(parse(&bytes, "agent-proxy", "codex", lease).is_err());
    assert!(parse(&bytes, "workspace-job", "grok", lease).is_err());
    assert!(parse(&bytes, "workspace-job", "codex", Uuid::new_v4()).is_err());
    assert!(parse(b"{", "workspace-job", "codex", lease).is_err());
    assert!(parse(
        &vec![b' '; super::MAX_PROJECTED_BYTES + 1],
        "workspace-job",
        "codex",
        lease
    )
    .is_err());
    for (path, value) in [
        ("/main", "bad"),
        ("/assignment/scope/project", "other"),
        ("/assignment/scope/owner", "other"),
        ("/assignment/namespace", "default"),
        ("/assignment/claim", "forge-grok-proxy-smoke-workspace"),
    ] {
        let mut bad = order.clone();
        *bad.pointer_mut(path).unwrap() = value.into();
        assert!(parse(
            &serde_json::to_vec(&bad).unwrap(),
            "workspace-job",
            "codex",
            lease
        )
        .is_err());
    }
    // A repair projection may contain the full, confirmed conflict path list.
    let paths: Vec<_> = (0..1500)
        .map(|i| format!("src/modules/feature_{i}.rs"))
        .collect();
    let mut repair = order.clone();
    repair["kind"] = json!("Repair");
    repair["repair"] = json!({"task_id":Uuid::new_v4(),"conflict":{"main_revision":"a".repeat(40),"feature_revision":"b".repeat(40),"paths":paths}});
    let bytes = serde_json::to_vec(&repair).unwrap();
    assert!(bytes.len() > 16384);
    assert!(parse(&bytes, "workspace-job", "codex", lease).is_ok());
}

#[test]
fn a_feature_ref_race_schedules_fresh_verification_without_waiting_for_a_main_merge() {
    use super::classify;
    use crate::worker::workspace_sync::{CheckoutError, WriterMessage};
    let expected = "b".repeat(40);
    let observed = "c".repeat(40);
    let feature = classify(Err(CheckoutError::StaleFeatureLease {
        expected: expected.clone(),
        observed: observed.clone(),
    }))
    .unwrap();
    assert_eq!(feature, WriterMessage::Retry {
        reason: format!("assigned feature ref changed from {expected} to {observed}; fresh verification required"),
    });
    assert_eq!(
        classify(Err(CheckoutError::RemoteChanged {
            observed: observed.clone()
        }))
        .unwrap(),
        WriterMessage::RemoteChanged { observed }
    );
}

#[test]
fn supervisor_grant_task_projects_verified_publish_receipt_and_records_published_stop() {
    use crate::worker::workspace_sync::{
        Assignment, CheckoutReceipt, GrantClusterRequest, GrantClusterResult, GrantStoreRequest,
        GrantStoreResult, PendingWriter, PublishGrant, SyncAttempt, SyncScope,
        VerifiedPublishReceipt, WorkspaceGrantTask, WriterIntent,
    };
    use forge_core::{io_client::IoClient, task::Task};
    use serde_json::Value;
    use std::sync::Mutex;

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
    let lease = Uuid::new_v4();
    let source_lease = Uuid::new_v4();
    let job = Uuid::new_v4();
    let pod = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    let main = "a".repeat(40);
    let before_oid = "1".repeat(40);
    let after_oid = "2".repeat(40);
    let tree_sha = "3".repeat(40);
    let digest = "4".repeat(64);
    let intent = WriterIntent {
        assignment: assignment.clone(),
        lease,
        main: main.clone(),
        kind: "Publish".into(),
        repair: None,
        publish: Some(PublishGrant {
            receipt_id,
            target_ref: "refs/heads/feature/agy".into(),
            verification_digest: digest.clone(),
        }),
    };
    let verified = VerifiedPublishReceipt {
        receipt_id,
        lease,
        source_lease,
        target_ref: "refs/heads/feature/agy".into(),
        verification_digest: digest.clone(),
        receipt: CheckoutReceipt {
            attempt: SyncAttempt {
                scope: assignment.scope.clone(),
                lease: source_lease,
                main_revision: main.clone(),
            },
            assigned_branch: "feature/agy".into(),
            fetched_feature: before_oid.clone(),
            checkpoint: "5".repeat(40),
            candidate: after_oid.clone(),
            candidate_tree: tree_sha.clone(),
            bundle: None,
        },
    };

    struct FakeStore {
        pending: Mutex<Vec<PendingWriter>>,
        verified_receipt: Mutex<Option<Value>>,
        recorded: Mutex<Vec<Value>>,
    }
    impl IoClient for FakeStore {
        type Request = GrantStoreRequest;
        type Response = GrantStoreResult;
        type Error = String;
        fn execute(&self, req: GrantStoreRequest) -> Result<GrantStoreResult, String> {
            match req {
                GrantStoreRequest::Pending => Ok(GrantStoreResult::Pending(
                    self.pending.lock().unwrap().clone(),
                )),
                GrantStoreRequest::Bind { lease, job, pod } => {
                    let order = self.pending.lock().unwrap()[0].clone();
                    let mut grant = serde_json::to_value(&order.intent).unwrap();
                    grant["job_uid"] = json!(job);
                    grant["pod_uid"] = json!(pod);
                    grant["generation"] = json!(order.generation);
                    assert_eq!(order.intent.lease, lease);
                    Ok(GrantStoreResult::Bound(Some(grant)))
                }
                GrantStoreRequest::VerifiedPublishReceipt { .. } => {
                    Ok(GrantStoreResult::VerifiedPublishReceipt(
                        self.verified_receipt.lock().unwrap().clone(),
                    ))
                }
                GrantStoreRequest::Record { evidence, .. } => {
                    self.recorded.lock().unwrap().push(evidence);
                    Ok(GrantStoreResult::Recorded(true))
                }
                GrantStoreRequest::Probe { .. } => {
                    Ok(GrantStoreResult::Probed { new_alert: false })
                }
            }
        }
    }

    struct FakeCluster {
        job: Uuid,
        pod: Uuid,
        pod_specimen: Mutex<Value>,
        delivered: Mutex<Vec<(Value, Option<Value>)>>,
    }
    impl IoClient for FakeCluster {
        type Request = GrantClusterRequest;
        type Response = GrantClusterResult;
        type Error = String;
        fn execute(&self, req: GrantClusterRequest) -> Result<GrantClusterResult, String> {
            match req {
                GrantClusterRequest::EnsureJob { .. } => Ok(GrantClusterResult::Job(self.job)),
                GrantClusterRequest::ObservePods { .. } => Ok(GrantClusterResult::Pods(vec![(
                    self.pod,
                    self.pod_specimen.lock().unwrap().clone(),
                )])),
                GrantClusterRequest::Deliver {
                    grant,
                    verified_receipt,
                    ..
                } => {
                    self.delivered
                        .lock()
                        .unwrap()
                        .push((grant, verified_receipt));
                    Ok(GrantClusterResult::Delivered)
                }
                GrantClusterRequest::ReadAttachment { .. } => Err("unexpected attachment".into()),
            }
        }
    }

    // 1. Tampered verified receipt (wrong digest) is refused before delivery.
    let mut bad_receipt = verified.clone();
    bad_receipt.verification_digest = "9".repeat(64);
    let task = WorkspaceGrantTask {
        store: FakeStore {
            pending: Mutex::new(vec![PendingWriter {
                generation: 2,
                intent: intent.clone(),
                job_uid: None,
                pod_uid: None,
            }]),
            verified_receipt: Mutex::new(Some(serde_json::to_value(&bad_receipt).unwrap())),
            recorded: Mutex::new(Vec::new()),
        },
        cluster: FakeCluster {
            job,
            pod,
            pod_specimen: Mutex::new(json!({"status": {"phase": "Pending"}})),
            delivered: Mutex::new(Vec::new()),
        },
    };
    let refused = task.run(()).unwrap();
    assert_eq!(refused.refused, 1);
    assert_eq!(refused.delivered, 0);
    assert!(task.cluster.delivered.lock().unwrap().is_empty());

    // 2. Valid authoritative receipt delivers both order.json and verified-receipt.json.
    *task.store.verified_receipt.lock().unwrap() = Some(serde_json::to_value(&verified).unwrap());
    let delivered = task.run(()).unwrap();
    assert_eq!(delivered.delivered, 1);
    assert_eq!(delivered.refused, 0);
    {
        let items = task.cluster.delivered.lock().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0["kind"], "Publish");
        assert!(items[0].0["publish"].get("receipt").is_none());
        assert_eq!(
            items[0].1.as_ref().unwrap()["receipt"]["candidate"],
            after_oid
        );
    }

    // 3. Once the bound Pod stops with Succeeded + matching `published` termination message,
    //    the supervisor forwards it to GrantStoreRequest::Record for atomic settlement.
    let outcome = json!({
        "status": "published",
        "ref_name": "refs/heads/feature/agy",
        "before_oid": before_oid,
        "after_oid": after_oid,
        "tree_sha": tree_sha,
        "verification_digest": digest,
    });
    *task.store.pending.lock().unwrap() = vec![PendingWriter {
        generation: 2,
        intent,
        job_uid: Some(job),
        pod_uid: Some(pod),
    }];
    *task.cluster.pod_specimen.lock().unwrap() = json!({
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
                    "finishedAt": "2026-12-11T15:00:00Z",
                    "message": outcome.to_string()
                }}
            }]
        }
    });
    let recorded = task.run(()).unwrap();
    assert_eq!(recorded.recorded, 1);
    assert_eq!(recorded.refused, 0);
    let recorded_items = task.store.recorded.lock().unwrap();
    assert_eq!(recorded_items.len(), 1);
    assert_eq!(recorded_items[0]["outcome"], outcome);
}
