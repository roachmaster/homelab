//! Run the installed writer policy probe on one ready instance of the protected candidate image.
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::port::{K3sRequest, K3sResponse, KubectlOutput};
use serde_json::Value;

const SUPERVISOR: &str = "forge-workspace-supervisor";

#[derive(Debug, PartialEq, Eq)]
struct Instance {
    pod: String,
    uid: String,
    container: String,
    image_id: String,
}

fn required(value: &Value, field: &str) -> Result<String, String> {
    value[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("missing supervisor {field}"))
}

fn instance(bytes: &[u8], image: &str) -> Result<Instance, String> {
    let list: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if list["apiVersion"] != "v1" || (list["kind"] != "List" && list["kind"] != "PodList") {
        return Err("expected a Kubernetes Pod listing".into());
    }
    let [pod] = list["items"]
        .as_array()
        .ok_or("missing Pod list")?
        .as_slice()
    else {
        return Err("expected a single installed supervisor".into());
    };
    let metadata = &pod["metadata"];
    let status = &pod["status"];
    if metadata["namespace"] != "cicd"
        || !metadata["deletionTimestamp"].is_null()
        || metadata["labels"]["app.kubernetes.io/name"] != SUPERVISOR
        || pod["spec"]["serviceAccountName"] != SUPERVISOR
        || status["phase"] != "Running"
        || !status["conditions"].as_array().is_some_and(|entries| {
            entries
                .iter()
                .any(|c| c["type"] == "Ready" && c["status"] == "True")
        })
    {
        return Err("candidate supervisor is unavailable".into());
    }
    let container = |entries: &'_ Value| -> Result<Value, String> {
        let mut found = entries
            .as_array()
            .ok_or("missing container list")?
            .iter()
            .filter(|c| c["name"] == "supervisor");
        let selected = found.next().ok_or("missing supervisor container")?;
        if found.next().is_some() {
            return Err("duplicate supervisor container".into());
        }
        Ok(selected.clone())
    };
    let declared = container(&pod["spec"]["containers"])?;
    let observed = container(&status["containerStatuses"])?;
    if declared["image"] != image
        || observed["ready"] != true
        || !observed["state"]["running"].is_object()
    {
        return Err("running supervisor does not match the protected candidate".into());
    }
    // CRI imageID may identify the OCI config rather than the manifest. Bind
    // the digest-pinned PodSpec and compare both runtime identities across exec.
    Ok(Instance {
        pod: required(metadata, "name")?,
        uid: required(metadata, "uid")?,
        container: required(&observed, "containerID")?,
        image_id: required(&observed, "imageID")?,
    })
}

pub(super) fn qualify(
    cluster: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    digest: &str,
) -> Result<(), String> {
    let image = format!("localhost/forge-base@{digest}");
    forge_k8s::validation::validate_pinned_image_digest(&image).map_err(|e| e.to_string())?;
    if !digest.starts_with("sha256:")
        || digest.len() != 71
        || digest[7..].bytes().all(|b| b == b'0')
    {
        return Err("expected a qualified workspace image manifest digest".into());
    }
    let execute = |request| {
        let r = cluster.execute(request).map_err(|e| e.to_string())?;
        if r.exit_code != 0 {
            return Err(format!("workspace smoke command failed: {}", r.stderr));
        }
        Ok(r.stdout)
    };
    let observe = || {
        instance(
            &execute(K3sRequest::KubectlGet {
                resource: "pods".into(),
                namespace: Some("cicd".into()),
                all_namespaces: false,
                selector: Some(format!("app.kubernetes.io/name={SUPERVISOR}")),
                output: Some(KubectlOutput::Json),
            })?,
            &image,
        )
    };
    let before = observe()?;
    execute(K3sRequest::WorkspaceAdmissionSmoke {
        pod: before.pod.clone(),
    })?;
    if observe()? != before {
        return Err("workspace supervisor changed during admission smoke".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct Cluster {
        listings: Mutex<VecDeque<Value>>,
        executions: Mutex<Vec<String>>,
    }

    impl IoClient for Cluster {
        type Request = K3sRequest;
        type Response = K3sResponse;
        type Error = K8sError;
        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let stdout = match request {
                K3sRequest::KubectlGet {
                    resource,
                    namespace,
                    selector,
                    ..
                } => {
                    assert_eq!(resource, "pods");
                    assert_eq!(namespace.as_deref(), Some("cicd"));
                    assert_eq!(
                        selector.unwrap(),
                        format!("app.kubernetes.io/name={SUPERVISOR}")
                    );
                    self.listings
                        .lock()
                        .unwrap()
                        .pop_front()
                        .expect("unexpected observation")
                        .to_string()
                        .into_bytes()
                }
                K3sRequest::WorkspaceAdmissionSmoke { pod } => {
                    self.executions.lock().unwrap().push(pod);
                    Vec::new()
                }
                other => panic!("unexpected request {other:?}"),
            };
            Ok(K3sResponse {
                exit_code: 0,
                stdout,
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn admission_smoke_requires_the_same_candidate_container_before_and_after_exec() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let pod = json!({"metadata": {"name":"forge-workspace-supervisor-a1-b2","namespace":"cicd",
            "uid":"pod-a","labels":{"app.kubernetes.io/name":SUPERVISOR}},
            "spec":{"serviceAccountName":SUPERVISOR,"containers":[{"name":"supervisor",
            "image":format!("localhost/forge-base@{digest}")}]},
            "status":{"phase":"Running","conditions":[{"type":"Ready","status":"True"}],
            "containerStatuses":[{"name":"supervisor","ready":true,"state":{"running":{}},
            "imageID":"sha256:config","containerID":"containerd://a"}]}});
        let mut stale = pod.clone();
        stale["spec"]["containers"][0]["image"] = json!("localhost/forge-base:previous");
        let mut replacement = pod.clone();
        replacement["metadata"]["uid"] = json!("pod-b");
        let mut restart = pod.clone();
        restart["status"]["containerStatuses"][0]["containerID"] = json!("containerd://b");
        let mut terminating = pod.clone();
        terminating["metadata"]["deletionTimestamp"] = json!("2026-12-05T07:00:00Z");
        let mut unready = pod.clone();
        unready["status"]["conditions"][0]["status"] = json!("False");
        for (first, last, expected_calls, ok) in [
            (&pod, &pod, 1, true),
            (&stale, &pod, 0, false),
            (&unready, &pod, 0, false),
            (&terminating, &pod, 0, false),
            (&pod, &replacement, 1, false),
            (&pod, &restart, 1, false),
        ] {
            let cluster = Cluster {
                listings: Mutex::new(
                    [first, last]
                        .map(|p| json!({"kind":"List","apiVersion":"v1","items":[p]}))
                        .into(),
                ),
                executions: Mutex::default(),
            };
            assert_eq!(qualify(&cluster, &digest).is_ok(), ok);
            assert_eq!(
                cluster.executions.lock().unwrap().as_slice(),
                vec!["forge-workspace-supervisor-a1-b2"; expected_calls]
            );
        }
    }
}
