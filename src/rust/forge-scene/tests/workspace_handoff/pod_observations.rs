//! Deliver controller observations through the installed proxy and contend for the same PVC.
use super::*;
use forge_postgres::boot::installed_workspace_proxy_with;
use forge_scene::bdd::verify_scenarios;
use serde_json::{json, Value};

#[derive(Default)]
struct PodWorld {
    database: Arc<Database>,
    holder: Uuid,
    lease: Uuid,
    evidence: Value,
    turn: Option<Result<Turn, SyncError>>,
    contender: Option<Turn>,
}
impl PodWorld {
    fn admit(&mut self) -> Result<(), String> {
        self.database.desire(target(1, "a"));
        self.holder = Uuid::new_v4();
        let proxy =
            installed_workspace_proxy_with(assignment(), self.holder, self.database.clone())?;
        ensure(
            proxy.run(()).map_err(|e| e.to_string())? == Turn::Sync(SyncOutcome::Pending),
            "missing Job admission",
        )?;
        self.lease = *self
            .database
            .orders()
            .first_key_value()
            .ok_or("missing lease")?
            .0;
        let job = Uuid::new_v4();
        let pod = Uuid::new_v4();
        let outcome = json!({"status":"conflict","conflict":{"main_revision":"a".repeat(40),"feature_revision":"f".repeat(40),"paths":["src/roles.rs"]}});
        self.evidence = json!({"job_uid":job,"pod_uid":pod,"result":{"outcome":outcome,"pod":{
            "apiVersion":"v1","kind":"Pod","metadata":{"uid":pod,"namespace":"cicd","ownerReferences":[{"controller":true,"kind":"Job","apiVersion":"batch/v1","uid":job}]},
            "spec":{"containers":[{"name":"writer"}]},
            "status":{"phase":"Succeeded","containerStatuses":[{"name":"writer","state":{"terminated":{
                "message":outcome.to_string(),"exitCode":0,"finishedAt":"2026-12-04T19:23:01Z"}}}]}
        }}});
        Ok(())
    }
    fn run(&mut self) -> Result<(), String> {
        self.database.observe(self.lease, self.evidence.clone());
        self.turn = Some(
            installed_workspace_proxy_with(assignment(), self.holder, self.database.clone())?
                .run(()),
        );
        let other =
            installed_workspace_proxy_with(assignment(), Uuid::new_v4(), self.database.clone())?;
        self.contender = Some(other.run(()).map_err(|e| e.to_string())?);
        Ok(())
    }
    fn fenced(&self) -> Result<(), String> {
        ensure(
            matches!(self.turn, Some(Err(SyncError::JobUncertain(_))))
                && self.contender == Some(Turn::Sync(SyncOutcome::Busy))
                && self.database.orders().keys().copied().collect::<Vec<_>>() == [self.lease],
            "an unconfirmed stop released the lease or admitted another writer",
        )
    }
}
#[test]
fn installed_actor_fences_termination_and_creates_one_correlated_repair() {
    let steps=Steps::<PodWorld>::new()
        .given("the K3s supervisor can inspect Pod phase, container statuses, and UID over the Kubernetes API",|w,_|w.admit())
        .when("the tracked task Job reports phase Failed or Succeeded with all containers terminated for the matching UID",|w,_|w.run())
        .then("the stop proof confirms the attempt has stopped and allows reconciliation receipt creation",|w,_|{
            ensure(w.turn==Some(Ok(Turn::Sync(SyncOutcome::Settled(Settlement::RepairQueued{task_id:w.lease})))),"terminal writer failed to settle")?;
            let orders=w.database.orders();
            let repair=orders.values().find(|o|o["kind"]=="Repair").ok_or("missing repair admission")?;
            ensure(orders.len()==2 && repair["repair"]["task_id"]==w.lease.to_string() && repair["assignment"]==json!(assignment()),"repair not bound to original workspace and lease")
        })
        .given("the K3s supervisor can observe deletion timestamps alongside running container states",|w,_|w.admit())
        .when("a Pod has been asked to delete while its worker container is still running",|w,_|{
            let pod=&mut w.evidence["result"]["pod"];
            pod["metadata"]["deletionTimestamp"]=json!("2026-12-04T19:23:00Z");
            pod["status"]["containerStatuses"][0]["state"]=json!({"running":{"startedAt":"2026-12-04T19:22:00Z"}});
            w.run()
        })
        .then("the stop proof reports the attempt is still active and withholds PVC reassignment",|w,_|w.fenced())
        .given("the K3s supervisor can bind each attempt lease to the exact launched Pod UID",|w,_|w.admit())
        .when("Kubernetes reports a stopped Pod carrying a different UID under the same Job name",|w,_|{
            w.evidence["result"]["pod"]["metadata"]["uid"]=json!(Uuid::new_v4());w.run()
        })
        .then("the supervisor rejects the mismatched evidence and keeps the prior lease fenced",|w,_|w.fenced());
    let titles = [
        "A succeeded or failed Pod with zero running containers proves stopped",
        "A terminating Pod with a live container prevents a stop proof",
        "A Pod UID mismatch refuses to certify stop proof for an older attempt",
    ];
    assert_eq!(
        verify_scenarios(
            include_str!("../../features/forge_k8s_pod_supervisor.feature"),
            &steps,
            &titles
        )
        .unwrap()
        .scenarios,
        3
    );
}

#[test]
fn stop_receipt_cannot_substitute_a_different_writer_outcome() {
    let mut w = PodWorld::default();
    w.admit().unwrap();
    for message in [
        json!("{\"status\":\"published\"}"),
        json!("{\"status\":\"retry\",\"reason\":\"connection\"}"),
        Value::Null,
    ] {
        w.evidence["result"]["pod"]["status"]["containerStatuses"][0]["state"]["terminated"]
            ["message"] = message;
        w.run().unwrap();
        w.fenced().unwrap();
    }
}

#[test]
fn an_advanced_main_releases_its_stopped_writer_and_waits_for_the_confirmed_target() {
    let mut w = PodWorld::default();
    w.admit().unwrap();
    let advanced = json!({"status":"remote_changed","observed":"b".repeat(40)});
    w.evidence["result"]["outcome"] = advanced.clone();
    w.evidence["result"]["pod"]["status"]["containerStatuses"][0]["state"]["terminated"]
        ["message"] = json!(advanced.to_string());
    w.run().unwrap();
    assert_eq!(
        w.turn,
        Some(Ok(Turn::Sync(SyncOutcome::Settled(
            Settlement::AwaitingConfirmedMain
        ))))
    );
    assert_eq!(
        w.contender,
        Some(Turn::Sync(SyncOutcome::AwaitingConfirmedMain))
    );
    assert_eq!(w.database.orders().len(), 1);
    w.database.desire(target(2, "b"));
    let restart =
        installed_workspace_proxy_with(assignment(), w.holder, w.database.clone()).unwrap();
    assert_eq!(restart.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    let orders = w.database.orders();
    assert_eq!(orders.len(), 2);
    assert!(orders.iter().any(|(lease, intent)| lease != &w.lease
        && intent["main"] == "b".repeat(40)
        && intent["kind"] == "Sync"));
}
