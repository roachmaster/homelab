//! Agent consumer subscribing to `forge.defects.*.<agent>` and
//! `forge.defects.*.unclaimed`, turning claimed defects into repair tasks on
//! the claiming agent's own feature branch.

use super::codec::valid_project_alias;
use super::{
    dispatch_dlq, dlq_bridge, is_valid_agent, ClaimedDefect, DefectNotification,
    DefectSubjectTarget, DefectTier, DlqClaimRequest, DlqContext, DlqDestination, DlqError,
    DlqRequest, DlqResponse, DlqSettleOutcome, DlqSettleReceipt, DlqSettleRequest, DlqStorePort,
    CODING_WORKER_PRINCIPAL, MAX_LEASE_TTL_SECS,
};
use crate::branch_guardian::VerificationOrder;
use forge_core::io_client::IoClient;
use uuid::Uuid;

/// A claimed defect turned into an executable repair task scoped strictly to
/// the claiming agent's own `refs/heads/feature/<agent>` branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefectRepairTask {
    pub defect_id: Uuid,
    pub lease_token: Uuid,
    pub lease_expires_at_unix_ms: i64,
    pub project_alias: String,
    pub target_branch: String,
    pub source_branch: String,
    pub author_agent: String,
    pub assigned_agent: String,
    pub failed_tier: DefectTier,
    pub required_order: VerificationOrder,
    pub culprit_oid: String,
    pub healthy_anchor_oid: String,
    pub healthy_tree_sha: String,
    pub repro_target: String,
    pub failure_summary: String,
    pub failure_artifact_sha256: String,
    pub repair_attempts: u16,
    pub max_attempts: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefectAck {
    pub defect_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefectConsumeOutcome {
    Claimed {
        task: DefectRepairTask,
        acknowledgment: Result<(), DlqError>,
    },
    Skipped {
        acknowledgment: Result<(), DlqError>,
    },
}

/// Agent consumer subscribing to `forge.defects.*.<agent>` and
/// `forge.defects.*.unclaimed`. Claims defects exclusively through the shared
/// `dlq_bridge()` as `forge_coding_worker` and turns each claimed defect into
/// a repair task on the agent's own feature branch.
pub struct DefectConsumer<'a, A> {
    agent: String,
    project_alias: Option<String>,
    lease_ttl_secs: u32,
    store: &'a DlqStorePort<'a>,
    ack: A,
}

impl<'a, A> DefectConsumer<'a, A>
where
    A: IoClient<Request = DefectAck, Response = (), Error = DlqError>,
{
    pub fn new(
        agent: impl Into<String>,
        project_alias: Option<String>,
        lease_ttl_secs: u32,
        store: &'a DlqStorePort<'a>,
        ack: A,
    ) -> Result<Self, DlqError> {
        let agent = agent.into();
        if !is_valid_agent(&agent) {
            return Err(DlqError::Invalid("invalid defect consumer agent".into()));
        }
        if let Some(project) = &project_alias {
            if !valid_project_alias(project) {
                return Err(DlqError::Invalid("invalid project_alias".into()));
            }
        }
        if lease_ttl_secs == 0 || lease_ttl_secs > MAX_LEASE_TTL_SECS {
            return Err(DlqError::Invalid("invalid lease_ttl_secs".into()));
        }
        Ok(Self {
            agent,
            project_alias,
            lease_ttl_secs,
            store,
            ack,
        })
    }

    /// Canonical `FORGE_DEFECTS` subjects subscribed by this agent (own branch
    /// defects plus the shared unclaimed pool across `main` and `rc`).
    pub fn subscribed_subjects(&self) -> [String; 4] {
        [
            format!("forge.defects.main.{}", self.agent),
            format!("forge.defects.rc.{}", self.agent),
            "forge.defects.main.unclaimed".to_owned(),
            "forge.defects.rc.unclaimed".to_owned(),
        ]
    }

    pub fn consume(&self, subject: &str, payload: &[u8]) -> Result<DefectConsumeOutcome, DlqError> {
        let notification = DefectNotification::parse(subject, payload)?;
        match &notification.target {
            DefectSubjectTarget::Agent(target) if target != &self.agent => {
                return Err(DlqError::Denied(format!(
                    "agent {} cannot consume defect targeted at {target}",
                    self.agent
                )));
            }
            DefectSubjectTarget::Agent(_) | DefectSubjectTarget::Unclaimed => {}
        }
        let bridge = dlq_bridge().map_err(|_| DlqError::Contract("duplicate dlq route".into()))?;
        let context = DlqContext {
            principal: CODING_WORKER_PRINCIPAL,
            store: self.store,
        };
        let response = dispatch_dlq(
            &bridge,
            DlqDestination::Claim,
            &notification.defect_id.to_string(),
            DlqRequest::Claim(DlqClaimRequest {
                agent: self.agent.clone(),
                project_alias: self.project_alias.clone(),
                defect_id: Some(notification.defect_id),
                lease_ttl_secs: self.lease_ttl_secs,
            }),
            &context,
        )?;
        match response {
            DlqResponse::Claimed(Some(claimed)) => {
                if claimed.defect_id != notification.defect_id
                    || claimed.assigned_agent != self.agent
                {
                    return Err(DlqError::Contract(
                        "claimed defect identity does not match request".into(),
                    ));
                }
                let task = claimed.into_repair_task();
                let acknowledgment = self.ack.execute(DefectAck {
                    defect_id: task.defect_id,
                });
                Ok(DefectConsumeOutcome::Claimed {
                    task,
                    acknowledgment,
                })
            }
            DlqResponse::Claimed(None) => {
                let acknowledgment = self.ack.execute(DefectAck {
                    defect_id: notification.defect_id,
                });
                Ok(DefectConsumeOutcome::Skipped { acknowledgment })
            }
            DlqResponse::Settled(_) => Err(DlqError::Contract(
                "unexpected settle response for defect.dlq.claim".into(),
            )),
        }
    }

    pub fn claim_next(&self) -> Result<Option<DefectRepairTask>, DlqError> {
        let bridge = dlq_bridge().map_err(|_| DlqError::Contract("duplicate dlq route".into()))?;
        let context = DlqContext {
            principal: CODING_WORKER_PRINCIPAL,
            store: self.store,
        };
        let response = dispatch_dlq(
            &bridge,
            DlqDestination::Claim,
            &Uuid::new_v4().to_string(),
            DlqRequest::Claim(DlqClaimRequest {
                agent: self.agent.clone(),
                project_alias: self.project_alias.clone(),
                defect_id: None,
                lease_ttl_secs: self.lease_ttl_secs,
            }),
            &context,
        )?;
        match response {
            DlqResponse::Claimed(opt) => Ok(opt.map(ClaimedDefect::into_repair_task)),
            DlqResponse::Settled(_) => Err(DlqError::Contract(
                "unexpected settle response for defect.dlq.claim".into(),
            )),
        }
    }

    pub fn settle_repair(
        &self,
        defect_id: Uuid,
        lease_token: Uuid,
        repair_commit_oid: impl Into<String>,
        repair_tree_sha: impl Into<String>,
        summary: Option<String>,
    ) -> Result<DlqSettleReceipt, DlqError> {
        self.settle(
            defect_id,
            lease_token,
            DlqSettleOutcome::RepairSubmitted {
                repair_commit_oid: repair_commit_oid.into(),
                repair_tree_sha: repair_tree_sha.into(),
                summary,
            },
        )
    }

    pub fn settle_budget_spent(
        &self,
        defect_id: Uuid,
        lease_token: Uuid,
        attempt_tree_sha: Option<String>,
        summary: impl Into<String>,
    ) -> Result<DlqSettleReceipt, DlqError> {
        self.settle(
            defect_id,
            lease_token,
            DlqSettleOutcome::EscalateBudgetSpent {
                attempt_tree_sha,
                summary: summary.into(),
            },
        )
    }

    pub fn settle_attempt_failed(
        &self,
        defect_id: Uuid,
        lease_token: Uuid,
        attempt_tree_sha: Option<String>,
        summary: impl Into<String>,
    ) -> Result<DlqSettleReceipt, DlqError> {
        self.settle(
            defect_id,
            lease_token,
            DlqSettleOutcome::AttemptFailed {
                attempt_tree_sha,
                summary: summary.into(),
            },
        )
    }

    fn settle(
        &self,
        defect_id: Uuid,
        lease_token: Uuid,
        outcome: DlqSettleOutcome,
    ) -> Result<DlqSettleReceipt, DlqError> {
        let bridge = dlq_bridge().map_err(|_| DlqError::Contract("duplicate dlq route".into()))?;
        let context = DlqContext {
            principal: CODING_WORKER_PRINCIPAL,
            store: self.store,
        };
        let response = dispatch_dlq(
            &bridge,
            DlqDestination::Settle,
            &defect_id.to_string(),
            DlqRequest::Settle(DlqSettleRequest {
                defect_id,
                lease_token,
                agent: self.agent.clone(),
                outcome,
            }),
            &context,
        )?;
        match response {
            DlqResponse::Settled(receipt) => Ok(receipt),
            DlqResponse::Claimed(_) => Err(DlqError::Contract(
                "unexpected claim response for defect.dlq.settle".into(),
            )),
        }
    }
}
