//! Validate the final Pod observation before a controller can release a PVC writer.
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

/// A deleted Job name, a terminal Job counter, or a previously terminated
/// container cannot certify the current process. Compare the two recorded UIDs,
/// ownership and the complete Pod specimen, including ephemeral containers.
pub fn pod_stopped(pod: &Value, namespace: &str, job_uid: Uuid, pod_uid: Uuid) -> bool {
    if job_uid.is_nil()
        || pod_uid.is_nil()
        || job_uid == pod_uid
        || pod["apiVersion"] != "v1"
        || pod["kind"] != "Pod"
        || matches!(
            pod["status"]["reason"].as_str(),
            Some("NodeLost" | "NodeShutdown" | "ContainerStatusUnknown")
        )
        || pod["metadata"]["namespace"] != namespace
        || pod["metadata"]["uid"].as_str().and_then(|v| v.parse().ok()) != Some(pod_uid)
        || !matches!(
            pod["status"]["phase"].as_str(),
            Some("Failed" | "Succeeded")
        )
    {
        return false;
    }
    let Some(owners) = pod["metadata"]["ownerReferences"].as_array() else {
        return false;
    };
    let mut controllers = owners.iter().filter(|o| o["controller"] == true);
    if !controllers.next().is_some_and(|owner| {
        owner["kind"] == "Job"
            && owner["apiVersion"] == "batch/v1"
            && owner["uid"].as_str().and_then(|v| v.parse().ok()) == Some(job_uid)
    }) || controllers.next().is_some()
    {
        return false;
    }
    [
        ("containers", "containerStatuses"),
        ("initContainers", "initContainerStatuses"),
        ("ephemeralContainers", "ephemeralContainerStatuses"),
    ]
    .iter()
    .all(|&(declared, observed)| {
        let spec = &pod["spec"][declared];
        let statuses = &pod["status"][observed];
        let list = |v: &Value| v.is_null() || v.is_array();
        if !list(spec) || !list(statuses) {
            return false;
        }
        let names = spec
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| v["name"].as_str().filter(|s| !s.is_empty()))
            .collect::<Option<BTreeSet<_>>>();
        let Some(mut names) = names else { return false };
        if (declared == "containers" && names.is_empty())
            || names.len() != spec.as_array().map_or(0, Vec::len)
        {
            return false;
        }
        let all = statuses.as_array().into_iter().flatten().all(|s| {
            let Some(state) = s["state"].as_object() else {
                return false;
            };
            let exit = &s["state"]["terminated"];
            state.len() == 1
                && state.contains_key("terminated")
                && !matches!(
                    exit["reason"].as_str(),
                    Some("ContainerStatusUnknown" | "NodeLost" | "NodeShutdown")
                )
                && exit["exitCode"]
                    .as_i64()
                    .is_some_and(|v| (0..=255).contains(&v))
                && exit["finishedAt"].as_str().is_some_and(|v| {
                    v.ends_with('Z')
                        && v.contains('T')
                        && !v.starts_with("0001-")
                        && forge_ci_common::events::parse_utc_timestamp(v).is_ok()
                })
                && s["name"].as_str().is_some_and(|n| names.remove(n))
        });
        all && names.is_empty()
    })
}

/// An OOM event can prove loss of the writer, never the success of its Git operation.
pub fn writer_oom_stopped(pod: &Value, namespace: &str, job: Uuid, uid: Uuid) -> bool {
    pod_stopped(pod, namespace, job, uid)
        && pod["status"]["phase"] == "Failed"
        && pod["status"]["containerStatuses"]
            .as_array()
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item["name"] == "writer"
                        && item["state"]["terminated"]["reason"] == "OOMKilled"
                        && item["state"]["terminated"]["exitCode"].as_i64() == Some(137)
                })
            })
}

#[cfg(test)]
#[path = "tests/termination.rs"]
mod tests;
