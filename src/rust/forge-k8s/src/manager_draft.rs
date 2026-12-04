use crate::error::K8sError;
use crate::mcp_release::{invalid, read_json};
use crate::port::{K3sRequest, K3sResponse, KubectlOutput};
use forge_core::io_client::IoClient;

const NAMESPACE: &str = "database";
const CLAIM: &str = "postgres-manager";

pub(crate) fn cleanup(
    client: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    expected_uid: &str,
) -> Result<(), K8sError> {
    let run = |request| {
        let result = client.execute(request)?;
        if result.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "clean unused PostgreSQL manager draft storage".into(),
                exit_code: result.exit_code,
                stderr: result.stderr,
            });
        }
        Ok(result.stdout)
    };
    let get = |resource: &str, namespace: Option<&str>| {
        read_json(&run(K3sRequest::KubectlGet {
            resource: resource.into(),
            namespace: namespace.map(str::to_owned),
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Json),
        })?)
    };
    let found = get("pvc", Some(NAMESPACE))?;
    let claim = found["items"]
        .as_array()
        .ok_or_else(|| invalid("invalid claim inventory"))?
        .iter()
        .find(|claim| claim["metadata"]["name"] == CLAIM);
    let volume = format!("pvc-{expected_uid}");
    if let Some(claim) = claim {
        let annotation = &claim["metadata"]["annotations"];
        if claim["metadata"]["uid"] != expected_uid
            || annotation["helm.sh/resource-policy"] != "keep"
            || annotation["meta.helm.sh/release-name"] != CLAIM
            || annotation["meta.helm.sh/release-namespace"] != NAMESPACE
            || claim["spec"]["volumeName"] != volume
        {
            return Err(invalid(
                "unexpected PostgreSQL manager draft claim identity",
            ));
        }
    }
    let active = get("pods", Some(NAMESPACE))?;
    let pods = active["items"]
        .as_array()
        .ok_or_else(|| invalid("invalid pod inventory"))?;
    if pods.iter().any(|pod| {
        pod["spec"]["volumes"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|item| item["persistentVolumeClaim"]["claimName"] == CLAIM)
    }) {
        return Err(invalid("the PostgreSQL manager claim is mounted by a pod"));
    }
    let pv = get(&format!("pv/{volume}"), None)?;
    if pv["spec"]["persistentVolumeReclaimPolicy"] != "Retain"
        || pv["spec"]["claimRef"]["uid"] != expected_uid
        || pv["spec"]["claimRef"]["name"] != CLAIM
        || pv["spec"]["claimRef"]["namespace"] != NAMESPACE
    {
        return Err(invalid(
            "manager draft volume is outside the retained claim",
        ));
    }
    let (object, volume_claim_uid) = match claim {
        Some(claim) => (claim, None),
        None if pv["status"]["phase"] == "Released" => (&pv, Some(expected_uid.into())),
        None => {
            return Err(K8sError::NotReady(
                "manager draft volume has not been released".into(),
            ))
        }
    };
    let uid = object["metadata"]["uid"]
        .as_str()
        .ok_or_else(|| invalid("manager draft storage resource has no UID"))?;
    let resource_version = object["metadata"]["resourceVersion"]
        .as_str()
        .ok_or_else(|| invalid("manager draft storage resource has no resource version"))?;
    run(K3sRequest::DeletePostgresManagerDraft {
        uid: uid.into(),
        resource_version: resource_version.into(),
        volume_claim_uid,
    })?;
    Ok(())
}
