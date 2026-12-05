//! No unobserved container or reused identity can release a writer lease.
use super::pod_stopped;
use serde_json::json;
use uuid::Uuid;

#[test]
fn terminal_pod_requires_exact_controller_and_each_declared_container_to_have_finished() {
    let job = Uuid::new_v4();
    let uid = Uuid::new_v4();
    let status = |name| json!({"name":name,"state":{"terminated":{"exitCode":137,"reason":"OOMKilled","finishedAt":"2026-12-04T19:23:01Z"}}});
    let pod = json!({"kind":"Pod","metadata":{"namespace":"cicd","uid":uid,"deletionTimestamp":"2026-12-04T19:23:00Z",
        "ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","uid":job,"controller":true}]},
        "spec":{"initContainers":[{"name":"stage"}],"containers":[{"name":"worker"}],"ephemeralContainers":[{"name":"debugger"}]},
        "status":{"phase":"Failed","initContainerStatuses":[status("stage")],"containerStatuses":[status("worker")],"ephemeralContainerStatuses":[status("debugger")]}});
    assert!(pod_stopped(&pod, "cicd", job, uid));
    assert!(!pod_stopped(&pod, "cicd", Uuid::new_v4(), uid));
    assert!(!pod_stopped(&pod, "other", job, uid));
    for (ptr, value) in [
        ("/status/phase", json!("Unknown")),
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
