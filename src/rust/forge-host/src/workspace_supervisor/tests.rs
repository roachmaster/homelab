//! Run the installed supervisor and proxy over one database and a Kubernetes API wire double.
use super::{
    api::{ApiReply, ApiRequest},
    cluster::Cluster,
    service::compose,
};
use forge_core::{io_client::IoClient, task::Task};
use forge_postgres::{
    boot::{installed_workspace_proxy_with, DatabaseSessionFactory},
    io_client::workspace_fixture::{SupervisorWire, WorkspaceDatabase},
    PgConfig,
};
use forge_work_worker::workspace_sync::{Assignment, Settlement, SyncOutcome, Target, Turn};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const JOB: &str = "3b09a1e3-e5cc-449e-abc2-4b72e0d9e5d0";
const POD: &str = "44d4fac6-0c9d-47b1-9153-f94d365624e6";
const OTHER: &str = "191bea99-50a1-4716-a21d-91a651252970";
const MAP: &str = "/api/v1/namespaces/cicd/configmaps/forge-grok-writer-grant";
const JOBS: &str = "/apis/batch/v1/namespaces/cicd/jobs";
#[derive(Default)]
struct Objects {
    job: Option<Value>,
    pod: Option<Value>,
    map: Value,
    creates: usize,
    writes: usize,
}
#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Objects>>);
impl IoClient for Wire {
    type Request = ApiRequest;
    type Response = ApiReply;
    type Error = String;
    fn execute(&self, q: ApiRequest) -> Result<ApiReply, String> {
        let mut state = self.0.lock().unwrap();
        let (status,body)=match q{
            ApiRequest::Get(p) if p==MAP=>(200,state.map.clone()),
            ApiRequest::Get(p) if p==format!("/api/v1/namespaces/cicd/pods?labelSelector=batch.kubernetes.io%2Fcontroller-uid%3D{JOB}&limit=8")=>(200,json!({"apiVersion":"v1","kind":"PodList","items":state.pod.clone().into_iter().collect::<Vec<_>>()})),
            ApiRequest::Get(p) if p.starts_with(&format!("{JOBS}/forge-ws-"))=>match &state.job{
                Some(job)=>{assert!(p.ends_with(job["metadata"]["name"].as_str().unwrap()));(200,job.clone())}
                None=>(404,json!({}))
            },
            ApiRequest::Create(p,mut job) if p==JOBS=>{
                assert!(state.job.is_none());state.creates+=1;
                job["metadata"]["uid"]=json!(JOB);
                let mut pod=job["spec"]["template"].clone();
                pod["apiVersion"]=json!("v1");pod["kind"]=json!("Pod");
                pod["metadata"]["uid"]=json!(POD);pod["metadata"]["namespace"]=json!("cicd");
                pod["metadata"]["ownerReferences"]=json!([{"apiVersion":"batch/v1","kind":"Job","controller":true,"uid":JOB,"name":job["metadata"]["name"]}]);
                pod["status"]=json!({"phase":"Pending"});state.pod=Some(pod);state.job=Some(job);(409,json!({}))
            },
            ApiRequest::Replace(p,mut map) if p==MAP=>{
                assert_eq!(map["metadata"]["resourceVersion"],state.map["metadata"]["resourceVersion"]);state.writes+=1;
                map["metadata"]["resourceVersion"]=json!(format!("{}",state.writes+1));state.map=map.clone();(200,map)
            },
            _=>panic!("unexpected workspace Kubernetes request"),
        };
        Ok(ApiReply { status, body })
    }
}
fn template() -> Value {
    let metadata = json!({"labels":{"forge.thedevex.com/workspace-agent":"grok","forge.thedevex.com/workspace-lease":"@lease"},"annotations":{"forge.thedevex.com/workspace-action":"@action"}});
    json!({"grok":{"kind":"Job","apiVersion":"batch/v1","metadata":{"namespace":"cicd","name":"@job"},"spec":{"template":{"metadata":metadata,"spec":{
        "automountServiceAccountToken":false,"initContainers":[{"name":"verify-writer"}],"containers":[{"name":"writer"}],
        "volumes":[{"name":"workspace","persistentVolumeClaim":{"claimName":"@claim"}}]
    }}}}})
}
pub(crate) fn grok_assignment() -> Assignment {
    serde_json::from_value(json!({
        "scope":{"owner":"mission-control","project":"homelab","agent":"grok"},
        "namespace":"cicd","claim":"forge-grok-proxy-smoke-workspace","branch":"feature/grok"
    }))
    .unwrap()
}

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

fn done(container: &str, message: Option<&Value>) -> Value {
    let mut result = json!({"name":container,"state":{"terminated":{"exitCode":0,"finishedAt":"2026-12-05T07:00:00Z"}}});
    if let Some(m) = message {
        result["state"]["terminated"]["message"] = json!(m.to_string());
    }
    result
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
        forge_work_worker::workspace_sync::write_termination(&message, &mut body, &mut termination)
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
        forge_work_worker::workspace_sync::persist_writer_attachment(
            &directory,
            OTHER.parse().unwrap(),
            bytes,
        )
        .unwrap();
        assert_eq!(supervisor.run(()).unwrap().refused, 1);
        let mut corrupt = bytes.to_vec();
        let index = corrupt.windows(8).position(|s| s == b"item-000").unwrap();
        corrupt[index] = b'x';
        forge_work_worker::workspace_sync::persist_writer_attachment(
            &directory,
            POD.parse().unwrap(),
            &corrupt,
        )
        .unwrap();
        assert_eq!(supervisor.run(()).unwrap().refused, 1);
        forge_work_worker::workspace_sync::persist_writer_attachment(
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
fn a_stale_controller_cannot_recreate_a_bound_job_or_replace_a_newer_projection() {
    use forge_work_worker::workspace_sync::{GrantClusterRequest, WriterIntent};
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
    }),Ok(forge_work_worker::workspace_sync::GrantClusterResult::ObserveOnly(uid)) if uid.to_string()==JOB));
    api.0.lock().unwrap().map = json!({"kind":"ConfigMap","metadata":{"namespace":"cicd","name":"forge-grok-writer-grant","resourceVersion":"20"},
        "data":{"order.json":json!({"generation":45}).to_string()}});
    assert!(cluster
        .execute(GrantClusterRequest::Deliver {
            intent,
            job: JOB.parse().unwrap(),
            pod: POD.parse().unwrap(),
            grant: json!({"generation":44})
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
        include_str!("../../../forge-work-worker/features/workspace_sync.feature"),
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
    verify_scenarios(include_str!("../../../forge-scene/features/forge_k8s_pod_supervisor.feature"),&steps,
      &["Prolonged unknown Pod state on an unreachable node triggers bounded operator escalation"]).unwrap();
}

#[path = "tests/conflicted_git.rs"]
mod conflicted_git;
