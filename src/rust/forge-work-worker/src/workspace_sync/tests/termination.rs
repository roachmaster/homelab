//! No unobserved container or reused identity can release a writer lease.
use super::{pod_stopped, writer_oom_stopped};
use serde_json::json;
use uuid::Uuid;

#[test]
fn terminal_pod_requires_exact_controller_and_each_declared_container_to_have_finished() {
    let job = Uuid::new_v4();
    let uid = Uuid::new_v4();
    let status = |name| json!({"name":name,"state":{"terminated":{"exitCode":137,"reason":"OOMKilled","finishedAt":"2026-12-04T19:23:01Z"}}});
    let pod = json!({"apiVersion":"v1","kind":"Pod","metadata":{"namespace":"cicd","uid":uid,"deletionTimestamp":"2026-12-04T19:23:00Z",
        "ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","uid":job,"controller":true}]},
        "spec":{"initContainers":[{"name":"stage"}],"containers":[{"name":"worker"}],"ephemeralContainers":[{"name":"debugger"}]},
        "status":{"phase":"Failed","initContainerStatuses":[status("stage")],"containerStatuses":[status("worker")],"ephemeralContainerStatuses":[status("debugger")]}});
    assert!(pod_stopped(&pod, "cicd", job, uid));
    let mut lost = pod.clone();
    lost["status"]["reason"] = json!("NodeLost");
    assert!(!pod_stopped(&lost, "cicd", job, uid));
    assert!(!pod_stopped(&pod, "cicd", Uuid::new_v4(), uid));
    assert!(!pod_stopped(&pod, "other", job, uid));
    for (ptr, value) in [
        ("/apiVersion", json!("unknown/v2")),
        ("/status/phase", json!("Unknown")),
        (
            "/status/containerStatuses/0/state/terminated/reason",
            json!("ContainerStatusUnknown"),
        ),
        (
            "/status/containerStatuses/0/state/terminated/finishedAt",
            json!("0001-01-01T00:00:00Z"),
        ),
        (
            "/status/containerStatuses/0/state/terminated/finishedAt",
            json!("unconfirmed"),
        ),
        (
            "/status/containerStatuses/0/state/terminated/exitCode",
            json!(-1),
        ),
        ("/status/phase", json!("Running")),
        ("/status/containerStatuses", json!([])),
        ("/status/initContainerStatuses", json!([status("worker")])),
        (
            "/status/ephemeralContainerStatuses/0/state",
            json!({"running":{}}),
        ),
        (
            "/status/containerStatuses/0/state/terminated/finishedAt",
            json!(null),
        ),
        ("/metadata/uid", json!(Uuid::new_v4())),
        ("/metadata/ownerReferences/0/controller", json!(false)),
    ] {
        let mut changed = pod.clone();
        *changed.pointer_mut(ptr).unwrap() = value;
        assert!(!pod_stopped(&changed, "cicd", job, uid), "{ptr}");
    }
}

#[test]
fn only_current_oom_of_bound_writer_can_schedule_recovery() {
    let job = Uuid::new_v4();
    let pod = Uuid::new_v4();
    let evidence = json!({"apiVersion":"v1","kind":"Pod","metadata":{"namespace":"cicd","uid":pod,
        "ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","uid":job,"controller":true}]},
        "spec":{"containers":[{"name":"writer"},{"name":"helper"}]},
        "status":{"phase":"Failed","containerStatuses":[
            {"name":"writer","state":{"terminated":{"reason":"OOMKilled","exitCode":137,"finishedAt":"2026-12-05T07:00:00Z"}}},
            {"name":"helper","state":{"terminated":{"reason":"Completed","exitCode":0,"finishedAt":"2026-12-05T07:00:01Z"}}}]}
    });
    assert!(writer_oom_stopped(&evidence, "cicd", job, pod));
    assert!(!writer_oom_stopped(&evidence, "cicd", job, Uuid::new_v4()));
    for (field, val) in [
        ("/status/phase", json!("Succeeded")),
        (
            "/status/containerStatuses/0/state/terminated/reason",
            json!("Error"),
        ),
        (
            "/status/containerStatuses/0/state/terminated/exitCode",
            json!(1),
        ),
        ("/status/containerStatuses/1/state", json!({"running":{}})),
        (
            "/status/containerStatuses/1/state/terminated/reason",
            json!("NodeShutdown"),
        ),
    ] {
        let mut different = evidence.clone();
        *different.pointer_mut(field).unwrap() = val;
        assert!(!writer_oom_stopped(&different, "cicd", job, pod), "{field}");
    }
}
