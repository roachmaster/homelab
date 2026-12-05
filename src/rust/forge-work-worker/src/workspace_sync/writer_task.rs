//! Read the controller-projected assignment and execute Git only for its bound writer.
use super::writer_fence::{WriterFence, WriterIdentity};
use super::{Assignment, CheckoutError, Repair, SyncAttempt, WorkspaceCheckout, WriterMessage};
use forge_clients::{fs::FsOps, git::GitOps};
use forge_core::task::Task;
use serde::Deserialize;
use std::{io::Read, path::Path};
use uuid::Uuid;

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
impl Task for WorkspaceWriterTask<'_> {
    type Input = WorkspaceJobOrder;
    type Output = WriterMessage;
    type Error = String;
    fn run(&self, order: Self::Input) -> Result<Self::Output, Self::Error> {
        let assigned = &order.assignment;
        let checkout = WorkspaceCheckout::new(
            self.git,
            self.fs,
            self.checkout.to_owned(),
            self.remote.to_owned(),
            assigned.clone(),
        )
        .map_err(|_| "invalid checkout configuration")?;
        let valid_action = match (order.kind.as_str(), self.action, order.repair.as_ref()) {
            ("Sync", "prepare", None) => true,
            ("Repair", "continue" | "abort", Some(r)) => {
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
        let attempt = SyncAttempt {
            scope: assigned.scope.clone(),
            lease: order.repair.as_ref().map_or(order.lease, |r| r.task_id),
            main_revision: order.main.clone(),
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

fn classify(result: Result<WriterMessage, CheckoutError>) -> Result<WriterMessage, String> {
    match result {
        Ok(value) => Ok(value),
        Err(CheckoutError::Conflict(conflict)) => Ok(WriterMessage::Conflict { conflict }),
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
