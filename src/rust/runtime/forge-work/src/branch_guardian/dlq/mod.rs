//! Defect Dead-Letter Queue (`FORGE_DEFECTS`) front-door routes, agent
//! consumers, and typed ledger contracts over migration `0087`'s
//! `forge_kernel.branch_defects` table.
//!
//! Front-door destinations (`Forge-Contract-Version: 1`, authorized principal
//! `forge_coding_worker`):
//! - `defect.dlq.claim`  — lease the next `open` or `unclaimed_pool` defect
//!   for the calling agent (plus reclaimable expired leases).
//! - `defect.dlq.settle` — record a repair commit on `refs/heads/feature/<agent>`
//!   (moving the row to `verifying_high_order`) or escalate a spent repair
//!   budget to `unclaimed_pool` with a `FORGE_DEFECTS` wakeup on
//!   `forge.defects.<tier>.unclaimed`.

mod codec;
mod consumer;
mod memory;

pub use codec::{
    build_defect_notification, decode_request, encode_response, failed, DefectNotification,
    DefectSubjectTarget,
};
pub use consumer::{DefectAck, DefectConsumeOutcome, DefectConsumer, DefectRepairTask};
pub use memory::{DefectRecord, MemoryDlqStore};

use super::{Notification, VerificationOrder};
use codec::{valid_hex, valid_project_alias};
use forge_core::bridge::{Bridge, DispatchError, DuplicateRoute, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Envelope, Header, Payload, RouteKey};
use forge_core::io_client::IoClient;
use std::fmt;
pub use uuid::Uuid;

pub const CODING_WORKER_PRINCIPAL: &str = "forge_coding_worker";
pub const DEFECT_DLQ_CLAIM_DESTINATION: &str = "defect.dlq.claim";
pub const DEFECT_DLQ_SETTLE_DESTINATION: &str = "defect.dlq.settle";
pub const MAX_DLQ_REQUEST_BYTES: usize = 16 * 1024;
pub const DEFAULT_LEASE_TTL_SECS: u32 = 600;
pub const MAX_LEASE_TTL_SECS: u32 = 3600;
pub const VALID_AGENTS: [&str; 4] = ["agy", "codex", "grok", "muse"];

pub fn is_valid_agent(agent: &str) -> bool {
    VALID_AGENTS.contains(&agent)
}

pub fn feature_branch_for_agent(agent: &str) -> Result<String, DlqError> {
    if !is_valid_agent(agent) {
        return Err(DlqError::Invalid("unsupported defect agent".into()));
    }
    Ok(format!("refs/heads/feature/{agent}"))
}

pub fn handles(destination: &str) -> bool {
    matches!(
        destination,
        DEFECT_DLQ_CLAIM_DESTINATION | DEFECT_DLQ_SETTLE_DESTINATION
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DlqDestination {
    Claim,
    Settle,
}

impl DlqDestination {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claim => DEFECT_DLQ_CLAIM_DESTINATION,
            Self::Settle => DEFECT_DLQ_SETTLE_DESTINATION,
        }
    }

    pub fn route(self) -> RouteKey {
        RouteKey::new(self.as_str(), 1).expect("static defect dlq destination")
    }

    pub fn parse(destination: &str) -> Option<Self> {
        match destination {
            DEFECT_DLQ_CLAIM_DESTINATION => Some(Self::Claim),
            DEFECT_DLQ_SETTLE_DESTINATION => Some(Self::Settle),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefectTier {
    Main,
    Rc,
}

impl DefectTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Rc => "rc",
        }
    }

    pub fn required_order(self) -> VerificationOrder {
        match self {
            Self::Main => VerificationOrder::MainEmbeddedE2e,
            Self::Rc => VerificationOrder::RcExternalBrowserE2e,
        }
    }

    pub fn required_order_i16(self) -> i16 {
        match self {
            Self::Main => 2,
            Self::Rc => 3,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "main" => Some(Self::Main),
            "rc" => Some(Self::Rc),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefectStatus {
    Open,
    Claimed,
    VerifyingHighOrder,
    UnclaimedPool,
    Resolved,
    Escalated,
}

impl DefectStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Claimed => "claimed",
            Self::VerifyingHighOrder => "verifying_high_order",
            Self::UnclaimedPool => "unclaimed_pool",
            Self::Resolved => "resolved",
            Self::Escalated => "escalated",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "open" => Some(Self::Open),
            "claimed" => Some(Self::Claimed),
            "verifying_high_order" => Some(Self::VerifyingHighOrder),
            "unclaimed_pool" => Some(Self::UnclaimedPool),
            "resolved" => Some(Self::Resolved),
            "escalated" => Some(Self::Escalated),
            _ => None,
        }
    }

    pub fn is_quarantine_open(self) -> bool {
        matches!(
            self,
            Self::Open | Self::Claimed | Self::VerifyingHighOrder | Self::UnclaimedPool
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DlqClaimRequest {
    pub agent: String,
    pub project_alias: Option<String>,
    pub defect_id: Option<Uuid>,
    pub lease_ttl_secs: u32,
}

impl DlqClaimRequest {
    pub fn validate(&self) -> Result<(), DlqError> {
        if !is_valid_agent(&self.agent) {
            return Err(DlqError::Invalid("invalid calling agent".into()));
        }
        if let Some(project) = &self.project_alias {
            if !valid_project_alias(project) {
                return Err(DlqError::Invalid("invalid project_alias".into()));
            }
        }
        if self.defect_id.is_some_and(|id| id.is_nil()) {
            return Err(DlqError::Invalid("defect_id must not be nil".into()));
        }
        if self.lease_ttl_secs == 0 || self.lease_ttl_secs > MAX_LEASE_TTL_SECS {
            return Err(DlqError::Invalid(format!(
                "lease_ttl_secs must be within 1..={MAX_LEASE_TTL_SECS}"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DlqSettleOutcome {
    /// Record a repair commit pushed to `refs/heads/feature/<agent>`, moving
    /// the defect to `verifying_high_order` (or `unclaimed_pool` if the tree
    /// repeated twice with zero progress).
    RepairSubmitted {
        repair_commit_oid: String,
        repair_tree_sha: String,
        summary: Option<String>,
    },
    /// Record a failed local repair attempt; escalates to `unclaimed_pool`
    /// once `repair_attempts >= max_attempts` or `no_progress_streak >= 2`.
    AttemptFailed {
        attempt_tree_sha: Option<String>,
        summary: String,
    },
    /// Explicitly escalate a spent repair budget to `unclaimed_pool` and emit
    /// `forge.defects.<tier>.unclaimed`.
    EscalateBudgetSpent {
        attempt_tree_sha: Option<String>,
        summary: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DlqSettleRequest {
    pub defect_id: Uuid,
    pub lease_token: Uuid,
    pub agent: String,
    pub outcome: DlqSettleOutcome,
}

impl DlqSettleRequest {
    pub fn validate(&self) -> Result<(), DlqError> {
        if self.defect_id.is_nil() || self.lease_token.is_nil() {
            return Err(DlqError::Invalid(
                "defect_id and lease_token must be non-nil UUIDs".into(),
            ));
        }
        if !is_valid_agent(&self.agent) {
            return Err(DlqError::Invalid("invalid calling agent".into()));
        }
        match &self.outcome {
            DlqSettleOutcome::RepairSubmitted {
                repair_commit_oid,
                repair_tree_sha,
                summary,
            } => {
                if !valid_hex(repair_commit_oid, 40) || !valid_hex(repair_tree_sha, 40) {
                    return Err(DlqError::Invalid(
                        "repair_commit_oid and repair_tree_sha must be 40-char lowercase hex"
                            .into(),
                    ));
                }
                if summary
                    .as_deref()
                    .is_some_and(|s| s.is_empty() || s.len() > 4096)
                {
                    return Err(DlqError::Invalid("summary must be 1..=4096 bytes".into()));
                }
            }
            DlqSettleOutcome::AttemptFailed {
                attempt_tree_sha,
                summary,
            }
            | DlqSettleOutcome::EscalateBudgetSpent {
                attempt_tree_sha,
                summary,
            } => {
                if attempt_tree_sha
                    .as_deref()
                    .is_some_and(|sha| !valid_hex(sha, 40))
                {
                    return Err(DlqError::Invalid(
                        "attempt_tree_sha must be 40-char lowercase hex".into(),
                    ));
                }
                if summary.is_empty() || summary.len() > 4096 {
                    return Err(DlqError::Invalid("summary must be 1..=4096 bytes".into()));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DlqRequest {
    Claim(DlqClaimRequest),
    Settle(DlqSettleRequest),
}

impl Payload for DlqRequest {
    type Kind = DlqDestination;

    fn kind(&self) -> Self::Kind {
        match self {
            Self::Claim(_) => DlqDestination::Claim,
            Self::Settle(_) => DlqDestination::Settle,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimedDefect {
    pub defect_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub guardian_turn_id: Uuid,
    pub failed_tier: DefectTier,
    pub required_order: VerificationOrder,
    pub healthy_anchor_oid: String,
    pub healthy_tree_sha: String,
    pub culprit_oid: String,
    pub author_agent: String,
    pub source_branch: String,
    pub repro_target: String,
    pub failure_summary: String,
    pub failure_artifact_sha256: String,
    pub assigned_agent: String,
    pub lease_token: Uuid,
    pub lease_expires_at_unix_ms: i64,
    pub repair_attempts: u16,
    pub max_attempts: u16,
    pub no_progress_streak: u16,
    pub last_attempt_tree_sha: Option<String>,
}

impl ClaimedDefect {
    /// The feature branch on which the claiming agent must commit and push its
    /// repair (`refs/heads/feature/<assigned_agent>`).
    pub fn repair_branch(&self) -> String {
        format!("refs/heads/feature/{}", self.assigned_agent)
    }

    pub fn into_repair_task(self) -> DefectRepairTask {
        let target_branch = self.repair_branch();
        DefectRepairTask {
            defect_id: self.defect_id,
            lease_token: self.lease_token,
            project_alias: self.project_alias,
            target_branch,
            source_branch: self.source_branch,
            author_agent: self.author_agent,
            assigned_agent: self.assigned_agent,
            failed_tier: self.failed_tier,
            required_order: self.required_order,
            culprit_oid: self.culprit_oid,
            healthy_anchor_oid: self.healthy_anchor_oid,
            healthy_tree_sha: self.healthy_tree_sha,
            repro_target: self.repro_target,
            failure_summary: self.failure_summary,
            failure_artifact_sha256: self.failure_artifact_sha256,
            repair_attempts: self.repair_attempts,
            max_attempts: self.max_attempts,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DlqSettleReceipt {
    pub defect_id: Uuid,
    pub status: DefectStatus,
    pub assigned_agent: Option<String>,
    pub repair_attempts: u16,
    pub max_attempts: u16,
    pub no_progress_streak: u16,
    pub last_attempt_tree_sha: Option<String>,
    pub repair_commit_oid: Option<String>,
    pub notification: Option<Notification>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DlqResponse {
    Claimed(Option<ClaimedDefect>),
    Settled(DlqSettleReceipt),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DlqError {
    Invalid(String),
    Denied(String),
    NotFound(String),
    LeaseExpired(String),
    LeaseMismatch(String),
    Store(String),
    Contract(String),
}

impl DlqError {
    pub fn status_code(&self) -> u16 {
        match self {
            Self::Invalid(_) => 400,
            Self::Denied(_) => 403,
            Self::NotFound(_) => 404,
            Self::LeaseExpired(_) | Self::LeaseMismatch(_) => 409,
            Self::Store(_) | Self::Contract(_) => 503,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid_request",
            Self::Denied(_) => "denied",
            Self::NotFound(_) => "not_found",
            Self::LeaseExpired(_) => "lease_expired",
            Self::LeaseMismatch(_) => "lease_mismatch",
            Self::Store(_) => "unavailable",
            Self::Contract(_) => "contract_error",
        }
    }
}

impl fmt::Display for DlqError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(msg)
            | Self::Denied(msg)
            | Self::NotFound(msg)
            | Self::LeaseExpired(msg)
            | Self::LeaseMismatch(msg)
            | Self::Store(msg)
            | Self::Contract(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for DlqError {}

pub type DlqStorePort<'a> =
    dyn IoClient<Request = DlqRequest, Response = DlqResponse, Error = DlqError> + 'a;

/// Composition-supplied principal and store binding for `defect.dlq.*@1`.
pub struct DlqContext<'a> {
    pub principal: &'a str,
    pub store: &'a DlqStorePort<'a>,
}

pub struct DlqAdmission;

impl AdmissionPolicy<DlqContext<'_>> for DlqAdmission {
    fn admit(&self, _: &Header, context: &DlqContext<'_>) -> Result<(), AdmissionDenied> {
        if context.principal == CODING_WORKER_PRINCIPAL {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

pub type DlqBridge<'a> =
    Bridge<'a, DlqRequest, DlqContext<'a>, DlqResponse, DlqError, DlqAdmission>;

pub fn dlq_bridge<'a>() -> Result<DlqBridge<'a>, DuplicateRoute> {
    let mut registry = RegistryBuilder::new();
    for destination in [DlqDestination::Claim, DlqDestination::Settle] {
        registry.register(
            destination.route(),
            destination,
            |request: DlqRequest, context: &DlqContext<'_>| {
                match &request {
                    DlqRequest::Claim(claim) => claim.validate()?,
                    DlqRequest::Settle(settle) => settle.validate()?,
                }
                context.store.execute(request)
            },
        )?;
    }
    Ok(Bridge::new(registry.freeze(), DlqAdmission))
}

pub fn dispatch_dlq<'a>(
    bridge: &DlqBridge<'a>,
    destination: DlqDestination,
    correlation_id: &str,
    request: DlqRequest,
    context: &DlqContext<'a>,
) -> Result<DlqResponse, DlqError> {
    let header = Header::new(destination.route(), correlation_id)
        .map_err(|_| DlqError::Invalid("invalid dispatch header".into()))?;
    bridge
        .dispatch(Envelope::new(header, request), context)
        .map(|reply| reply.payload)
        .map_err(|err| match err {
            DispatchError::Admission(_) => {
                DlqError::Denied("principal is not authorized for defect.dlq.*".into())
            }
            DispatchError::UnknownRoute(_) => {
                DlqError::Invalid("unknown defect.dlq destination".into())
            }
            DispatchError::PayloadMismatch(_) => {
                DlqError::Invalid("defect.dlq payload does not match Forge-Destination".into())
            }
            DispatchError::Handler(error) => error,
        })
}

/// Pure deterministic state transition for `defect.dlq.settle`, shared between
/// `MemoryDlqStore` and `PgDefectDlqStore`.
pub fn compute_settle_transition(
    existing: &DefectRecord,
    outcome: &DlqSettleOutcome,
) -> Result<DlqSettleReceipt, DlqError> {
    match outcome {
        DlqSettleOutcome::RepairSubmitted {
            repair_commit_oid,
            repair_tree_sha,
            ..
        } => {
            let same_tree =
                existing.last_attempt_tree_sha.as_deref() == Some(repair_tree_sha.as_str());
            let next_no_progress = if same_tree {
                existing.no_progress_streak.saturating_add(1).min(2)
            } else {
                0
            };
            if same_tree && next_no_progress >= 2 {
                let next_attempts = existing.repair_attempts.saturating_add(1);
                let notice = build_defect_notification(
                    existing.defect_id,
                    existing.failed_tier,
                    "unclaimed",
                    &existing.culprit_oid,
                    &existing.healthy_anchor_oid,
                    &existing.source_branch,
                    &existing.repro_target,
                    &existing.failure_artifact_sha256,
                    existing.max_attempts.saturating_sub(next_attempts),
                )?;
                Ok(DlqSettleReceipt {
                    defect_id: existing.defect_id,
                    status: DefectStatus::UnclaimedPool,
                    assigned_agent: None,
                    repair_attempts: next_attempts,
                    max_attempts: existing.max_attempts,
                    no_progress_streak: 2,
                    last_attempt_tree_sha: Some(repair_tree_sha.clone()),
                    repair_commit_oid: Some(repair_commit_oid.clone()),
                    notification: Some(notice),
                })
            } else {
                Ok(DlqSettleReceipt {
                    defect_id: existing.defect_id,
                    status: DefectStatus::VerifyingHighOrder,
                    assigned_agent: existing.assigned_agent.clone(),
                    repair_attempts: existing.repair_attempts,
                    max_attempts: existing.max_attempts,
                    no_progress_streak: next_no_progress,
                    last_attempt_tree_sha: Some(repair_tree_sha.clone()),
                    repair_commit_oid: Some(repair_commit_oid.clone()),
                    notification: None,
                })
            }
        }
        DlqSettleOutcome::AttemptFailed {
            attempt_tree_sha, ..
        } => {
            let next_attempts = existing.repair_attempts.saturating_add(1);
            let same_tree = attempt_tree_sha.is_some()
                && attempt_tree_sha.as_deref() == existing.last_attempt_tree_sha.as_deref();
            let next_no_progress = if same_tree {
                existing.no_progress_streak.saturating_add(1).min(2)
            } else {
                0
            };
            let next_tree = attempt_tree_sha
                .clone()
                .or_else(|| existing.last_attempt_tree_sha.clone());
            let exhausted = next_attempts >= existing.max_attempts || next_no_progress >= 2;
            let (status, target, remaining) = if exhausted {
                (
                    DefectStatus::UnclaimedPool,
                    "unclaimed",
                    existing.max_attempts.saturating_sub(next_attempts),
                )
            } else {
                (
                    DefectStatus::Open,
                    existing.author_agent.as_str(),
                    existing.max_attempts.saturating_sub(next_attempts),
                )
            };
            let notice = build_defect_notification(
                existing.defect_id,
                existing.failed_tier,
                target,
                &existing.culprit_oid,
                &existing.healthy_anchor_oid,
                &existing.source_branch,
                &existing.repro_target,
                &existing.failure_artifact_sha256,
                remaining,
            )?;
            Ok(DlqSettleReceipt {
                defect_id: existing.defect_id,
                status,
                assigned_agent: None,
                repair_attempts: next_attempts,
                max_attempts: existing.max_attempts,
                no_progress_streak: next_no_progress,
                last_attempt_tree_sha: next_tree,
                repair_commit_oid: None,
                notification: Some(notice),
            })
        }
        DlqSettleOutcome::EscalateBudgetSpent {
            attempt_tree_sha, ..
        } => {
            let next_attempts = existing
                .repair_attempts
                .saturating_add(1)
                .max(existing.max_attempts);
            let next_tree = attempt_tree_sha
                .clone()
                .or_else(|| existing.last_attempt_tree_sha.clone());
            let notice = build_defect_notification(
                existing.defect_id,
                existing.failed_tier,
                "unclaimed",
                &existing.culprit_oid,
                &existing.healthy_anchor_oid,
                &existing.source_branch,
                &existing.repro_target,
                &existing.failure_artifact_sha256,
                0,
            )?;
            Ok(DlqSettleReceipt {
                defect_id: existing.defect_id,
                status: DefectStatus::UnclaimedPool,
                assigned_agent: None,
                repair_attempts: next_attempts,
                max_attempts: existing.max_attempts,
                no_progress_streak: existing.no_progress_streak,
                last_attempt_tree_sha: next_tree,
                repair_commit_oid: None,
                notification: Some(notice),
            })
        }
    }
}
