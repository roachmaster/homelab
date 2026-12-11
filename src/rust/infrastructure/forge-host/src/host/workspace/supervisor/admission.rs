//! Confirm server defaulting and fail-closed admission before issuing a real workspace Job.
use super::{
    api::{ApiReply, ApiRequest},
    cluster::{workspace_volume_index, Cluster},
};
use forge_core::io_client::IoClient;
use forge_work::worker::workspace_sync::{Assignment, SyncScope, WriterIntent};
use serde_json::json;

const DRY_RUN: &str = "/apis/batch/v1/namespaces/cicd/jobs?dryRun=All";
pub(super) fn qualify<A: IoClient<Request = ApiRequest, Response = ApiReply, Error = String>>(
    cluster: &Cluster<A>,
) -> Result<(), String> {
    for agent in ["codex", "grok", "agy", "muse"] {
        let assignment = Assignment {
            scope: SyncScope {
                owner: "mission-control".into(),
                project: "homelab".into(),
                agent: agent.into(),
            },
            namespace: "cicd".into(),
            claim: format!("forge-{agent}-proxy-smoke-workspace"),
            branch: format!("feature/{agent}"),
        };
        // Coordinator IDs are a separate namespace from the freshly issued writer leases.
        let intent = WriterIntent {
            lease: assignment.coordinator_id()?,
            assignment,
            main: "0".repeat(40),
            kind: "Sync".into(),
            repair: None,
            publish: None,
        };
        let mut job = cluster.job(&intent)?;
        let positive = cluster
            .api
            .execute(ApiRequest::Create(DRY_RUN.into(), job.clone()))?;
        if positive.status != 201
            || positive.body["metadata"]["name"] != intent.job_name()
            || positive.body["kind"] != "Job"
        {
            return Err(format!(
                "canonical {agent} writer failed Kubernetes server dry run ({})",
                positive.status
            ));
        }
        workspace_volume_index(&positive.body, &intent.assignment.claim)?;
        let index = workspace_volume_index(&job, &intent.assignment.claim)?;
        let mut other_workspace = job.clone();
        let other_agent = if agent == "codex" { "grok" } else { "codex" };
        other_workspace["spec"]["template"]["spec"]["volumes"][index]["persistentVolumeClaim"]
            ["claimName"] = json!(format!("forge-{other_agent}-proxy-smoke-workspace"));
        job["spec"]["template"]["spec"]["containers"][0]["command"] = json!(["/usr/bin/false"]);
        for (probe, changed) in [("command", job), ("workspace", other_workspace)] {
            let negative = cluster
                .api
                .execute(ApiRequest::Create(DRY_RUN.into(), changed))?;
            if !matches!(negative.status, 403 | 422)
                || negative.body["kind"] != "Status"
                || !negative.body["message"]
                    .as_str()
                    .is_some_and(|s| s.contains(&format!("forge-workspace-writer-{agent}")))
            {
                return Err(format!(
                    "{agent} writer {probe} restriction was not confirmed by Kubernetes admission"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::{Arc, Mutex};
    struct Server {
        calls: Mutex<Vec<String>>,
        negative: &'static str,
    }
    impl IoClient for Server {
        type Request = ApiRequest;
        type Response = ApiReply;
        type Error = String;
        fn execute(&self, req: ApiRequest) -> Result<ApiReply, String> {
            let ApiRequest::Create(path, job) = req else {
                panic!("unexpected Kubernetes request")
            };
            assert_eq!(path, DRY_RUN);
            let agent = job["metadata"]["labels"]["agent"].as_str().unwrap();
            self.calls.lock().unwrap().push(agent.into());
            if job["spec"]["template"]["spec"]["containers"][0]["command"]
                == json!(["/usr/bin/false"])
                || job["spec"]["template"]["spec"]["volumes"][0]["persistentVolumeClaim"]
                    ["claimName"]
                    != format!("forge-{agent}-proxy-smoke-workspace")
            {
                return Ok(match self.negative {
                    "policy" => ApiReply {
                        status: 422,
                        body: json!({"kind":"Status","message":format!("denied by forge-workspace-writer-{agent}")}),
                    },
                    "other" => ApiReply {
                        status: 403,
                        body: json!({"kind":"Status","message":"quota exceeded"}),
                    },
                    "unenforced" => ApiReply {
                        status: 201,
                        body: job,
                    },
                    _ => unreachable!(),
                });
            }
            Ok(ApiReply {
                status: 201,
                body: job,
            })
        }
    }
    #[test]
    fn every_canonical_job_must_be_admitted_and_its_policy_must_reject_a_changed_command() {
        for mode in ["policy", "other", "unenforced"] {
            let templates:Value=["codex","grok","agy","muse"].into_iter().map(|agent|
                (agent.to_string(),json!({"kind":"Job","metadata":{"name":"@job","namespace":"cicd","labels":{"agent":agent}},"spec":{"template":{"spec":{"containers":[{"command":["/run/forge-version/forge-workspace-job"]}],"volumes":[{"name":"workspace","persistentVolumeClaim":{"claimName":"@claim"}}]}}}}))).collect();
            let cluster = Cluster {
                api: Server {
                    calls: Default::default(),
                    negative: mode,
                },
                template: Arc::new(templates),
                reports: "/unused".into(),
            };
            assert_eq!(qualify(&cluster).is_ok(), mode == "policy");
            assert_eq!(
                cluster.api.calls.lock().unwrap().len(),
                if mode == "policy" { 12 } else { 2 }
            );
        }
    }
}
