//! Read the controller-projected assignment and execute Git only for its bound writer.
use super::git_checkout::canonical_agent_feature_ref;
use super::writer_fence::{WriterFence, WriterIdentity};
use super::{
    Assignment, CheckoutError, CheckoutReceipt, Repair, SyncAttempt, WorkspaceCheckout,
    WriterMessage,
};
use forge_clients::{fs::FsOps, git::GitOps};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};
use uuid::Uuid;

/// Receipt-gated publication authority projected into a `FORGE_JOB_ACTION=publish` order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishGrant {
    pub receipt: CheckoutReceipt,
    pub target_ref: String,
    pub verification_digest: String,
}

impl PublishGrant {
    pub fn validate_for(&self, assigned: &Assignment, main: &str) -> Result<(), String> {
        let allowed_ref = canonical_agent_feature_ref(&assigned.scope.agent)
            .map_err(|_| "unsupported workspace publish agent".to_owned())?;
        if self.target_ref != allowed_ref {
            return Err(format!(
                "refused cross-agent or non-feature publish target `{}` for `{}` (only `{allowed_ref}` is permitted)",
                self.target_ref, assigned.scope.agent
            ));
        }
        if !hex64(&self.verification_digest) || self.verification_digest.bytes().all(|b| b == b'0')
        {
            return Err("missing or invalid publish verification receipt digest".into());
        }
        let r = &self.receipt;
        if r.attempt.scope != assigned.scope
            || r.attempt.lease.is_nil()
            || r.attempt.main_revision != main
            || r.assigned_branch != assigned.branch
            || ![
                &r.fetched_feature,
                &r.checkpoint,
                &r.candidate,
                &r.candidate_tree,
            ]
            .iter()
            .all(|oid| super::coordinator::revision(oid))
        {
            return Err("publish receipt does not match the assigned workspace scope".into());
        }
        Ok(())
    }
}

fn hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

struct OrderPublishGate<'a> {
    assigned: &'a Assignment,
    main: &'a str,
    grant: Option<&'a PublishGrant>,
}

impl IoClient for OrderPublishGate<'_> {
    type Request = CheckoutReceipt;
    type Response = ();
    type Error = String;

    fn execute(&self, request: CheckoutReceipt) -> Result<(), String> {
        let grant = self
            .grant
            .ok_or_else(|| "missing verified publish receipt grant".to_owned())?;
        grant.validate_for(self.assigned, self.main)?;
        if request != grant.receipt {
            return Err("publish receipt differs from the admitted verification grant".into());
        }
        Ok(())
    }
}

// Leave room for Kubernetes object metadata within a one-MiB projection.
pub const MAX_PROJECTED_BYTES: usize = 960 * 1024;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceJobOrder {
    stopped_predecessor: Option<WriterIdentity>,
    generation: i64,
    job_uid: Uuid,
    pod_uid: Uuid,
    assignment: Assignment,
    kind: String,
    main: String,
    lease: Uuid,
    repair: Option<Repair>,
    #[serde(default)]
    publish: Option<PublishGrant>,
}

impl WorkspaceJobOrder {
    fn identity(&self) -> WriterIdentity {
        WriterIdentity {
            generation: self.generation,
            lease: self.lease,
            job_uid: self.job_uid,
            pod_uid: self.pod_uid,
        }
    }

    pub fn read(
        input: impl Read,
        role: &str,
        agent: &str,
        lease: &str,
        job_uid: &str,
        pod_uid: &str,
    ) -> Result<Self, String> {
        let mut bytes = vec![];
        input
            .take((MAX_PROJECTED_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "unreadable workspace order")?;
        if bytes.len() > MAX_PROJECTED_BYTES {
            return Err("oversized workspace order".into());
        }
        let order: Self = serde_json::from_slice(&bytes).map_err(|_| "invalid workspace order")?;
        order.assignment.validate()?;
        let assigned = &order.assignment;
        if !matches!(
            assigned.scope.agent.as_str(),
            "grok" | "codex" | "agy" | "muse"
        ) || role != "workspace-job"
            || agent != assigned.scope.agent
            || lease.parse::<Uuid>().ok() != Some(order.lease)
            || order.lease.is_nil()
            || order.generation < 1
            || job_uid.parse().ok() != Some(order.job_uid)
            || pod_uid.parse().ok() != Some(order.pod_uid)
            || order.job_uid.is_nil()
            || order.pod_uid.is_nil()
            || order
                .stopped_predecessor
                .as_ref()
                .is_some_and(|p| !p.precedes(&order.identity()))
            || order.lease == order.job_uid
            || order.lease == order.pod_uid
            || order.job_uid == order.pod_uid
            || assigned.namespace != "cicd"
            || assigned.scope.owner != "mission-control"
            || assigned.scope.project != "homelab"
            || assigned.claim != format!("forge-{}-proxy-smoke-workspace", assigned.scope.agent)
        {
            return Err("order does not match the assigned writer".into());
        }
        if !super::coordinator::revision(&order.main) {
            return Err("invalid assigned main revision".into());
        }
        if let Some(grant) = &order.publish {
            grant.validate_for(&order.assignment, &order.main)?;
        }
        Ok(order)
    }
}
pub struct WorkspaceWriterTask<'a> {
    pub git: &'a dyn GitOps,
    pub fs: &'a dyn FsOps,
    pub checkout: &'a Path,
    pub evidence: &'a Path,
    pub remote: &'a str,
    pub action: &'a str,
}

impl WorkspaceWriterTask<'_> {
    /// Execute a projected writer order with an explicit receipt gate for `FORGE_JOB_ACTION=publish`.
    pub fn run_with_publish_gate(
        &self,
        order: WorkspaceJobOrder,
        gate: &impl IoClient<Request = CheckoutReceipt, Response = (), Error = String>,
    ) -> Result<WriterMessage, String> {
        let assigned = &order.assignment;
        let checkout = WorkspaceCheckout::new(
            self.git,
            self.fs,
            self.checkout.to_owned(),
            self.remote.to_owned(),
            assigned.clone(),
        )
        .map_err(|_| "invalid checkout configuration")?;
        let valid_action = match (
            order.kind.as_str(),
            self.action,
            order.repair.as_ref(),
            order.publish.as_ref(),
        ) {
            ("Sync", "prepare", None, None) => true,
            ("Publish", "publish", None, Some(grant)) => {
                grant.validate_for(assigned, &order.main)?;
                true
            }
            ("Repair", "continue" | "abort", Some(r), None) => {
                r.stage.job_action() == Some(self.action)
                    && r.conflict.main_revision == order.main
                    && !r.task_id.is_nil()
            }
            _ => false,
        };
        if !valid_action {
            return Err("workspace Job operation differs from its order".into());
        }
        let fence = WriterFence::acquire(self.evidence)?;
        let identity = order.identity();
        fence.admit(assigned, &identity)?;
        let attempt = if let Some(grant) = &order.publish {
            grant.receipt.attempt.clone()
        } else {
            SyncAttempt {
                scope: assigned.scope.clone(),
                lease: order.repair.as_ref().map_or(order.lease, |r| r.task_id),
                main_revision: order.main.clone(),
            }
        };
        let source = if self.action == "prepare" {
            fence.recovery_source(self.checkout, assigned, order.stopped_predecessor.as_ref())?
        } else {
            None
        };
        let interrupted = match source {
            Some(source) => match checkout.interrupted_conflict(&attempt, source) {
                Ok(value) => value,
                Err(error) => return classify(Err(error)),
            },
            None => None,
        };
        if interrupted.is_none() {
            if let Err(error) = checkout.inspect_for_writer(&attempt, order.repair.as_ref()) {
                return classify(Err(error));
            }
        }
        fence.begin(
            self.checkout,
            assigned,
            &identity,
            order.stopped_predecessor.as_ref(),
            source.filter(|_| interrupted.is_some()),
        )?;
        if let Some(proof) = interrupted {
            return classify(
                checkout
                    .adopt_conflict(&attempt, proof)
                    .map(|conflict| WriterMessage::Conflict { conflict }),
            );
        }
        let result = match self.action {
            "prepare" => checkout
                .prepare(attempt)
                .map(|checkout| WriterMessage::Prepared { checkout }),
            "continue" => checkout
                .resume(attempt)
                .map(|checkout| WriterMessage::Prepared { checkout }),
            "abort" => checkout
                .abort_repair(&attempt)
                .map(|checkpoint| WriterMessage::Aborted { checkpoint }),
            "publish" => {
                let grant = order
                    .publish
                    .as_ref()
                    .ok_or_else(|| "missing verified publish receipt grant".to_owned())?;
                checkout
                    .publish_verified_ref(&grant.receipt, &grant.target_ref, gate)
                    .map(|()| WriterMessage::Published {
                        ref_name: grant.target_ref.clone(),
                        before_oid: grant.receipt.fetched_feature.clone(),
                        after_oid: grant.receipt.candidate.clone(),
                        tree_sha: grant.receipt.candidate_tree.clone(),
                        verification_digest: grant.verification_digest.clone(),
                    })
            }
            _ => unreachable!("writer action was validated before acquisition"),
        };
        let mut message = classify(result)?;
        if let WriterMessage::Prepared { checkout: receipt } = &mut message {
            if let Err(error) = checkout.export_for_verification(receipt) {
                return classify(Err(error));
            }
        }
        Ok(message)
    }
}

impl Task for WorkspaceWriterTask<'_> {
    type Input = WorkspaceJobOrder;
    type Output = WriterMessage;
    type Error = String;
    fn run(&self, order: Self::Input) -> Result<Self::Output, Self::Error> {
        let assigned = order.assignment.clone();
        let main = order.main.clone();
        let grant = order.publish.clone();
        let gate = OrderPublishGate {
            assigned: &assigned,
            main: &main,
            grant: grant.as_ref(),
        };
        self.run_with_publish_gate(order, &gate)
    }
}

fn classify(result: Result<WriterMessage, CheckoutError>) -> Result<WriterMessage, String> {
    match result {
        Ok(value) => Ok(value),
        Err(CheckoutError::Conflict(conflict)) => Ok(WriterMessage::Conflict { conflict }),
        Err(CheckoutError::CrossAgentRefRefused {
            agent,
            attempted_ref,
            allowed_ref,
        }) => Err(format!(
            "refused cross-agent or non-feature publish for {agent}: {attempted_ref} (only {allowed_ref} is permitted)"
        )),
        Err(CheckoutError::RemoteChanged { observed }) => {
            Ok(WriterMessage::RemoteChanged { observed })
        }
        Err(CheckoutError::StaleFeatureLease { expected, observed }) => Ok(WriterMessage::Retry {
            reason: format!("assigned feature ref changed from {expected} to {observed}; fresh verification required"),
        }),
        Err(CheckoutError::Operational(_)) => Ok(WriterMessage::Retry {
            reason: "workspace Git operation failed".into(),
        }),
        Err(CheckoutError::Uncertain(_)) => {
            Err("workspace process cleanup or observation is uncertain".into())
        }
    }
}

#[cfg(test)]
#[path = "tests/writer_task.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/publish_offline.rs"]
mod publish_offline;
