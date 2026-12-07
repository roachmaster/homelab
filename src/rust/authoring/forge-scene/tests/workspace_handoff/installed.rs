//! Observe the installed entry point against the SQL boundary. The controller
//! changing its Pod observation is the only external event after Job admission.
use super::*;
use forge_postgres::boot::installed_workspace_proxy_with;
use serde_json::json;

#[test]
fn installed_proxy_keeps_the_same_job_fenced_until_its_bound_pod_stops() {
    let db = Arc::new(Database::default());
    db.desire(target(1, "a"));
    let holder = Uuid::new_v4();
    let proxy = installed_workspace_proxy_with(assignment(), holder, db.clone()).unwrap();
    let other = installed_workspace_proxy_with(assignment(), Uuid::new_v4(), db.clone()).unwrap();
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    assert_eq!(other.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
    let orders = db.orders();
    assert_eq!(orders.len(), 1);
    let (lease, order) = orders.first_key_value().unwrap();
    assert_eq!(order["lease"], lease.to_string());
    assert_eq!(order["assignment"], json!(assignment()));
    let job = Uuid::new_v4();
    let pod = Uuid::new_v4();
    let mut observed = json!({"job_uid":job,"pod_uid":pod,"result":{"pod":{
        "apiVersion":"v1","kind":"Pod","metadata":{"uid":Uuid::new_v4(),"namespace":"cicd","ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","controller":true,"uid":job}]},
        "spec":{"containers":[{"name":"writer"}]},"status":{"phase":"Failed","containerStatuses":[{
        "name":"writer","state":{"terminated":{"exitCode":0,"finishedAt":"2026-12-04T19:23:01Z"}}}]}
        },"outcome":{"status":"conflict","conflict":{"feature_revision":"f".repeat(40),"main_revision":"a".repeat(40),"paths":["src/lib.rs"]}}}});
    observed["result"]["pod"]["status"]["containerStatuses"][0]["state"]["terminated"]["message"] =
        json!(observed["result"]["outcome"].to_string());
    db.observe(*lease, observed.clone());
    assert!(matches!(proxy.run(()), Err(SyncError::JobUncertain(_))));
    observed["result"]["pod"]["metadata"]["uid"] = json!(pod);
    let stopped = observed.clone();
    observed["result"]["pod"]["status"]["reason"] = json!("NodeLost");
    db.observe(*lease, observed);
    assert!(matches!(proxy.run(()), Err(SyncError::JobUncertain(_))));
    assert_eq!(other.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
    let mut observed = stopped.clone();
    observed["result"]["pod"]["status"]["containerStatuses"][0]["state"]["terminated"]["reason"] =
        json!("ContainerStatusUnknown");
    db.observe(*lease, observed);
    assert!(matches!(proxy.run(()), Err(SyncError::JobUncertain(_))));
    assert_eq!(db.orders(), orders);
    let mut observed = stopped.clone();
    observed["result"]["pod"]["metadata"]["deletionTimestamp"] = json!("2026-12-04T19:23:00Z");
    observed["result"]["pod"]["status"]["containerStatuses"][0]["state"] = json!({"running":{}});
    db.observe(*lease, observed);
    assert!(matches!(proxy.run(()), Err(SyncError::JobUncertain(_))));
    assert_eq!(other.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
    assert_eq!(db.orders(), orders);
    db.observe(*lease, stopped);
    assert_eq!(
        proxy.run(()).unwrap(),
        Turn::Sync(SyncOutcome::Settled(Settlement::RepairQueued {
            task_id: *lease
        }))
    );
    let pending = proxy.run(()).unwrap();
    let Turn::RepairPending(repair) = &pending else {
        panic!("owner repair was not admitted")
    };
    assert_eq!(repair.repair.task_id, *lease);
    assert_eq!(repair.assignment, assignment());
    assert_eq!(proxy.run(()).unwrap(), pending);
    let orders = db.orders();
    assert_eq!(orders.len(), 2);
    assert_eq!(
        orders[&repair.lease]["repair"]["task_id"],
        lease.to_string()
    );
}

#[test]
fn restart_recovers_the_single_retry_and_abort_job_requires_a_clean_checkpoint_receipt() {
    use forge_work::worker::workspace_sync::RepairDisposition;
    let db = Arc::new(Database::default());
    db.desire(target(1, "a"));
    let holder = assignment().coordinator_id().unwrap();
    let restart = || installed_workspace_proxy_with(assignment(), holder, db.clone()).unwrap();
    assert_eq!(restart().run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    let original = *db.orders().keys().next().unwrap();
    let stopped = |outcome: serde_json::Value| {
        let job = Uuid::new_v4();
        let pod = Uuid::new_v4();
        let message = outcome.to_string();
        json!({"job_uid":job,"pod_uid":pod,"result":{"outcome":outcome,"pod":{
            "apiVersion":"v1","kind":"Pod","metadata":{"uid":pod,"namespace":"cicd","ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","controller":true,"uid":job}]},
            "spec":{"containers":[{"name":"writer"}]},"status":{"phase":"Succeeded","containerStatuses":[{
                "name":"writer","state":{"terminated":{"exitCode":0,"message":message,"finishedAt":"2026-12-04T19:23:01Z"}}}]}
        }}})
    };
    db.observe(original, stopped(json!({"status":"conflict","conflict":{
        "main_revision":"a".repeat(40),"feature_revision":"f".repeat(40),"paths":["src/roles.rs"]}})));
    assert_eq!(
        restart().run(()).unwrap(),
        Turn::Sync(SyncOutcome::Settled(Settlement::RepairQueued {
            task_id: original
        }))
    );
    for (reason, expected) in [
        ("unresolved", RepairDisposition::RetryScheduled),
        ("retry failed", RepairDisposition::AbortScheduled),
    ] {
        let Turn::RepairPending(lease) = restart().run(()).unwrap() else {
            panic!("missing repair order")
        };
        assert_eq!(lease.repair.task_id, original);
        assert_eq!(lease.repair.stage.job_action(), Some("continue"));
        assert_eq!(
            restart().run(()).unwrap(),
            Turn::RepairPending(lease.clone())
        );
        db.observe(
            lease.lease,
            stopped(json!({"status":"retry","reason":reason})),
        );
        assert_eq!(restart().run(()).unwrap(), Turn::RepairStopped(expected));
    }
    let Turn::RepairPending(abort) = restart().run(()).unwrap() else {
        panic!("missing abort order")
    };
    assert_eq!(abort.repair.stage.job_action(), Some("abort"));
    let orders = db.orders();
    assert_eq!(orders.len(), 4);
    assert_eq!(
        orders[&abort.lease]["repair"]["task_id"],
        original.to_string()
    );
    for checkpoint in ["e", "f"] {
        let observation = stopped(json!({"status":"aborted","checkpoint":checkpoint.repeat(40)}));
        db.observe(abort.lease, observation);
        if checkpoint == "e" {
            assert!(matches!(restart().run(()), Err(SyncError::JobUncertain(_))));
            assert_eq!(db.orders(), orders);
        } else {
            assert_eq!(
                restart().run(()).unwrap(),
                Turn::RepairStopped(RepairDisposition::TerminalFailure)
            );
        }
    }
    for _ in 0..2 {
        assert_eq!(
            restart().run(()).unwrap(),
            Turn::Sync(SyncOutcome::RetryExhausted)
        );
    }
    assert_eq!(db.orders(), orders);
}
