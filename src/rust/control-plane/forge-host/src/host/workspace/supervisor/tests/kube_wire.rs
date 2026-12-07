//! Kubernetes HTTP storage for component tests. Retain prior Jobs by name and Pods by controller UID.
use super::super::api::{ApiReply, ApiRequest};
use super::fixture::{JOB, JOBS, MAP, POD};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Objects {
    previous_jobs: BTreeMap<String, Value>,
    previous_pods: BTreeMap<String, Value>,
    pub(super) job: Option<Value>,
    pub(super) pod: Option<Value>,
    pub(super) map: Value,
    pub(super) creates: usize,
    pub(super) writes: usize,
}

#[derive(Clone, Default)]
pub(crate) struct Wire(pub(super) Arc<Mutex<Objects>>);

impl Objects {
    fn list_pods(&self, path: &str) -> Value {
        let uid = path.strip_prefix("/api/v1/namespaces/cicd/pods?labelSelector=batch.kubernetes.io%2Fcontroller-uid%3D")
            .and_then(|s| s.strip_suffix("&limit=8")).expect("unexpected Pod selector");
        let current = self
            .pod
            .as_ref()
            .filter(|p| p["metadata"]["ownerReferences"][0]["uid"] == uid);
        let pod = current.or_else(|| self.previous_pods.get(uid));
        json!({"apiVersion":"v1","kind":"PodList","items":pod.into_iter().collect::<Vec<_>>()})
    }

    fn create_job(&mut self, mut job: Value) -> (u16, Value) {
        if let Some(old) = self.job.take() {
            let pod = self.pod.take().unwrap();
            assert!(
                matches!(
                    pod["status"]["phase"].as_str(),
                    Some("Succeeded" | "Failed")
                ),
                "concurrent workspace writers"
            );
            self.previous_pods
                .insert(old["metadata"]["uid"].as_str().unwrap().into(), pod);
            self.previous_jobs
                .insert(old["metadata"]["name"].as_str().unwrap().into(), old);
        }
        self.creates += 1;
        let (job_uid, pod_uid) = if self.creates == 1 {
            (JOB.to_owned(), POD.to_owned())
        } else {
            (
                format!("3b09a1e3-e5cc-449e-abc2-{:012x}", self.creates),
                format!("44d4fac6-0c9d-47b1-9153-{:012x}", self.creates),
            )
        };
        job["metadata"]["uid"] = json!(job_uid);
        let mut pod = job["spec"]["template"].clone();
        pod["apiVersion"] = json!("v1");
        pod["kind"] = json!("Pod");
        pod["metadata"]["uid"] = json!(pod_uid);
        pod["metadata"]["namespace"] = json!("cicd");
        pod["metadata"]["ownerReferences"] = json!([{"apiVersion":"batch/v1","kind":"Job","controller":true,"uid":job_uid,"name":job["metadata"]["name"]}]);
        pod["status"] = json!({"phase":"Pending"});
        self.pod = Some(pod);
        self.job = Some(job);
        // A competing create got the response first. The supervisor must verify its readback.
        (409, json!({}))
    }
}

impl IoClient for Wire {
    type Request = ApiRequest;
    type Response = ApiReply;
    type Error = String;
    fn execute(&self, request: ApiRequest) -> Result<ApiReply, String> {
        let mut state = self.0.lock().unwrap();
        let (status, body) = match request {
            ApiRequest::Get(path) if path == MAP => (200, state.map.clone()),
            ApiRequest::Get(path) if path.starts_with("/api/v1/namespaces/cicd/pods?") => {
                (200, state.list_pods(&path))
            }
            ApiRequest::Get(path) if path.starts_with(&format!("{JOBS}/forge-ws-")) => {
                let name = path.rsplit('/').next().unwrap();
                match state
                    .job
                    .as_ref()
                    .filter(|j| j["metadata"]["name"] == name)
                    .or_else(|| state.previous_jobs.get(name))
                {
                    Some(job) => (200, job.clone()),
                    None => (404, json!({})),
                }
            }
            ApiRequest::Create(path, job) if path == JOBS => state.create_job(job),
            ApiRequest::Replace(path, mut map) if path == MAP => {
                assert_eq!(
                    map["metadata"]["resourceVersion"],
                    state.map["metadata"]["resourceVersion"]
                );
                state.writes += 1;
                map["metadata"]["resourceVersion"] = json!(format!("{}", state.writes + 1));
                state.map = map.clone();
                (200, map)
            }
            _ => panic!("unexpected workspace Kubernetes request"),
        };
        Ok(ApiReply { status, body })
    }
}
