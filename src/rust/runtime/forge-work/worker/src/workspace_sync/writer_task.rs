//! Read the controller-projected assignment and execute Git only for its bound writer.
use super::git_checkout::canonical_agent_feature_ref;
use super::writer_fence::{WriterFence, WriterIdentity};
use super::{
    Assignment, CheckoutError, CheckoutReceipt, Repair, SyncAttempt, SyncScope, WorkspaceCheckout,
    WriterMessage,
};
use forge_clients::{
    fs::{FsOps, FsRequest, FsResponse},
    git::GitOps,
};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// Order-level reference to an independently verified publication receipt.
/// The order itself never supplies a `CheckoutReceipt`; the writer gate reads
/// the authoritative receipt from an independent `PublishReceiptAuthority`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishGrant {
    pub receipt_id: Uuid,
    pub target_ref: String,
    pub verification_digest: String,
}

impl PublishGrant {
    pub fn validate_for(&self, assigned: &Assignment, _main: &str) -> Result<(), String> {
        if self.receipt_id.is_nil() {
            return Err("missing verified publish receipt identity".into());
        }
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
        Ok(())
    }
}

/// Lookup request sent to the independent publication receipt authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishAuthorityQuery {
    pub scope: SyncScope,
    pub lease: Uuid,
    pub receipt_id: Uuid,
    pub main_revision: String,
}

/// Independently produced verification receipt resolved from the publication
/// receipt authority (`forge_kernel.workspace_publish_receipts` / supervisor projection).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedPublishReceipt {
    pub receipt_id: Uuid,
    pub lease: Uuid,
    pub source_lease: Uuid,
    pub target_ref: String,
    pub verification_digest: String,
    pub receipt: CheckoutReceipt,
}

impl VerifiedPublishReceipt {
    pub fn validate_for(
        &self,
        assigned: &Assignment,
        main: &str,
        lease: Uuid,
        grant: &PublishGrant,
    ) -> Result<(), String> {
        grant.validate_for(assigned, main)?;
        if self.receipt_id != grant.receipt_id
            || self.lease != lease
            || self.source_lease.is_nil()
            || self.target_ref != grant.target_ref
            || self.verification_digest != grant.verification_digest
        {
            return Err("verified publication receipt disagrees with the admitted order".into());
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
            return Err(
                "verified publication receipt does not match the assigned workspace scope".into(),
            );
        }
        Ok(())
    }
}

/// Authority reader consuming the supervisor-projected `verified-receipt.json`
/// independently of `order.json`.
pub struct FilePublishReceiptAuthority<'a> {
    fs: &'a dyn FsOps,
    path: PathBuf,
}

impl<'a> FilePublishReceiptAuthority<'a> {
    pub fn new(fs: &'a dyn FsOps, path: PathBuf) -> Self {
        Self { fs, path }
    }
}

impl IoClient for FilePublishReceiptAuthority<'_> {
    type Request = PublishAuthorityQuery;
    type Response = Option<VerifiedPublishReceipt>;
    type Error = String;

    fn execute(
        &self,
        request: PublishAuthorityQuery,
    ) -> Result<Option<VerifiedPublishReceipt>, String> {
        if request.receipt_id.is_nil() || request.lease.is_nil() {
            return Err("invalid publish authority query".into());
        }
        match self
            .fs
            .execute(FsRequest::IsSymlink(self.path.clone()))
            .map_err(|_| "cannot inspect projected publish receipt".to_owned())?
        {
            FsResponse::Bool(false) => {}
            _ => return Err("refusing symlinked publish receipt".into()),
        }
        if !self
            .fs
            .exists(self.path.clone())
            .map_err(|_| "cannot stat projected publish receipt".to_owned())?
        {
            return Ok(None);
        }
        let bytes = self
            .fs
            .read_bytes(self.path.clone())
            .map_err(|_| "cannot read projected publish receipt".to_owned())?;
        if bytes.len() > MAX_PROJECTED_BYTES {
            return Err("oversized projected publish receipt".into());
        }
        let verified: VerifiedPublishReceipt = serde_json::from_slice(&bytes)
            .map_err(|_| "invalid projected publish receipt".to_owned())?;
        if verified.receipt_id != request.receipt_id
            || verified.lease != request.lease
            || verified.receipt.attempt.scope != request.scope
            || verified.receipt.attempt.main_revision != request.main_revision
        {
            return Ok(None);
        }
        Ok(Some(verified))
    }
}

fn hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

struct AuthorityReceiptGate<'a> {
    verified: &'a VerifiedPublishReceipt,
}

impl IoClient for AuthorityReceiptGate<'_> {
    type Request = CheckoutReceipt;
    type Response = ();
    type Error = String;

    fn execute(&self, request: CheckoutReceipt) -> Result<(), String> {
        if request != self.verified.receipt {
            return Err("checkout receipt differs from the authority-verified receipt".into());
        }
        Ok(())
    }
}

struct MissingPublishAuthority;

impl IoClient for MissingPublishAuthority {
    type Request = PublishAuthorityQuery;
    type Response = Option<VerifiedPublishReceipt>;
    type Error = String;

    fn execute(
        &self,
        _request: PublishAuthorityQuery,
    ) -> Result<Option<VerifiedPublishReceipt>, String> {
        Err("publish requires an independent verified receipt authority".into())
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
    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn assignment(&self) -> &Assignment {
        &self.assignment
    }

    pub fn lease(&self) -> Uuid {
        self.lease
    }

    pub fn main(&self) -> &str {
        &self.main
    }

    pub fn publish_grant(&self) -> Option<&PublishGrant> {
        self.publish.as_ref()
    }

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
    /// Execute a projected writer order with an independent publication receipt
    /// authority for `FORGE_JOB_ACTION=publish`. The authority (never the order
    /// payload) supplies the verified `CheckoutReceipt` checked before push.
    pub fn run_with_publish_authority(
        &self,
        order: WorkspaceJobOrder,
        authority: &impl IoClient<
            Request = PublishAuthorityQuery,
            Response = Option<VerifiedPublishReceipt>,
            Error = String,
        >,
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
        let verified_publish = if self.action == "publish" {
            let grant = order
                .publish
                .as_ref()
                .ok_or_else(|| "missing verified publish receipt grant".to_owned())?;
            let verified = authority
                .execute(PublishAuthorityQuery {
                    scope: assigned.scope.clone(),
                    lease: order.lease,
                    receipt_id: grant.receipt_id,
                    main_revision: order.main.clone(),
                })?
                .ok_or_else(|| "publish receipt not found in verification authority".to_owned())?;
            verified.validate_for(assigned, &order.main, order.lease, grant)?;
            Some(verified)
        } else {
            None
        };
        let fence = WriterFence::acquire(self.evidence)?;
        let identity = order.identity();
        fence.admit(assigned, &identity)?;
        let attempt = if let Some(verified) = &verified_publish {
            verified.receipt.attempt.clone()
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
                let verified = verified_publish
                    .as_ref()
                    .ok_or_else(|| "missing authority-verified publish receipt".to_owned())?;
                let gate = AuthorityReceiptGate { verified };
                checkout
                    .publish_verified_ref(&verified.receipt, &verified.target_ref, &gate)
                    .map(|()| WriterMessage::Published {
                        ref_name: verified.target_ref.clone(),
                        before_oid: verified.receipt.fetched_feature.clone(),
                        after_oid: verified.receipt.candidate.clone(),
                        tree_sha: verified.receipt.candidate_tree.clone(),
                        verification_digest: verified.verification_digest.clone(),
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
        self.run_with_publish_authority(order, &MissingPublishAuthority)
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
