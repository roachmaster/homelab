//! Build bounded namespace requests for the disposable planner smoke.

use super::args::{bounded_process, kubectl_base_argv};
use crate::config::K3sConfig;
use crate::error::K8sError;
use crate::port::K3sRequest;
use crate::validation::validate_dns_label;
use forge_clients::process::{ProcessRequest, StdinPolicy};

pub(super) fn namespace_request(
    config: &K3sConfig,
    request: &K3sRequest,
    namespace: &str,
) -> Result<ProcessRequest, K8sError> {
    validate_dns_label("namespace", namespace)?;
    if config.kubeconfig_path.is_none()
        || !namespace.starts_with("forge-ci-smoke-")
        || !namespace.ends_with("-fixture")
    {
        return Err(K8sError::Validation(
            "expected the isolated planner namespace".into(),
        ));
    }
    let mut argv = kubectl_base_argv(config)?;
    let stdin = match request {
        K3sRequest::CreateRuntimeSmokeNamespace { .. } => {
            argv.extend(["create", "namespace", namespace, "-o", "json"].map(str::to_owned));
            StdinPolicy::Null
        }
        K3sRequest::DeleteRuntimeSmokeNamespace { uid, .. } => {
            if uid.len() != 36 || !uid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
                return Err(K8sError::Validation(
                    "expected the original fixture namespace UID".into(),
                ));
            }
            let path = format!("/api/v1/namespaces/{namespace}");
            argv.extend(["delete", "--raw", &path, "-f", "-"].map(str::to_owned));
            let options = serde_json::json!({
                "apiVersion": "v1",
                "kind": "DeleteOptions",
                "preconditions": {"uid": uid},
            });
            StdinPolicy::Bytes(options.to_string().into_bytes())
        }
        _ => unreachable!("the namespace argv builder accepts only its two typed requests"),
    };
    Ok(bounded_process(config, argv, stdin))
}
