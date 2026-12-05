//! Observe the installed entry point against the SQL boundary. The controller
//! changing its Pod observation is the only external event after Job admission.
use super::*;
use forge_postgres::boot::installed_workspace_proxy_with;
use serde_json::json;

#[test]
fn installed_proxy_keeps_the_same_job_fenced_until_its_bound_pod_stops() {
    let db = Arc::new(Database::default());
    *db.1.lock().unwrap() = Some(target(1, "a"));
    let holder = Uuid::new_v4();
    let proxy = installed_workspace_proxy_with(assignment(), holder, db.clone()).unwrap();
    let other = installed_workspace_proxy_with(assignment(), Uuid::new_v4(), db.clone()).unwrap();
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    assert_eq!(other.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
    let orders = db.2.lock().unwrap().clone();
    assert_eq!(orders.len(), 1);
    let (lease, order) = orders.first_key_value().unwrap();
    assert_eq!(order["lease"], lease.to_string());
    assert_eq!(order["assignment"], json!(assignment()));
    let job = Uuid::new_v4();
    let pod = Uuid::new_v4();
    let mut observed = json!({"job_uid":job,"pod_uid":pod,"result":{"pod":{
        "kind":"Pod","metadata":{"uid":Uuid::new_v4(),"namespace":"cicd","ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","controller":true,"uid":job}]},
        "spec":{"containers":[{"name":"writer"}]},"status":{"phase":"Failed","containerStatuses":[{
        "name":"writer","state":{"terminated":{"exitCode":1,"finishedAt":"2026-12-04T19:23:01Z"}}}]}
        },"outcome":{"status":"conflict","conflict":{"feature_revision":"f".repeat(40),"main_revision":"a".repeat(40),"paths":["src/lib.rs"]}}}});
    *db.3.lock().unwrap() = Some(observed.clone());
    assert!(matches!(proxy.run(()), Err(SyncError::JobUncertain(_))));
    observed["result"]["pod"]["metadata"]["uid"] = json!(pod);
    let stopped = observed.clone();
    observed["result"]["pod"]["metadata"]["deletionTimestamp"] = json!("2026-12-04T19:23:00Z");
    observed["result"]["pod"]["status"]["containerStatuses"][0]["state"] = json!({"running":{}});
    *db.3.lock().unwrap() = Some(observed);
    assert!(matches!(proxy.run(()), Err(SyncError::JobUncertain(_))));
    assert_eq!(other.run(()).unwrap(), Turn::Sync(SyncOutcome::Busy));
    assert_eq!(*db.2.lock().unwrap(), orders);
    *db.3.lock().unwrap() = Some(stopped);
    assert_eq!(
        proxy.run(()).unwrap(),
        Turn::Sync(SyncOutcome::Settled(Settlement::RepairQueued {
            task_id: *lease
        }))
    );
    *db.3.lock().unwrap() = None;
    let pending = proxy.run(()).unwrap();
    let Turn::RepairPending(repair) = &pending else {
        panic!("owner repair was not admitted")
    };
    assert_eq!(repair.repair.task_id, *lease);
    assert_eq!(repair.assignment, assignment());
    assert_eq!(proxy.run(()).unwrap(), pending);
    let orders = db.2.lock().unwrap();
    assert_eq!(orders.len(), 2);
    assert_eq!(
        orders[&repair.lease]["repair"]["task_id"],
        lease.to_string()
    );
}
