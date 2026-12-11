//! Create immutable Kubernetes objects, adopt identical objects after an uncertain response,
//! and return ownership evidence from the server before releasing a writer grant.
use super::api::{ApiReply, ApiRequest};
use forge_core::io_client::IoClient;
use forge_work::worker::workspace_sync::{GrantClusterRequest, GrantClusterResult, WriterIntent};
use serde_json::{json, Value};
use std::sync::Arc;

const JOBS: &str = "/apis/batch/v1/namespaces/cicd/jobs";
const MAPS: &str = "/api/v1/namespaces/cicd/configmaps";
#[derive(Clone)]
pub(super) struct Cluster<A> {
    pub(super) api: A,
    pub(super) template: Arc<Value>,
    pub(super) reports: std::path::PathBuf,
}
impl<A: IoClient<Request = ApiRequest, Response = ApiReply, Error = String>> Cluster<A> {
    fn create_once(
        &self,
        collection: &str,
        name: &str,
        spec: &Value,
        create: bool,
    ) -> Result<Option<Value>, String> {
        let path = format!("{collection}/{name}");
        let found = self.api.execute(ApiRequest::Get(path.clone()))?;
        match found.status {
            200 => Ok(Some(found.body)),
            404 if !create => Ok(None),
            404 if create => match self
                .api
                .execute(ApiRequest::Create(collection.into(), spec.clone()))?
                .status
            {
                201 | 409 => {
                    let read = self.api.execute(ApiRequest::Get(path))?;
                    if read.status == 200 {
                        Ok(Some(read.body))
                    } else {
                        Err("created object cannot be observed".into())
                    }
                }
                code => Err(format!("workspace resource creation returned {code}")),
            },
            code => Err(format!("workspace resource observation returned {code}")),
        }
    }
    pub(super) fn job(&self, i: &WriterIntent) -> Result<Value, String> {
        let mut job = self
            .template
            .get(&i.assignment.scope.agent)
            .ok_or("missing trusted agent template")?
            .clone();
        let name = i.job_name();
        let lease = i.lease.to_string();
        let a = &i.assignment;
        // Substitute exact scalar slots in an administrator-mounted Helm template.
        let bindings = [
            ("@job", name.as_str()),
            ("@lease", lease.as_str()),
            ("@agent", a.scope.agent.as_str()),
            ("@branch", a.branch.as_str()),
            ("@claim", a.claim.as_str()),
            ("@action", i.action()?),
        ];
        fn fill(node: &mut Value, bindings: &[(&str, &str)]) -> Result<(), String> {
            match node {
                Value::Array(list) => {
                    for v in list {
                        fill(v, bindings)?
                    }
                }
                Value::Object(map) => {
                    for v in map.values_mut() {
                        fill(v, bindings)?
                    }
                }
                Value::String(s) if s.starts_with('@') => {
                    *s = bindings
                        .iter()
                        .find(|(k, _)| *k == s)
                        .ok_or("unknown workspace template variable")?
                        .1
                        .into()
                }
                _ => {}
            }
            Ok(())
        }
        fill(&mut job, &bindings)?;
        if job["kind"] != "Job"
            || job["metadata"]["name"] != name
            || job["metadata"]["namespace"] != "cicd"
        {
            return Err("invalid mounted Job template".into());
        }
        workspace_volume_index(&job, &a.claim)?;
        Ok(job)
    }
}
/// Confirm the installed template selects exactly the assigned checkout, including
/// after a server-side dry run with Kubernetes admission and defaulting.
pub(super) fn workspace_volume_index(job: &Value, claim: &str) -> Result<usize, String> {
    let volumes = job
        .pointer("/spec/template/spec/volumes")
        .and_then(Value::as_array)
        .ok_or("writer template has no volumes")?;
    let mut own = None;
    for (index, volume) in volumes.iter().enumerate() {
        let mounted = volume
            .pointer("/persistentVolumeClaim/claimName")
            .and_then(Value::as_str);
        if volume["name"] == "workspace" {
            if mounted != Some(claim) || own.replace(index).is_some() {
                return Err("writer template does not select its assigned workspace".into());
            }
        } else if mounted.is_some_and(|name| {
            name.starts_with("forge-") && name.ends_with("-proxy-smoke-workspace")
        }) {
            return Err("writer template aliases an agent workspace".into());
        }
    }
    own.ok_or_else(|| "writer template omits its assigned workspace".into())
}
fn declared(actual: &Value, expected: &Value) -> bool {
    match expected {
        Value::Object(keys) => keys
            .iter()
            .all(|(k, v)| actual.get(k).is_some_and(|a| declared(a, v))),
        Value::Array(items) => actual.as_array().is_some_and(|other| {
            other.len() == items.len() && other.iter().zip(items).all(|(a, e)| declared(a, e))
        }),
        other => actual == other,
    }
}
/// Admission may add scheduler defaults, but it cannot add processes, volumes or privileges.
fn matches_writer(pod: &Value, template: &Value) -> bool {
    let spec = &pod["spec"];
    if !declared(spec, &template["spec"])
        || !declared(
            &pod["metadata"]["annotations"],
            &template["metadata"]["annotations"],
        )
        || ["hostNetwork", "hostPID", "hostIPC", "shareProcessNamespace"]
            .iter()
            .any(|k| spec.get(*k).is_some_and(|v| v != false))
        || spec
            .get("ephemeralContainers")
            .is_some_and(|v| v.as_array().is_none_or(|items| !items.is_empty()))
    {
        return false;
    }
    for key in ["initContainers", "containers"] {
        let Some(containers) = spec[key].as_array() else {
            return false;
        };
        for c in containers {
            let security = &c["securityContext"];
            if security.get("privileged").is_some_and(|v| v != false)
                || security["capabilities"]
                    .get("add")
                    .is_some_and(|v| v.as_array().is_none_or(|items| !items.is_empty()))
                || c.get("volumeDevices")
                    .is_some_and(|v| v.as_array().is_none_or(|items| !items.is_empty()))
            {
                return false;
            }
        }
    }
    true
}
impl<A: IoClient<Request = ApiRequest, Response = ApiReply, Error = String>> IoClient
    for Cluster<A>
{
    type Request = GrantClusterRequest;
    type Response = GrantClusterResult;
    type Error = String;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, String> {
        match request {
            GrantClusterRequest::ReadAttachment {
                intent,
                pod,
                length,
            } => {
                intent.action()?;
                forge_work::worker::workspace_sync::read_writer_attachment(
                    &self.reports.join(&intent.assignment.scope.agent),
                    pod,
                    length,
                )
                .map(GrantClusterResult::Attachment)
            }
            GrantClusterRequest::EnsureJob { intent, bound } => {
                let expected = self.job(&intent)?;
                let Some(actual) =
                    self.create_once(JOBS, &intent.job_name(), &expected, bound.is_none())?
                else {
                    return bound
                        .map(GrantClusterResult::ObserveOnly)
                        .ok_or("missing bound Job identity".into());
                };
                if !declared(&actual, &expected) {
                    return Err("existing Job differs from its declared lease".into());
                }
                let uid = actual["metadata"]["uid"]
                    .as_str()
                    .ok_or("missing Job UID")?
                    .parse()
                    .map_err(|_| "invalid Job UID")?;
                if bound.is_some_and(|b| b != uid) {
                    return Err("replacement Job is fenced".into());
                }
                if actual["metadata"]["deletionTimestamp"].is_null() {
                    Ok(GrantClusterResult::Job(uid))
                } else if bound == Some(uid) {
                    Ok(GrantClusterResult::ObserveOnly(uid))
                } else {
                    Err("deleting Job cannot receive an initial writer grant".into())
                }
            }
            GrantClusterRequest::ObservePods { intent, job } => {
                let name = intent.job_name();
                let expected = self.job(&intent)?;
                let list=self.api.execute(ApiRequest::Get(format!("/api/v1/namespaces/cicd/pods?labelSelector=batch.kubernetes.io%2Fcontroller-uid%3D{job}&limit=8")))?;
                if list.status != 200
                    || list.body["kind"] != "PodList"
                    || list.body["apiVersion"] != "v1"
                    || list.body["metadata"]["continue"]
                        .as_str()
                        .is_some_and(|v| !v.is_empty())
                {
                    return Err("incomplete workspace Pod observation".into());
                }
                let mut ids = Vec::new();
                for p in list.body["items"].as_array().ok_or("missing Pod list")? {
                    let meta = &p["metadata"];
                    let mut refs = meta["ownerReferences"]
                        .as_array()
                        .ok_or("missing Pod owner")?
                        .iter()
                        .filter(|r| r["controller"] == true);
                    let owned = refs.next().is_some_and(|r| {
                        r["apiVersion"] == "batch/v1"
                            && r["kind"] == "Job"
                            && r["uid"] == job.to_string()
                            && r["name"] == name
                    }) && refs.next().is_none();
                    if !owned
                        || meta["namespace"] != "cicd"
                        || meta["labels"]["forge.thedevex.com/workspace-lease"]
                            != intent.lease.to_string()
                    {
                        return Err("workspace Pod ownership differs from Job".into());
                    }
                    if !meta["deletionTimestamp"].is_null()
                        && matches!(
                            p["status"]["phase"].as_str(),
                            Some("Pending" | "Running") | None
                        )
                    {
                        continue;
                    }
                    if !matches_writer(p, &expected["spec"]["template"]) {
                        return Err(
                            "observed Pod differs from admitted writer specification".into()
                        );
                    }
                    let id = meta["uid"]
                        .as_str()
                        .ok_or("missing Pod UID")?
                        .parse()
                        .map_err(|_| "invalid Pod UID")?;
                    if p.get("kind").is_some_and(|v| v != "Pod")
                        || p.get("apiVersion").is_some_and(|v| v != "v1")
                    {
                        return Err("unexpected resource type in PodList".into());
                    }
                    let mut pod = p.clone();
                    pod["kind"] = json!("Pod");
                    pod["apiVersion"] = json!("v1");
                    ids.push((id, pod));
                }
                Ok(GrantClusterResult::Pods(ids))
            }
            GrantClusterRequest::Deliver {
                intent,
                grant,
                verified_receipt,
                ..
            } => {
                let name = format!("forge-{}-writer-grant", intent.assignment.scope.agent);
                let path = format!("{MAPS}/{name}");
                let current = self.api.execute(ApiRequest::Get(path.clone()))?;
                if current.status != 200
                    || current.body["kind"] != "ConfigMap"
                    || current.body["metadata"]["name"] != name
                    || current.body["metadata"]["namespace"] != "cicd"
                    || !current.body["metadata"]["deletionTimestamp"].is_null()
                {
                    return Err("missing declared agent grant map".into());
                }
                let data =
                    serde_json::to_string(&grant).map_err(|_| "cannot encode writer grant")?;
                let receipt_data = verified_receipt
                    .as_ref()
                    .map(|r| {
                        serde_json::to_string(r).map_err(|_| "cannot encode verified receipt")
                    })
                    .transpose()?;
                let expected_map = match &receipt_data {
                    Some(r) => json!({"order.json": data, "verified-receipt.json": r}),
                    None => json!({"order.json": data}),
                };
                if current.body["data"] == expected_map {
                    return Ok(GrantClusterResult::Delivered);
                }
                let generation = grant["generation"]
                    .as_i64()
                    .ok_or("missing durable generation")?;
                if let Some(old) = current.body["data"]["order.json"].as_str() {
                    let previous: Value =
                        serde_json::from_str(old).map_err(|_| "invalid previous writer grant")?;
                    if previous["generation"]
                        .as_i64()
                        .is_none_or(|n| n >= generation)
                    {
                        return Err("refusing stale or conflicting grant".into());
                    }
                }
                let mut map = current.body;
                if map["metadata"]["resourceVersion"]
                    .as_str()
                    .is_none_or(str::is_empty)
                {
                    return Err("missing grant compare-and-swap version".into());
                }
                map["data"] = expected_map.clone();
                let updated = self.api.execute(ApiRequest::Replace(path, map))?;
                if updated.status != 200 || updated.body["data"] != expected_map {
                    return Err("grant map update was not confirmed".into());
                }
                Ok(GrantClusterResult::Delivered)
            }
        }
    }
}
