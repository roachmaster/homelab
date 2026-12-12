//! Installed supervisor flow: pending jobs, writer exits, and the scenarios they drive.
use super::super::{cluster::Cluster, service::compose};
use super::fixture::{done, grok_assignment, template, JOB, OTHER, POD};
use super::kube_wire::Wire;
use forge_core::{io_client::IoClient, provider::Factory, task::Task};
use forge_postgres::{
    boot::{installed_workspace_proxy_with, DatabaseSessionFactory},
    io_client::workspace_fixture::{SupervisorWire, WorkspaceDatabase},
    PgConfig,
};
use forge_work::worker::workspace_sync::{Assignment, Settlement, SyncOutcome, Target, Turn};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// Drive the installed supervisor using only pending database rows. It discovers
/// the order itself and retains the simulated Kubernetes objects across polls.
#[derive(Default)]
pub(crate) struct PendingJobs {
    api: Wire,
}

impl PendingJobs {
    pub(crate) fn observe(&self, db: Arc<WorkspaceDatabase>) -> (usize, Value, Value) {
        {
            let mut state = self.api.0.lock().unwrap();
            if state.map.is_null() {
                state.map = json!({"kind":"ConfigMap","metadata":{
                    "namespace":"cicd","name":"forge-grok-writer-grant","resourceVersion":"1"
                }});
            }
        }
        let sessions = DatabaseSessionFactory::with_transport(
            PgConfig {
                user: "forge_workspace_supervisor".into(),
                ..PgConfig::new("mission-control")
            },
            Arc::new(SupervisorWire(db)),
        );
        let cluster = Cluster {
            api: self.api.clone(),
            template: Arc::new(template()),
            reports: std::env::temp_dir().join("forge-unused-pending-job-attachments"),
        };
        let outcome = compose(sessions, cluster).unwrap().run(()).unwrap();
        assert_eq!(outcome.delivered, 1);
        let state = self.api.0.lock().unwrap();
        let grant =
            serde_json::from_str(state.map["data"]["order.json"].as_str().unwrap()).unwrap();
        (state.creates, state.job.clone().unwrap(), grant)
    }
}

#[derive(Debug)]
struct GrantEvidence {
    denied: Turn,
    orders_before_rival: usize,
    orders_after_rival: usize,
    job_creations: usize,
    projected: Value,
    lease: String,
    settlement: Turn,
    alerts: Vec<(String, String)>,
    turns_while_unknown: Vec<Turn>,
}
#[derive(Clone, Copy, PartialEq)]
enum WriterExit {
    Prepared,
    LegacyPrepared,
    Conflict,
    WideConflict,
    Oom,
    ForegroundOom,
}

fn installed_flow(exit: WriterExit) -> GrantEvidence {
    let oom = matches!(exit, WriterExit::Oom | WriterExit::ForegroundOom);
    let wide = exit == WriterExit::WideConflict;
    let prepared = matches!(exit, WriterExit::Prepared | WriterExit::LegacyPrepared);
    let assignment = grok_assignment();
    let main = "a".repeat(40);
    let db = Arc::new(WorkspaceDatabase::assigned(assignment.clone()));
    db.desire(Target {
        sequence: 1,
        revision: main.clone(),
    });
    let owner = assignment.coordinator_id().unwrap();
    let proxy = installed_workspace_proxy_with(assignment.clone(), owner, db.clone()).unwrap();
    let rival =
        installed_workspace_proxy_with(assignment.clone(), OTHER.parse().unwrap(), db.clone())
            .unwrap();
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    let orders_before_rival = db.orders().len();
    let denied = rival.run(()).unwrap();
    let orders_after_rival = db.orders().len();
    assert_eq!(denied, Turn::Sync(SyncOutcome::Busy));
    let lease = *db.orders().keys().next().unwrap();
    let reports = std::env::temp_dir().join(format!("forge-supervisor-{lease}"));
    let directory = reports.join("grok");
    std::fs::create_dir_all(&directory).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(reports.clone());
    let api = Wire::default();
    api.0.lock().unwrap().map = json!({"kind":"ConfigMap","metadata":{"namespace":"cicd","name":"forge-grok-writer-grant","resourceVersion":"1"}});
    let sessions = DatabaseSessionFactory::with_transport(
        PgConfig {
            user: "forge_workspace_supervisor".into(),
            ..PgConfig::new("mission-control")
        },
        Arc::new(SupervisorWire(db.clone())),
    );
    let supervisor = compose(
        sessions,
        Cluster {
            api: api.clone(),
            template: Arc::new(template()),
            reports,
        },
    )
    .unwrap();
    for _ in 0..2 {
        assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    }
    {
        let mut state = api.0.lock().unwrap();
        assert_eq!((state.creates, state.writes), (1, 1));
        let grant: Value =
            serde_json::from_str(state.map["data"]["order.json"].as_str().unwrap()).unwrap();
        assert_eq!(grant["assignment"], json!(assignment));
        assert_eq!(grant["lease"], json!(lease));
        assert_eq!(grant["job_uid"], JOB);
        assert_eq!(grant["pod_uid"], POD);
        state.pod.as_mut().unwrap()["metadata"]["uid"] = json!(OTHER);
    }
    assert_eq!(supervisor.run(()).unwrap().waiting, 1);
    let mut alerts = vec![];
    let mut turns_while_unknown = vec![];
    api.0.lock().unwrap().pod.as_mut().unwrap()["metadata"]["uid"] = json!(POD);
    api.0.lock().unwrap().pod.as_mut().unwrap()["status"] =
        json!({"phase":"Unknown","reason":"NodeLost"});
    db.probe_replies(&["tracking", "new_alert", "already_alerted"]);
    for _ in 0..3 {
        let probe = supervisor.run(()).unwrap();
        assert_eq!(probe.delivered, 0);
        assert_eq!(probe.recorded, 0);
        assert_eq!(probe.waiting, 1);
        alerts.extend(
            probe
                .new_stall_alerts
                .into_iter()
                .map(|(agent, lease)| (agent, lease.to_string())),
        );
        turns_while_unknown.push(rival.run(()).unwrap());
    }
    if exit == WriterExit::ForegroundOom {
        {
            let mut state = api.0.lock().unwrap();
            state.job.as_mut().unwrap()["metadata"]["deletionTimestamp"] =
                json!("2026-12-05T07:01:00Z");
            let pod = state.pod.as_mut().unwrap();
            pod["status"] = json!({"phase":"Running","containerStatuses":[{"name":"writer","state":{"running":{}}}]});
        }
        let waiting = supervisor.run(()).unwrap();
        assert_eq!(
            (waiting.waiting, waiting.recorded, waiting.delivered),
            (1, 0, 0)
        );
        assert_eq!(rival.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
        // Kubernetes can remove the Job before the terminal Pod is observed.
        api.0.lock().unwrap().job = None;
        let waiting = supervisor.run(()).unwrap();
        assert_eq!(
            (waiting.waiting, waiting.recorded, waiting.delivered),
            (1, 0, 0)
        );
        assert_eq!(rival.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
        api.0.lock().unwrap().pod.as_mut().unwrap()["metadata"]["deletionTimestamp"] =
            json!("2026-12-05T07:01:01Z");
    }
    let paths: Vec<String> = if wide {
        (0..600).map(|i| format!("src/item-{i:04}.rs")).collect()
    } else {
        vec!["src/lib.rs".into()]
    };
    let mut changes = if prepared {
        json!({"status":"prepared","checkout":{"attempt":{"scope":assignment.scope,"lease":lease,"main_revision":main},
        "assigned_branch":assignment.branch,"fetched_feature":"f".repeat(40),"checkpoint":"b".repeat(40),"candidate":"c".repeat(40),"candidate_tree":"d".repeat(40)}})
    } else {
        json!({"status":"conflict","conflict":{"main_revision":main,"feature_revision":"f".repeat(40),"paths":paths}})
    };
    if exit == WriterExit::Prepared {
        changes["checkout"]["bundle"] = json!({"bytes": 8192, "sha256": "e".repeat(64)});
    }
    let mut receipt = changes.clone();
    let mut body = Vec::new();
    if wide {
        let mut termination = Vec::new();
        let message = serde_json::from_value(changes.clone()).unwrap();
        forge_work::worker::workspace_sync::write_termination(
            &message,
            &mut body,
            &mut termination,
        )
        .unwrap();
        receipt = serde_json::from_slice(&termination).unwrap();
        assert!(receipt["conflict_bytes"].as_u64().unwrap() > 4096);
    }
    {
        let mut state = api.0.lock().unwrap();
        let p = state.pod.as_mut().unwrap();
        p["metadata"]["uid"] = json!(POD);
        p["status"] = json!({"phase":"Succeeded","containerStatuses":[done("writer",Some(&receipt))],"initContainerStatuses":[{"name":"verify-writer","state":{"running":{}}}]});
        if oom {
            p["status"]["phase"] = json!("Failed");
            let mut terminated = done("writer", None);
            terminated["state"]["terminated"]["reason"] = json!("OOMKilled");
            terminated["state"]["terminated"]["exitCode"] = json!(137);
            p["status"]["containerStatuses"] = json!([terminated]);
        }
    }
    assert_eq!(supervisor.run(()).unwrap().refused, 1);
    assert_eq!(rival.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
    api.0.lock().unwrap().pod.as_mut().unwrap()["status"]["initContainerStatuses"] =
        json!([done("verify-writer", None)]);
    if wide {
        let bytes = body.strip_suffix(b"\n").unwrap();
        forge_work::worker::workspace_sync::persist_writer_attachment(
            &directory,
            OTHER.parse().unwrap(),
            bytes,
        )
        .unwrap();
        assert_eq!(supervisor.run(()).unwrap().refused, 1);
        let mut corrupt = bytes.to_vec();
        let index = corrupt.windows(8).position(|s| s == b"item-000").unwrap();
        corrupt[index] = b'x';
        forge_work::worker::workspace_sync::persist_writer_attachment(
            &directory,
            POD.parse().unwrap(),
            &corrupt,
        )
        .unwrap();
        assert_eq!(supervisor.run(()).unwrap().refused, 1);
        forge_work::worker::workspace_sync::persist_writer_attachment(
            &directory,
            POD.parse().unwrap(),
            bytes,
        )
        .unwrap();
    }
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);
    assert_eq!(supervisor.run(()).unwrap().recorded, 0);
    let input = db.verification_input(lease);
    if exit == WriterExit::Prepared {
        assert_eq!(input.unwrap(), changes["checkout"]);
    } else {
        assert!(input.is_none());
    }
    let settlement = proxy.run(()).unwrap();
    if oom {
        assert_eq!(
            settlement,
            Turn::Sync(SyncOutcome::Settled(Settlement::RetryScheduled))
        );
        assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
        let orders = db.orders();
        assert_eq!(orders.len(), 2);
        assert!(orders.iter().any(|(next, intent)| *next != lease
            && intent["kind"] == "Sync"
            && intent["assignment"] == json!(assignment)));
    } else if prepared {
        assert_eq!(settlement, Turn::Sync(SyncOutcome::Pending));
        assert_eq!(rival.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
    } else {
        assert_eq!(
            settlement,
            Turn::Sync(SyncOutcome::Settled(Settlement::RepairQueued {
                task_id: lease
            }))
        );
        let repair = proxy.run(()).unwrap();
        let Turn::RepairPending(r) = &repair else {
            panic!("no owner repair")
        };
        assert_eq!(r.assignment, assignment);
        assert_eq!(r.repair.task_id, lease);
        assert_eq!(r.repair.conflict.paths, paths);
        assert_eq!(r.repair.conflict.main_revision, main);
        assert_eq!(r.repair.conflict.feature_revision, "f".repeat(40));
        assert_eq!(proxy.run(()).unwrap(), repair);
        assert_eq!(db.orders().len(), 2);
    }
    let state = api.0.lock().unwrap();
    assert_eq!((state.creates, state.writes), (1, 1));
    GrantEvidence {
        denied,
        alerts,
        turns_while_unknown,
        orders_before_rival,
        orders_after_rival,
        job_creations: state.creates,
        projected: serde_json::from_str(state.map["data"]["order.json"].as_str().unwrap()).unwrap(),
        lease: lease.to_string(),
        settlement,
    }
}
#[test]
fn conflict_from_the_bound_container_reaches_one_branch_owner_repair() {
    installed_flow(WriterExit::Conflict);
}
#[test]
fn an_oom_with_a_live_init_container_holds_the_writer_then_schedules_one_operational_retry() {
    installed_flow(WriterExit::Oom);
}

#[test]
fn deleting_or_absent_job_keeps_its_writer_until_the_original_terminal_pod_can_be_observed() {
    installed_flow(WriterExit::ForegroundOom);
}

#[test]
fn a_finished_checkout_keeps_the_lease_until_independent_verification() {
    installed_flow(WriterExit::Prepared);
    installed_flow(WriterExit::LegacyPrepared);
}

#[test]
fn installed_workspace_control_and_supervisor_complete_publish_handoff_on_verifier_pass() {
    use crate::workspace_wake::CoordinatorHealth;
    use forge_postgres::boot::installed_workspace_proxy_with_verifier_transactions;
    use forge_work::worker::workspace_sync::{FsVerificationReceiptReader, VerifiedPublishReceipt};
    use sha2::{Digest, Sha256};
    use std::os::unix::net::UnixStream;

    let assignment = grok_assignment();
    let main = "a".repeat(40);
    let before = "f".repeat(40);
    let checkpoint = "b".repeat(40);
    let candidate = "c".repeat(40);
    let tree = "d".repeat(40);

    let db = Arc::new(WorkspaceDatabase::assigned(assignment.clone()));
    db.desire(Target {
        sequence: 1,
        revision: main.clone(),
    });
    let owner = assignment.coordinator_id().unwrap();

    let results_dir = std::env::temp_dir().join(format!(
        "forge-host-verifier-results-{}-{}",
        std::process::id(),
        owner
    ));
    std::fs::create_dir_all(&results_dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(results_dir.clone());

    let verifier = FsVerificationReceiptReader::new(results_dir.clone()).unwrap();
    let proxy = installed_workspace_proxy_with_verifier_transactions(
        assignment.clone(),
        owner,
        db.clone(),
        verifier,
    )
    .unwrap();

    let api = Wire::default();
    api.0.lock().unwrap().map = json!({
        "kind": "ConfigMap",
        "metadata": {
            "namespace": "cicd",
            "name": "forge-grok-writer-grant",
            "resourceVersion": "1"
        }
    });
    let sessions = DatabaseSessionFactory::with_transport(
        PgConfig {
            user: "forge_workspace_supervisor".into(),
            ..PgConfig::new("mission-control")
        },
        Arc::new(SupervisorWire(db.clone())),
    );
    let supervisor = compose(
        sessions,
        Cluster {
            api: api.clone(),
            template: Arc::new(template()),
            reports: results_dir.join("unused-reports"),
        },
    )
    .unwrap();

    let mut health = CoordinatorHealth::default();
    let mut trigger_turn = |expected_ok: bool| {
        let (mut client, server) = UnixStream::pair().unwrap();
        use std::io::{Read, Write};
        client.write_all(b"T").unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        health.handle(server, &proxy).unwrap();
        let mut reply = [0u8; 1];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(reply == *b"K", expected_ok);
    };

    // 1. Coordinator turn admits Sync; supervisor spawns Job and delivers Sync grant.
    trigger_turn(true);
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    let prep_lease = *db.orders().keys().next().unwrap();

    // 2. Writer completes `prepared` with bundle; supervisor records `bundle_ready`.
    let prepared = json!({
        "status": "prepared",
        "checkout": {
            "attempt": {"scope": assignment.scope, "lease": prep_lease, "main_revision": main},
            "assigned_branch": assignment.branch,
            "fetched_feature": before,
            "checkpoint": checkpoint,
            "candidate": candidate,
            "candidate_tree": tree,
            "bundle": {"bytes": 8192, "sha256": "e".repeat(64)}
        }
    });
    {
        let mut state = api.0.lock().unwrap();
        let p = state.pod.as_mut().unwrap();
        p["metadata"]["uid"] = json!(POD);
        p["status"] = json!({
            "phase": "Succeeded",
            "containerStatuses": [done("writer", Some(&prepared))],
            "initContainerStatuses": [done("verify-writer", None)]
        });
    }
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);
    assert!(db.verification_input(prep_lease).is_some());
    // Still no verifier receipt: coordinator stays pending with 1 order.
    trigger_turn(true);
    assert_eq!(db.orders().len(), 1);

    // 3. A receipt carrying a raw Git branch name (`feature/grok`) is rejected by the
    //    canonical scope check with zero Publish orders admitted. Then a genuine v4
    //    verifier-contract receipt (`branch/<canonical-slug>`, full native phase evidence)
    //    written into mounted results_dir automatically drives WorkspacePublishHandoffTask
    //    and admits the Publish order on the next coordinator turn.
    use forge_ci_common::native_policy::{
        native_coverage, native_gate_contract, native_phases_for_scope, native_stage_evidence,
        NATIVE_PROFILE,
    };
    use forge_work::worker::agent_branch::branch_scope_for_branch;

    let canonical_scope = branch_scope_for_branch(&assignment.branch).unwrap();
    assert!(canonical_scope.starts_with("branch/feature-grok-"));
    let phases = native_phases_for_scope(&canonical_scope).unwrap();
    let checks: Vec<Value> = phases
        .iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect();
    let evidence = native_stage_evidence(&canonical_scope, &json!(checks), None).unwrap();
    let mut verifier_receipt_val = json!({
        "version": 4,
        "action_id": prep_lease.to_string(),
        "workflow_id": JOB,
        "candidate_commit": candidate,
        "candidate_tree": tree,
        "expected_main": main,
        "gate_manifest_sha256": native_gate_contract(&canonical_scope).unwrap(),
        "verification_profile": NATIVE_PROFILE,
        "correlation_id": POD,
        "branch_scope": canonical_scope,
        "request_sha256": "1".repeat(64),
        "checks": checks,
        "stages": [{"name": "cleanup", "status": "passed"}],
        "status": "passed",
        "failure": null,
        "cleanup_confirmed": true,
        "log_sha256": "2".repeat(64),
        "elapsed_ms": 1,
        "coverage": native_coverage(&canonical_scope).unwrap(),
    });
    for (k, v) in evidence.as_object().unwrap() {
        verifier_receipt_val[k] = v.clone();
    }

    let mut raw_branch_receipt = verifier_receipt_val.clone();
    raw_branch_receipt["branch_scope"] = json!("feature/grok");
    let receipt_path = results_dir.join(format!("{prep_lease}.json"));
    std::fs::write(
        &receipt_path,
        serde_json::to_vec(&raw_branch_receipt).unwrap(),
    )
    .unwrap();
    trigger_turn(false);
    assert_eq!(db.orders().len(), 1);

    // Well-formed v4 receipts naming a different candidate_commit or candidate_tree
    // must fail closed at the M0089 SQL boundary with zero Publish orders admitted.
    let mut wrong_commit_receipt = verifier_receipt_val.clone();
    wrong_commit_receipt["candidate_commit"] = json!("9".repeat(40));
    std::fs::write(
        &receipt_path,
        serde_json::to_vec(&wrong_commit_receipt).unwrap(),
    )
    .unwrap();
    trigger_turn(false);
    assert_eq!(db.orders().len(), 1);

    let mut wrong_tree_receipt = verifier_receipt_val.clone();
    wrong_tree_receipt["candidate_tree"] = json!("8".repeat(40));
    std::fs::write(
        &receipt_path,
        serde_json::to_vec(&wrong_tree_receipt).unwrap(),
    )
    .unwrap();
    trigger_turn(false);
    assert_eq!(db.orders().len(), 1);

    let verifier_receipt = serde_json::to_vec(&verifier_receipt_val).unwrap();
    let expected_digest = format!("{:x}", Sha256::digest(&verifier_receipt));
    std::fs::write(&receipt_path, &verifier_receipt).unwrap();
    trigger_turn(true);
    assert_eq!(db.orders().len(), 2);

    // Reset simulated Kube API for the newly admitted Publish Job and advance supervisor.
    {
        let mut state = api.0.lock().unwrap();
        state.job = None;
        state.pod = None;
        state.map["metadata"]["resourceVersion"] = json!("2");
    }
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    let projected_receipt: VerifiedPublishReceipt = {
        let state = api.0.lock().unwrap();
        let raw = state.map["data"]["verified-receipt.json"].as_str().unwrap();
        serde_json::from_str(raw).unwrap()
    };
    assert_eq!(projected_receipt.source_lease, prep_lease);
    assert_eq!(projected_receipt.verification_digest, expected_digest);
    assert_eq!(projected_receipt.target_ref, "refs/heads/feature/grok");
    assert_eq!(projected_receipt.receipt.candidate, candidate);

    // 4. Publish writer completes -> supervisor records atomic settlement -> coordinator finishes.
    let published = json!({
        "status": "published",
        "ref_name": "refs/heads/feature/grok",
        "before_oid": before,
        "after_oid": candidate,
        "tree_sha": tree,
        "verification_digest": expected_digest,
    });
    {
        let mut state = api.0.lock().unwrap();
        let p = state.pod.as_mut().unwrap();
        p["status"] = json!({
            "phase": "Succeeded",
            "containerStatuses": [done("writer", Some(&published))],
            "initContainerStatuses": [done("verify-writer", None)]
        });
    }
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);
    trigger_turn(true);
}

#[test]
fn a_stale_controller_cannot_recreate_a_bound_job_or_replace_a_newer_projection() {
    use forge_work::worker::workspace_sync::{GrantClusterRequest, WriterIntent};
    let api = Wire::default();
    let cluster = Cluster {
        api: api.clone(),
        template: Arc::new(template()),
        reports: "/nonexistent-test-reports".into(),
    };
    let intent:WriterIntent=serde_json::from_value(json!({"assignment":{"scope":{"owner":"mission-control","project":"homelab","agent":"grok"},"namespace":"cicd","claim":"forge-grok-proxy-smoke-workspace","branch":"feature/grok"},
        "kind":"Sync","lease":OTHER,"main":"a".repeat(40),"repair":null})).unwrap();
    assert!(matches!(cluster.execute(GrantClusterRequest::EnsureJob {
        intent:intent.clone(),bound:Some(JOB.parse().unwrap())
    }),Ok(forge_work::worker::workspace_sync::GrantClusterResult::ObserveOnly(uid)) if uid.to_string()==JOB));
    api.0.lock().unwrap().map = json!({"kind":"ConfigMap","metadata":{"namespace":"cicd","name":"forge-grok-writer-grant","resourceVersion":"20"},
        "data":{"order.json":json!({"generation":45}).to_string()}});
    assert!(cluster
        .execute(GrantClusterRequest::Deliver {
            intent,
            job: JOB.parse().unwrap(),
            pod: POD.parse().unwrap(),
            grant: json!({"generation":44}),
            verified_receipt: None,
        })
        .is_err());
    let state = api.0.lock().unwrap();
    assert_eq!((state.creates, state.writes), (0, 0));
    assert_eq!(state.map["metadata"]["resourceVersion"], "20");
}

#[test]
fn oversized_conflict_reaches_the_same_owner_only_after_pod_and_digest_match() {
    installed_flow(WriterExit::WideConflict);
}

#[test]
fn installed_proxies_report_only_the_lease_that_reached_the_pod() {
    use forge_scene::bdd::{ensure, verify_scenarios, Steps};
    #[derive(Default)]
    struct World {
        expected: Option<Assignment>,
        receipt: Option<GrantEvidence>,
    }
    let steps=Steps::<World>::new()
        .given("a proxy can attach the workspace lease identity to a sync Job and its result",|w,_|{
            w.expected=Some(serde_json::from_value(json!({"scope":{"owner":"mission-control","project":"homelab","agent":"grok"},"namespace":"cicd","claim":"forge-grok-proxy-smoke-workspace","branch":"feature/grok"})).unwrap());
            Ok(())
        })
        .when("another proxy already owns the write lease",|w,_|{w.receipt=Some(installed_flow(WriterExit::Conflict));Ok(())})
        .then("the denied proxy starts no writable Pod and the current proxy reports using its own lease identity",|w,_|{
            let r=w.receipt.as_ref().unwrap();
            let owner=matches!(&r.settlement,Turn::Sync(SyncOutcome::Settled(Settlement::RepairQueued{task_id})) if task_id.to_string()==r.lease);
            ensure(r.denied==Turn::Sync(SyncOutcome::Busy) && r.orders_before_rival==1 && r.orders_after_rival==1
                && r.job_creations==1 && r.projected["assignment"]==json!(w.expected) && r.projected["lease"]==r.lease
                && r.projected["pod_uid"]==POD && r.projected["job_uid"]==JOB && owner,"competing writer altered the granted checkout or reported another lease")
        });
    verify_scenarios(
        include_str!(
            "../../../../../../../runtime/forge-work/worker/features/workspace_sync.feature"
        ),
        &steps,
        &["WS-04 Concurrent proxy attempts and late results"],
    )
    .unwrap();
}

#[test]
fn a_partition_preserves_the_writer_and_forwards_one_durable_escalation_to_the_operator() {
    use forge_scene::bdd::{ensure, verify_scenarios, Steps};
    #[derive(Default)]
    struct World {
        receipt: Option<GrantEvidence>,
    }
    let steps=Steps::<World>::new()
      .given("the K3s supervisor can enforce a maximum unknown-termination observation window",|_,_|Ok(()))
      .when("a node partition leaves an expired writer Pod's status unknown past the observation deadline",|w,_|{w.receipt=Some(installed_flow(WriterExit::Conflict));Ok(())})
      .then("Forge keeps write authority fenced to prevent split-brain corruption",|w,_|{
          let r=w.receipt.as_ref().unwrap();ensure(r.turns_while_unknown.len()==3 && r.turns_while_unknown.iter().all(|t|*t==Turn::Sync(SyncOutcome::Busy)) && r.job_creations==1,"unobserved Pod let another writer start")
      })
      .then("Forge emits a single stall alert and dead-letter diagnostic so the branch cannot starve silently",|w,_|{
          let r=w.receipt.as_ref().unwrap();ensure(r.alerts==[("grok".to_owned(),r.lease.clone())],
            "durable escalation acknowledgment did not produce exactly one lease-scoped alert")
      });
    verify_scenarios(include_str!("../../../../../../../authoring/forge-scene/features/forge_k8s_pod_supervisor.feature"),&steps,
      &["Prolonged unknown Pod state on an unreachable node triggers bounded operator escalation"]).unwrap();
}
