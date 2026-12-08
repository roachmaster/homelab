//! Compare execution-bearing Job fields to the chart rendered before admission.
use crate::error::K8sError;
use crate::mcp_release::invalid;
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) struct IssuedJob(Value);

impl IssuedJob {
    pub(super) fn from_manifest(raw: &str, name: &str) -> Result<Self, K8sError> {
        let mut job = None;
        for document in serde_yaml_ng::Deserializer::from_str(raw) {
            let value = Value::deserialize(document)
                .map_err(|_| invalid("cannot decode the protected smoke manifest"))?;
            if value["kind"] != "Job" {
                continue;
            }
            if job.is_some()
                || value["apiVersion"] != "batch/v1"
                || value["metadata"]["name"] != name
            {
                return Err(invalid("unexpected Job in protected smoke manifest"));
            }
            job = Some(Self(value));
        }
        job.ok_or_else(|| invalid("protected smoke manifest has no Job"))
    }

    pub(super) fn confirm(&self, observed: &Value, namespace: &str) -> Result<(), K8sError> {
        let intended = &self.0;
        let labels = &intended["spec"]["template"]["metadata"]["labels"];
        let mut spec = observed["spec"]["template"]["spec"].clone();
        for (field, default) in [
            ("dnsPolicy", json!("ClusterFirst")),
            ("schedulerName", json!("default-scheduler")),
            ("terminationGracePeriodSeconds", json!(30)),
            ("serviceAccountName", json!("default")),
            ("serviceAccount", json!("default")),
            ("hostNetwork", json!(false)),
            ("hostPID", json!(false)),
            ("hostIPC", json!(false)),
        ] {
            discard_default(&mut spec, field, &default);
        }
        for group in ["containers", "initContainers"] {
            if let Some(containers) = spec.get_mut(group).and_then(Value::as_array_mut) {
                for container in containers {
                    discard_default(
                        container,
                        "terminationMessagePath",
                        &json!("/dev/termination-log"),
                    );
                    discard_default(container, "terminationMessagePolicy", &json!("File"));
                    discard_default(container, "resources", &json!({}));
                    if let Some(probe) = container.get_mut("startupProbe") {
                        discard_default(probe, "successThreshold", &json!(1));
                        discard_default(probe, "timeoutSeconds", &json!(1));
                    }
                }
            }
        }
        if let Some(volumes) = spec.get_mut("volumes").and_then(Value::as_array_mut) {
            for volume in volumes {
                for kind in ["configMap", "secret"] {
                    if let Some(source) = volume.get_mut(kind) {
                        discard_default(source, "defaultMode", &json!(420));
                    }
                }
            }
        }
        let declared = &intended["spec"];
        let actual = &observed["spec"];
        if observed["apiVersion"] != "batch/v1"
            || observed["kind"] != "Job"
            || observed["metadata"]["name"] != intended["metadata"]["name"]
            || observed["metadata"]["namespace"] != namespace
            || actual["backoffLimit"] != declared["backoffLimit"]
            || actual["activeDeadlineSeconds"] != declared["activeDeadlineSeconds"]
            || !labels.as_object().is_some_and(|l| {
                l.iter()
                    .all(|(k, v)| actual["template"]["metadata"]["labels"].get(k) == Some(v))
            })
            || spec != declared["template"]["spec"]
        {
            return Err(invalid(
                "completed Job differs from the protected rendered workload",
            ));
        }
        Ok(())
    }
}

/// Kubernetes includes these defaults when reading back a Job. The issued
/// charts omit each of them; changing a default must fail the comparison.
fn discard_default(object: &mut Value, key: &str, value: &Value) {
    if object.get(key) == Some(value) {
        if let Some(map) = object.as_object_mut() {
            map.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_api_defaults_and_refuses_changes_to_code_inputs_commands_or_mounts() {
        let job = json!({"apiVersion":"batch/v1","kind":"Job","metadata":{"name":"build"},"spec":{
        "backoffLimit":0,"activeDeadlineSeconds":500,"template":{"metadata":{"labels":{"source":"planner"}},"spec":{
            "initContainers":[{"name":"build","command":["cargo"],"args":["--locked"],"volumeMounts":[{"name":"source","mountPath":"/source","readOnly":true}]}],
            "containers":[{"name":"verify","command":["sha256sum"]}],
            "volumes":[{"name":"source","emptyDir":{}},{"name":"registry","hostPath":{"type":"File","path":"/protected/registry"}}],
            "automountServiceAccountToken":false
        }}}});
        let issued = IssuedJob::from_manifest(&job.to_string(), "build").unwrap();
        let mut actual = job;
        actual["metadata"]["namespace"] = json!("fixture");
        actual["spec"]["template"]["spec"]["initContainers"][0]["resources"] = json!({});
        issued.confirm(&actual, "fixture").unwrap();
        for (pointer, changed) in [
            (
                "/spec/template/spec/initContainers/0/command",
                json!(["true"]),
            ),
            (
                "/spec/template/spec/initContainers/0/args",
                json!(["--help"]),
            ),
            (
                "/spec/template/spec/initContainers/0/volumeMounts/0/readOnly",
                json!(false),
            ),
            (
                "/spec/template/spec/volumes/0",
                json!({"name":"source","hostPath":{"path":"/other"}}),
            ),
            (
                "/spec/template/spec/volumes/1/hostPath/path",
                json!("/other"),
            ),
            (
                "/spec/template/spec/automountServiceAccountToken",
                json!(true),
            ),
        ] {
            let mut observed = actual.clone();
            *observed.pointer_mut(pointer).unwrap() = changed;
            assert!(issued.confirm(&observed, "fixture").is_err(), "{pointer}");
        }
    }
}
