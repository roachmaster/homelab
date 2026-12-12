//! Release a writer's immutable order to one registered Pod after database admission.
use super::{Assignment, PublishGrant, Repair, VerifiedPublishReceipt, WorkspaceJobOrder};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriterIntent {
    pub assignment: Assignment,
    pub lease: Uuid,
    pub main: String,
    pub kind: String,
    pub repair: Option<Repair>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish: Option<PublishGrant>,
}
impl WriterIntent {
    pub fn action(&self) -> Result<&'static str, String> {
        self.assignment.validate()?;
        let a = &self.assignment;
        if a.scope.owner != "mission-control"
            || a.scope.project != "homelab"
            || a.namespace != "cicd"
            || !matches!(a.scope.agent.as_str(), "codex" | "grok" | "agy" | "muse")
            || a.claim != format!("forge-{}-proxy-smoke-workspace", a.scope.agent)
            || self.lease.is_nil()
            || !super::coordinator::revision(&self.main)
        {
            return Err("invalid controller workspace scope".into());
        }
        match (self.kind.as_str(), &self.repair, &self.publish) {
            ("Sync", None, None) => Ok("prepare"),
            ("Publish", None, Some(grant)) => {
                grant.validate_for(&self.assignment, &self.main)?;
                Ok("publish")
            }
            ("Repair", Some(r), None)
                if !r.task_id.is_nil() && r.conflict.main_revision == self.main =>
            {
                r.stage
                    .job_action()
                    .ok_or_else(|| "terminal repair cannot run".into())
            }
            _ => Err("invalid workspace writer operation".into()),
        }
    }
    pub fn job_name(&self) -> String {
        format!("forge-ws-{}", self.lease.simple())
    }
}

#[derive(Clone, Debug)]
pub struct PendingWriter {
    pub generation: i64,
    pub intent: WriterIntent,
    pub job_uid: Option<Uuid>,
    pub pod_uid: Option<Uuid>,
}
#[derive(Debug)]
pub enum GrantStoreRequest {
    Probe {
        lease: Uuid,
        job: Uuid,
        pod: Uuid,
        unknown: bool,
    },
    Pending,
    Record {
        lease: Uuid,
        job: Uuid,
        pod: Uuid,
        evidence: Value,
    },
    Bind {
        lease: Uuid,
        job: Uuid,
        pod: Uuid,
    },
    VerifiedPublishReceipt {
        lease: Uuid,
        job: Uuid,
        pod: Uuid,
    },
}
pub enum GrantStoreResult {
    Pending(Vec<PendingWriter>),
    Bound(Option<Value>),
    VerifiedPublishReceipt(Option<Value>),
    Recorded(bool),
    Probed { new_alert: bool },
}
pub enum GrantClusterRequest {
    ReadAttachment {
        intent: WriterIntent,
        pod: Uuid,
        length: usize,
    },
    EnsureJob {
        intent: WriterIntent,
        bound: Option<Uuid>,
    },
    ObservePods {
        intent: WriterIntent,
        job: Uuid,
    },
    Deliver {
        intent: WriterIntent,
        job: Uuid,
        pod: Uuid,
        grant: Value,
        verified_receipt: Option<Value>,
    },
}
pub enum GrantClusterResult {
    Attachment(String),
    Job(Uuid),
    /// A bound Job is deleting or gone. Only the previously bound Pod may supply stop proof.
    ObserveOnly(Uuid),
    Pods(Vec<(Uuid, Value)>),
    Delivered,
}

pub struct WorkspaceGrantTask<S, K> {
    pub store: S,
    pub cluster: K,
}
#[derive(Default, Debug, PartialEq, Eq)]
pub struct GrantTurn {
    pub delivered: usize,
    pub waiting: usize,
    pub recorded: usize,
    pub new_stall_alerts: Vec<(String, Uuid)>,
    pub refused_agents: Vec<String>,
    pub refused: usize,
}
enum Admission {
    Delivered,
    Recorded,
    Waiting,
}
impl<S, K> WorkspaceGrantTask<S, K>
where
    S: IoClient<Request = GrantStoreRequest, Response = GrantStoreResult, Error = String>,
    K: IoClient<Request = GrantClusterRequest, Response = GrantClusterResult, Error = String>,
{
    fn admit(&self, order: PendingWriter) -> Result<Admission, String> {
        let intent = order.intent;
        intent.action()?;
        if order.generation < 1 {
            return Err("invalid durable order generation".into());
        }
        let (job, observe_only) = match self.cluster.execute(GrantClusterRequest::EnsureJob {
            intent: intent.clone(),
            bound: order.job_uid,
        })? {
            GrantClusterResult::Job(job) => (job, false),
            GrantClusterResult::ObserveOnly(job)
                if order.job_uid == Some(job) && order.pod_uid.is_some() =>
            {
                (job, true)
            }
            _ => return Err("missing bound Job and Pod identity".into()),
        };
        if job.is_nil() || order.job_uid.is_some_and(|bound| bound != job) {
            return Err("replacement Job is fenced".into());
        }
        let GrantClusterResult::Pods(pods) =
            self.cluster.execute(GrantClusterRequest::ObservePods {
                intent: intent.clone(),
                job,
            })?
        else {
            return Err("missing Pod observation".into());
        };
        let selected = match order.pod_uid {
            Some(id) => pods.iter().find(|(p, _)| *p == id),
            None if pods.len() <= 1 => pods.first(),
            None => return Err("multiple unbound Pods for one workspace lease".into()),
        };
        let Some((pod, specimen)) = selected else {
            return Ok(Admission::Waiting);
        };
        let pod = *pod;
        if pod.is_nil() || pod == job {
            return Err("invalid Pod observation".into());
        }
        if matches!(
            specimen["status"]["phase"].as_str(),
            Some("Succeeded" | "Failed")
        ) {
            if order.job_uid != Some(job) || order.pod_uid != Some(pod) {
                return Err("finished writer has no prior grant".into());
            }
            let evidence =
                super::writer_observation::observation(&intent, job, pod, specimen, |length| {
                    match self.cluster.execute(GrantClusterRequest::ReadAttachment {
                        intent: intent.clone(),
                        pod,
                        length,
                    })? {
                        GrantClusterResult::Attachment(bytes) => Ok(bytes),
                        _ => Err("missing writer attachment".into()),
                    }
                })?;
            return match self.store.execute(GrantStoreRequest::Record {
                lease: intent.lease,
                job,
                pod,
                evidence,
            })? {
                GrantStoreResult::Recorded(true) => Ok(Admission::Recorded),
                GrantStoreResult::Recorded(false) => Ok(Admission::Waiting),
                _ => Err("missing workspace observation acknowledgment".into()),
            };
        }
        if observe_only
            || !matches!(
                specimen["status"]["phase"].as_str(),
                Some("Pending" | "Running")
            )
            || matches!(
                specimen["status"]["reason"].as_str(),
                Some("NodeLost" | "NodeShutdown" | "ContainerStatusUnknown")
            )
        {
            return Ok(Admission::Waiting);
        }
        let GrantStoreResult::Bound(result) = self.store.execute(GrantStoreRequest::Bind {
            lease: intent.lease,
            job,
            pod,
        })?
        else {
            return Err("missing lease decision".into());
        };
        let Some(grant) = result else {
            return Ok(Admission::Waiting);
        };
        let mut expected = serde_json::to_value(&intent).map_err(|e| e.to_string())?;
        expected["job_uid"] = serde_json::json!(job);
        expected["pod_uid"] = serde_json::json!(pod);
        expected["generation"] = serde_json::json!(order.generation);
        if let Some(prior) = grant.get("stopped_predecessor") {
            // The restricted database function selects the predecessor. The typed
            // frozen-order validator below checks its distinct IDs and generation.
            if !prior.is_object() {
                return Err("invalid stopped predecessor grant".into());
            }
            expected["stopped_predecessor"] = prior.clone();
        }
        if grant != expected {
            return Err("grant changed the admitted workspace order".into());
        }
        let bytes = serde_json::to_vec(&grant).map_err(|e| e.to_string())?;
        WorkspaceJobOrder::read(
            &bytes[..],
            "workspace-job",
            &intent.assignment.scope.agent,
            &intent.lease.to_string(),
            &job.to_string(),
            &pod.to_string(),
        )?;
        let verified_receipt = if intent.kind == "Publish" {
            let publish_grant = intent
                .publish
                .as_ref()
                .ok_or_else(|| "publish order missing grant reference".to_owned())?;
            let GrantStoreResult::VerifiedPublishReceipt(raw_receipt) =
                self.store
                    .execute(GrantStoreRequest::VerifiedPublishReceipt {
                        lease: intent.lease,
                        job,
                        pod,
                    })?
            else {
                return Err("missing authoritative publish receipt response".into());
            };
            let Some(receipt_value) = raw_receipt else {
                return Ok(Admission::Waiting);
            };
            let parsed: VerifiedPublishReceipt = serde_json::from_value(receipt_value.clone())
                .map_err(|_| "invalid authoritative publish receipt".to_owned())?;
            parsed.validate_for(
                &intent.assignment,
                &intent.main,
                intent.lease,
                publish_grant,
            )?;
            Some(receipt_value)
        } else {
            None
        };
        match self.cluster.execute(GrantClusterRequest::Deliver {
            intent,
            job,
            pod,
            grant,
            verified_receipt,
        })? {
            GrantClusterResult::Delivered => Ok(Admission::Delivered),
            _ => Err("unexpected grant acknowledgment".into()),
        }
    }
}
impl<S, K> Task for WorkspaceGrantTask<S, K>
where
    S: IoClient<Request = GrantStoreRequest, Response = GrantStoreResult, Error = String>,
    K: IoClient<Request = GrantClusterRequest, Response = GrantClusterResult, Error = String>,
{
    type Input = ();
    type Output = GrantTurn;
    type Error = String;
    fn run(&self, (): ()) -> Result<GrantTurn, String> {
        let GrantStoreResult::Pending(orders) = self.store.execute(GrantStoreRequest::Pending)?
        else {
            return Err("unexpected pending workspace result".into());
        };
        if orders.len() > 4 {
            return Err("workspace order inventory exceeds installed assignments".into());
        }
        let mut report = GrantTurn::default();
        for order in orders {
            let agent = order.intent.assignment.scope.agent.clone();
            let bound = order.job_uid.zip(order.pod_uid);
            let lease = order.intent.lease;
            let outcome = self.admit(order);
            if let Some((job, pod)) = bound {
                let unknown = matches!(&outcome, Ok(Admission::Waiting) | Err(_));
                if !matches!(outcome, Ok(Admission::Recorded)) {
                    match self.store.execute(GrantStoreRequest::Probe {
                        lease,
                        job,
                        pod,
                        unknown,
                    }) {
                        Ok(GrantStoreResult::Probed { new_alert }) => {
                            if new_alert {
                                report.new_stall_alerts.push((agent.clone(), lease));
                            }
                        }
                        _ => {
                            report.refused += 1;
                            continue;
                        }
                    }
                }
            }
            match outcome {
                Ok(Admission::Recorded) => report.recorded += 1,
                Ok(Admission::Delivered) => report.delivered += 1,
                Ok(Admission::Waiting) => report.waiting += 1,
                Err(_) => {
                    report.refused += 1;
                    if matches!(agent.as_str(), "codex" | "grok" | "agy" | "muse") {
                        report.refused_agents.push(agent);
                    }
                }
            }
        }
        Ok(report)
    }
}
