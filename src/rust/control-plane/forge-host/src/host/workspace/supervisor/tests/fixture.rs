//! Shared supervisor test identities, grant template, and terminal container status.
use forge_work::worker::workspace_sync::Assignment;
use serde_json::{json, Value};

pub(crate) const JOB: &str = "3b09a1e3-e5cc-449e-abc2-4b72e0d9e5d0";
pub(crate) const POD: &str = "44d4fac6-0c9d-47b1-9153-f94d365624e6";
pub(crate) const OTHER: &str = "191bea99-50a1-4716-a21d-91a651252970";
pub(crate) const MAP: &str = "/api/v1/namespaces/cicd/configmaps/forge-grok-writer-grant";
pub(crate) const JOBS: &str = "/apis/batch/v1/namespaces/cicd/jobs";

pub(crate) fn template() -> Value {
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

pub(crate) fn done(container: &str, message: Option<&Value>) -> Value {
    let mut result = json!({"name":container,"state":{"terminated":{"exitCode":0,"finishedAt":"2026-12-05T07:00:00Z"}}});
    if let Some(m) = message {
        result["state"]["terminated"]["message"] = json!(m.to_string());
    }
    result
}
