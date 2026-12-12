//! JSON wire codec and `FORGE_DEFECTS` notification codec for `defect.dlq.*@1`.

use super::{
    is_valid_agent, DefectTier, DlqClaimRequest, DlqDestination, DlqError, DlqRequest, DlqResponse,
    DlqSettleOutcome, DlqSettleRequest, DEFAULT_LEASE_TTL_SECS,
};
use crate::branch_guardian::Notification;
use serde_json::{json, Value};
use uuid::Uuid;

/// Decode a JSON HTTP body for `defect.dlq.claim@1` or `defect.dlq.settle@1`.
pub fn decode_request(destination: DlqDestination, body: &Value) -> Result<DlqRequest, DlqError> {
    let obj = body
        .as_object()
        .ok_or_else(|| DlqError::Invalid("request body must be a JSON object".into()))?;
    match destination {
        DlqDestination::Claim => {
            let agent = obj
                .get("agent")
                .and_then(Value::as_str)
                .ok_or_else(|| DlqError::Invalid("missing agent".into()))?
                .to_owned();
            let project_alias = match obj.get("project_alias") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                _ => return Err(DlqError::Invalid("invalid project_alias".into())),
            };
            let defect_id = match obj.get("defect_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(
                    Uuid::parse_str(s)
                        .map_err(|_| DlqError::Invalid("invalid defect_id UUID".into()))?,
                ),
                _ => return Err(DlqError::Invalid("invalid defect_id".into())),
            };
            let lease_ttl_secs = match obj.get("lease_ttl_secs") {
                None | Some(Value::Null) => DEFAULT_LEASE_TTL_SECS,
                Some(v) => v
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| DlqError::Invalid("invalid lease_ttl_secs".into()))?,
            };
            let req = DlqClaimRequest {
                agent,
                project_alias,
                defect_id,
                lease_ttl_secs,
            };
            req.validate()?;
            Ok(DlqRequest::Claim(req))
        }
        DlqDestination::Settle => {
            let defect_id = obj
                .get("defect_id")
                .and_then(Value::as_str)
                .ok_or_else(|| DlqError::Invalid("missing defect_id".into()))
                .and_then(|s| {
                    Uuid::parse_str(s)
                        .map_err(|_| DlqError::Invalid("invalid defect_id UUID".into()))
                })?;
            let lease_token = obj
                .get("lease_token")
                .and_then(Value::as_str)
                .ok_or_else(|| DlqError::Invalid("missing lease_token".into()))
                .and_then(|s| {
                    Uuid::parse_str(s)
                        .map_err(|_| DlqError::Invalid("invalid lease_token UUID".into()))
                })?;
            let agent = obj
                .get("agent")
                .and_then(Value::as_str)
                .ok_or_else(|| DlqError::Invalid("missing agent".into()))?
                .to_owned();
            let action = obj
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| DlqError::Invalid("missing action".into()))?;
            let outcome = match action {
                "repair_submitted" => {
                    let repair_commit_oid = obj
                        .get("repair_commit_oid")
                        .and_then(Value::as_str)
                        .ok_or_else(|| DlqError::Invalid("missing repair_commit_oid".into()))?
                        .to_owned();
                    let repair_tree_sha = obj
                        .get("repair_tree_sha")
                        .and_then(Value::as_str)
                        .ok_or_else(|| DlqError::Invalid("missing repair_tree_sha".into()))?
                        .to_owned();
                    let summary = match obj.get("summary") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => return Err(DlqError::Invalid("invalid summary".into())),
                    };
                    DlqSettleOutcome::RepairSubmitted {
                        repair_commit_oid,
                        repair_tree_sha,
                        summary,
                    }
                }
                "attempt_failed" => {
                    let attempt_tree_sha = match obj.get("attempt_tree_sha") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => return Err(DlqError::Invalid("invalid attempt_tree_sha".into())),
                    };
                    let summary = obj
                        .get("summary")
                        .and_then(Value::as_str)
                        .ok_or_else(|| DlqError::Invalid("missing summary".into()))?
                        .to_owned();
                    DlqSettleOutcome::AttemptFailed {
                        attempt_tree_sha,
                        summary,
                    }
                }
                "escalate_budget_spent" => {
                    let attempt_tree_sha = match obj.get("attempt_tree_sha") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => return Err(DlqError::Invalid("invalid attempt_tree_sha".into())),
                    };
                    let summary = obj
                        .get("summary")
                        .and_then(Value::as_str)
                        .ok_or_else(|| DlqError::Invalid("missing summary".into()))?
                        .to_owned();
                    DlqSettleOutcome::EscalateBudgetSpent {
                        attempt_tree_sha,
                        summary,
                    }
                }
                _ => return Err(DlqError::Invalid("unsupported settle action".into())),
            };
            let req = DlqSettleRequest {
                defect_id,
                lease_token,
                agent,
                outcome,
            };
            req.validate()?;
            Ok(DlqRequest::Settle(req))
        }
    }
}

pub fn encode_response(correlation_id: &str, response: &DlqResponse) -> (u16, Value) {
    match response {
        DlqResponse::Claimed(None) => (
            200,
            json!({
                "protocol_version": 1,
                "request_id": correlation_id,
                "kind": "defect_dlq_claim_result",
                "defect": Value::Null,
            }),
        ),
        DlqResponse::Claimed(Some(defect)) => (
            200,
            json!({
                "protocol_version": 1,
                "request_id": correlation_id,
                "kind": "defect_dlq_claim_result",
                "defect": {
                    "defect_id": defect.defect_id.to_string(),
                    "owner_id": defect.owner_id,
                    "project_alias": defect.project_alias,
                    "guardian_turn_id": defect.guardian_turn_id.to_string(),
                    "failed_tier": defect.failed_tier.as_str(),
                    "required_order": defect.required_order.rank(),
                    "healthy_anchor_oid": defect.healthy_anchor_oid,
                    "healthy_tree_sha": defect.healthy_tree_sha,
                    "culprit_oid": defect.culprit_oid,
                    "author_agent": defect.author_agent,
                    "source_branch": defect.source_branch,
                    "repair_branch": defect.repair_branch(),
                    "repro_target": defect.repro_target,
                    "failure_summary": defect.failure_summary,
                    "failure_artifact_sha256": defect.failure_artifact_sha256,
                    "assigned_agent": defect.assigned_agent,
                    "lease_token": defect.lease_token.to_string(),
                    "lease_expires_at_unix_ms": defect.lease_expires_at_unix_ms,
                    "repair_attempts": defect.repair_attempts,
                    "max_attempts": defect.max_attempts,
                    "no_progress_streak": defect.no_progress_streak,
                    "last_attempt_tree_sha": defect.last_attempt_tree_sha,
                },
            }),
        ),
        DlqResponse::Settled(receipt) => (
            200,
            json!({
                "protocol_version": 1,
                "request_id": correlation_id,
                "kind": "defect_dlq_settle_result",
                "defect_id": receipt.defect_id.to_string(),
                "status": receipt.status.as_str(),
                "assigned_agent": receipt.assigned_agent,
                "repair_attempts": receipt.repair_attempts,
                "max_attempts": receipt.max_attempts,
                "no_progress_streak": receipt.no_progress_streak,
                "last_attempt_tree_sha": receipt.last_attempt_tree_sha,
                "repair_commit_oid": receipt.repair_commit_oid,
                "reemitted_subject": receipt.notification.as_ref().map(|n| n.subject.as_str()),
            }),
        ),
    }
}

pub fn failed(correlation_id: Option<&str>, error: &DlqError) -> (u16, Value) {
    (
        error.status_code(),
        json!({
            "protocol_version": 1,
            "request_id": correlation_id,
            "error": error.code(),
            "detail": error.to_string(),
        }),
    )
}

/// Build the canonical `FORGE_DEFECTS` outbox notification for a defect row.
#[allow(clippy::too_many_arguments)]
pub fn build_defect_notification(
    defect_id: Uuid,
    failed_tier: DefectTier,
    target_agent_or_unclaimed: &str,
    culprit_oid: &str,
    healthy_anchor_oid: &str,
    source_branch: &str,
    repro_target: &str,
    failure_artifact_sha256: &str,
    attempt_remaining: u16,
) -> Result<Notification, DlqError> {
    if target_agent_or_unclaimed != "unclaimed" && !is_valid_agent(target_agent_or_unclaimed) {
        return Err(DlqError::Invalid(
            "invalid defect notification target".into(),
        ));
    }
    let payload = serde_json::to_vec(&json!({
        "defect_id": defect_id.to_string(),
        "culprit_oid": culprit_oid,
        "healthy_anchor_oid": healthy_anchor_oid,
        "source_branch": source_branch,
        "repro_target": repro_target,
        "failure_artifact_sha256": failure_artifact_sha256,
        "attempt_remaining": attempt_remaining,
    }))
    .map_err(|_| DlqError::Contract("failed to encode defect notification".into()))?;
    Ok(Notification {
        stream: "FORGE_DEFECTS",
        subject: format!(
            "forge.defects.{}.{target_agent_or_unclaimed}",
            failed_tier.as_str()
        ),
        payload,
    })
}

/// Decoded `FORGE_DEFECTS` message consumed by an agent worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefectNotification {
    pub defect_id: Uuid,
    pub failed_tier: DefectTier,
    pub target: DefectSubjectTarget,
    pub culprit_oid: String,
    pub healthy_anchor_oid: String,
    pub source_branch: String,
    pub repro_target: String,
    pub failure_artifact_sha256: String,
    pub attempt_remaining: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefectSubjectTarget {
    Agent(String),
    Unclaimed,
}

impl DefectNotification {
    pub fn parse(subject: &str, payload: &[u8]) -> Result<Self, DlqError> {
        let rest = subject
            .strip_prefix("forge.defects.")
            .ok_or_else(|| DlqError::Invalid("unexpected defect subject prefix".into()))?;
        let (tier_raw, target_raw) = rest
            .split_once('.')
            .ok_or_else(|| DlqError::Invalid("malformed defect subject".into()))?;
        if target_raw.contains('.') {
            return Err(DlqError::Invalid("malformed defect subject".into()));
        }
        let failed_tier = DefectTier::parse(tier_raw)
            .ok_or_else(|| DlqError::Invalid("unsupported defect tier in subject".into()))?;
        let target = if target_raw == "unclaimed" {
            DefectSubjectTarget::Unclaimed
        } else if is_valid_agent(target_raw) {
            DefectSubjectTarget::Agent(target_raw.to_owned())
        } else {
            return Err(DlqError::Invalid(
                "unsupported defect target in subject".into(),
            ));
        };
        let value: Value = serde_json::from_slice(payload)
            .map_err(|_| DlqError::Invalid("malformed defect notification JSON".into()))?;
        let defect_id = value["defect_id"]
            .as_str()
            .ok_or_else(|| DlqError::Invalid("missing defect_id".into()))
            .and_then(|s| {
                Uuid::parse_str(s).map_err(|_| DlqError::Invalid("invalid defect_id".into()))
            })?;
        let culprit_oid = value["culprit_oid"]
            .as_str()
            .filter(|s| valid_hex(s, 40))
            .ok_or_else(|| DlqError::Invalid("invalid culprit_oid".into()))?
            .to_owned();
        let healthy_anchor_oid = value["healthy_anchor_oid"]
            .as_str()
            .filter(|s| valid_hex(s, 40))
            .ok_or_else(|| DlqError::Invalid("invalid healthy_anchor_oid".into()))?
            .to_owned();
        let source_branch = value["source_branch"]
            .as_str()
            .filter(|s| {
                s.strip_prefix("refs/heads/feature/")
                    .is_some_and(is_valid_agent)
            })
            .ok_or_else(|| DlqError::Invalid("invalid source_branch".into()))?
            .to_owned();
        let repro_target = value["repro_target"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(|| DlqError::Invalid("invalid repro_target".into()))?
            .to_owned();
        let failure_artifact_sha256 = value["failure_artifact_sha256"]
            .as_str()
            .filter(|s| valid_hex(s, 64))
            .ok_or_else(|| DlqError::Invalid("invalid failure_artifact_sha256".into()))?
            .to_owned();
        let attempt_remaining = value["attempt_remaining"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(|| DlqError::Invalid("invalid attempt_remaining".into()))?;
        Ok(Self {
            defect_id,
            failed_tier,
            target,
            culprit_oid,
            healthy_anchor_oid,
            source_branch,
            repro_target,
            failure_artifact_sha256,
            attempt_remaining,
        })
    }
}

pub(super) fn valid_project_alias(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub(super) fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
