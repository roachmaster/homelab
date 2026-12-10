//! Typed Mac mini claim, execution log, receipt artifact, and settlement contracts (Slice B).

use super::types::{
    normalize_hex, opt_json_str, valid_alias, valid_file_basename, valid_git_branch,
    valid_idempotency_key, DrivePacketAccepted, DrivePacketError, DrivePacketManifest,
};
use serde_json::{Map, Value};
use uuid::Uuid;

pub const DRIVE_PACKET_CLAIM_DESTINATION: &str = "drive.packet.claim";
pub const DRIVE_PACKET_SETTLE_DESTINATION: &str = "drive.packet.settle";
pub const DRIVE_PACKET_RECEIPT_MEDIA_TYPE: &str =
    "application/vnd.forge.drive-packet-receipt.v1+json";
pub const MAX_STEP_LOGS: usize = 32;

/// Validated claim command issued by the Mac mini worker on `mac.drive.ingest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketClaimInput {
    pub request_id: String,
    pub worker_id: String,
    pub lease_token: Uuid,
    pub lease_ttl_secs: u64,
    pub target_correlation_id: Option<Uuid>,
    pub idempotency_key: String,
}

impl DrivePacketClaimInput {
    pub fn normalize_and_validate(self) -> Result<Self, DrivePacketError> {
        if self.request_id.trim().is_empty() || self.request_id.len() > 256 {
            return Err(DrivePacketError::invalid(
                "request_id must be 1..=256 bytes",
            ));
        }
        if !valid_alias(&self.worker_id, 128) {
            return Err(DrivePacketError::invalid(
                "worker_id must be 1..=128 ASCII identifier characters",
            ));
        }
        if self.lease_token.is_nil() {
            return Err(DrivePacketError::invalid("lease_token must not be nil"));
        }
        if !(5..=86_400).contains(&self.lease_ttl_secs) {
            return Err(DrivePacketError::invalid(
                "lease_ttl_secs must be between 5 and 86400 seconds",
            ));
        }
        if let Some(target) = self.target_correlation_id {
            if target.is_nil() {
                return Err(DrivePacketError::invalid(
                    "target_correlation_id must not be nil",
                ));
            }
        }
        if !valid_idempotency_key(&self.idempotency_key) {
            return Err(DrivePacketError::invalid(
                "idempotency_key must be 1..=128 [A-Za-z0-9_.:/-] characters",
            ));
        }
        Ok(self)
    }
}

/// Leased Drive packet job returned to the Mac mini pod executor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketClaimedJob {
    pub correlation_id: Uuid,
    pub lease_token: Uuid,
    pub lease_expires_at_ms: i64,
    pub version: i64,
    pub last_seq: i64,
    pub current_stage: String,
    pub manifest_sha256: String,
    pub manifest: DrivePacketManifest,
}

/// Finite claim outcome enabling safe JetStream ACK / retry reconciliation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrivePacketClaimDisposition {
    Acquired(Box<DrivePacketClaimedJob>),
    AlreadyTerminal {
        correlation_id: Uuid,
        status: String,
    },
    ActiveElsewhere {
        correlation_id: Uuid,
    },
    Empty,
}

/// Bounded summary of one pod execution step recorded in the immutable execution receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketStepLog {
    pub step_name: String,
    pub exit_code: i32,
    pub summary: String,
}

impl DrivePacketStepLog {
    pub fn validate(&self) -> Result<(), DrivePacketError> {
        if !valid_alias(&self.step_name, 64) {
            return Err(DrivePacketError::invalid(
                "step_name must be 1..=64 ASCII identifier characters",
            ));
        }
        let trimmed = self.summary.trim();
        if trimmed.is_empty()
            || self.summary.len() > 512
            || self.summary.chars().any(char::is_control)
        {
            return Err(DrivePacketError::invalid(
                "step summary must be 1..=512 non-blank printable bytes",
            ));
        }
        Ok(())
    }

    pub fn to_json_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("exit_code".into(), Value::Number(self.exit_code.into()));
        map.insert("step_name".into(), Value::String(self.step_name.clone()));
        map.insert("summary".into(), Value::String(self.summary.clone()));
        Value::Object(map)
    }
}

/// Terminal pod execution outcome committed onto `forge_kernel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrivePacketSettleOutcome {
    Succeeded {
        final_stage: String,
        verified_file_name: String,
        verified_sha256: String,
        pushed_branch: Option<String>,
        result_revision: Option<String>,
        main_updated: bool,
        summary: String,
        steps: Vec<DrivePacketStepLog>,
    },
    Failed {
        final_stage: String,
        error_code: String,
        detail: String,
        steps: Vec<DrivePacketStepLog>,
    },
}

/// Validated settlement command submitted by the Mac mini pod after command execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketSettleInput {
    pub request_id: String,
    pub worker_id: String,
    pub correlation_id: Uuid,
    pub lease_token: Uuid,
    pub expected_version: i64,
    pub expected_last_seq: i64,
    pub idempotency_key: String,
    pub outcome: DrivePacketSettleOutcome,
}

impl DrivePacketSettleInput {
    pub fn normalize_and_validate(mut self) -> Result<Self, DrivePacketError> {
        if self.request_id.trim().is_empty() || self.request_id.len() > 256 {
            return Err(DrivePacketError::invalid(
                "request_id must be 1..=256 bytes",
            ));
        }
        if !valid_alias(&self.worker_id, 128) {
            return Err(DrivePacketError::invalid(
                "worker_id must be 1..=128 ASCII identifier characters",
            ));
        }
        if self.correlation_id.is_nil() || self.lease_token.is_nil() {
            return Err(DrivePacketError::invalid(
                "correlation_id and lease_token must not be nil",
            ));
        }
        if self.expected_version < 1 || self.expected_last_seq < 1 {
            return Err(DrivePacketError::invalid(
                "expected_version and expected_last_seq must be positive",
            ));
        }
        if !valid_idempotency_key(&self.idempotency_key) {
            return Err(DrivePacketError::invalid(
                "idempotency_key must be 1..=128 [A-Za-z0-9_.:/-] characters",
            ));
        }
        match &mut self.outcome {
            DrivePacketSettleOutcome::Succeeded {
                final_stage,
                verified_file_name,
                verified_sha256,
                pushed_branch,
                result_revision,
                main_updated,
                summary,
                steps,
            } => {
                validate_stage(final_stage)?;
                if !valid_file_basename(verified_file_name) {
                    return Err(DrivePacketError::invalid(
                        "verified_file_name must be a safe file basename",
                    ));
                }
                *verified_sha256 = normalize_hex(verified_sha256, 64, "verified_sha256")?;
                if let Some(branch) = pushed_branch.as_deref() {
                    if !valid_git_branch(branch) {
                        return Err(DrivePacketError::invalid(
                            "pushed_branch must be a valid git branch name",
                        ));
                    }
                }
                *result_revision = match result_revision.take() {
                    Some(rev) => Some(normalize_hex(&rev, 40, "result_revision")?),
                    None => None,
                };
                if pushed_branch.is_some() && result_revision.is_none() {
                    return Err(DrivePacketError::invalid(
                        "result_revision is required whenever pushed_branch is set",
                    ));
                }
                let pushed_is_main = pushed_branch.as_deref() == Some("main");
                if *main_updated != pushed_is_main {
                    return Err(DrivePacketError::invalid(
                        "main_updated must be true iff pushed_branch is `main`",
                    ));
                }
                validate_text("summary", summary, 512)?;
                validate_steps(steps)?;
            }
            DrivePacketSettleOutcome::Failed {
                final_stage,
                error_code,
                detail,
                steps,
            } => {
                validate_stage(final_stage)?;
                if !valid_alias(error_code, 64) {
                    return Err(DrivePacketError::invalid(
                        "error_code must be 1..=64 ASCII identifier characters",
                    ));
                }
                validate_text("detail", detail, 1024)?;
                validate_steps(steps)?;
            }
        }
        Ok(self)
    }

    /// Encode a canonical BTree-keyed JSON receipt stored in `forge_kernel.artifacts`.
    pub fn encode_receipt_bytes(&self) -> Result<Vec<u8>, DrivePacketError> {
        let mut map = Map::new();
        map.insert(
            "correlation_id".into(),
            Value::String(self.correlation_id.to_string()),
        );
        map.insert("schema_version".into(), Value::Number(1u64.into()));
        map.insert("worker_id".into(), Value::String(self.worker_id.clone()));
        match &self.outcome {
            DrivePacketSettleOutcome::Succeeded {
                final_stage,
                verified_file_name,
                verified_sha256,
                pushed_branch,
                result_revision,
                main_updated,
                summary,
                steps,
            } => {
                map.insert("final_stage".into(), Value::String(final_stage.clone()));
                map.insert("main_updated".into(), Value::Bool(*main_updated));
                map.insert(
                    "pushed_branch".into(),
                    opt_json_str(pushed_branch.as_deref()),
                );
                map.insert(
                    "result_revision".into(),
                    opt_json_str(result_revision.as_deref()),
                );
                map.insert("status".into(), Value::String("succeeded".into()));
                map.insert(
                    "steps".into(),
                    Value::Array(
                        steps
                            .iter()
                            .map(DrivePacketStepLog::to_json_value)
                            .collect(),
                    ),
                );
                map.insert("summary".into(), Value::String(summary.clone()));
                map.insert(
                    "verified_file_name".into(),
                    Value::String(verified_file_name.clone()),
                );
                map.insert(
                    "verified_sha256".into(),
                    Value::String(verified_sha256.clone()),
                );
            }
            DrivePacketSettleOutcome::Failed {
                final_stage,
                error_code,
                detail,
                steps,
            } => {
                map.insert("detail".into(), Value::String(detail.clone()));
                map.insert("error_code".into(), Value::String(error_code.clone()));
                map.insert("final_stage".into(), Value::String(final_stage.clone()));
                map.insert("main_updated".into(), Value::Bool(false));
                map.insert("status".into(), Value::String("failed".into()));
                map.insert(
                    "steps".into(),
                    Value::Array(
                        steps
                            .iter()
                            .map(DrivePacketStepLog::to_json_value)
                            .collect(),
                    ),
                );
            }
        }
        serde_json::to_vec(&Value::Object(map))
            .map_err(|e| DrivePacketError::invalid(format!("receipt encoding failed: {e}")))
    }
}

/// Durable receipt returned after single-transaction kernel transition + optional return outbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketSettled {
    pub request_id: String,
    pub correlation_id: Uuid,
    pub sub_event_id: Uuid,
    pub project_alias: String,
    pub final_stage: String,
    pub status: &'static str,
    pub sequence: u64,
    pub result_revision: Option<String>,
    pub receipt_sha256: String,
    pub main_updated: bool,
    pub workspace_wake_enqueued: bool,
    pub replayed: bool,
}

/// Exhaustive dispatch outcome returned across all Drive packet `/forge/v1/dispatch` routes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrivePacketDispatchOutcome {
    Notified(DrivePacketAccepted),
    Claimed {
        request_id: String,
        disposition: DrivePacketClaimDisposition,
    },
    Settled(DrivePacketSettled),
}

fn validate_stage(stage: &str) -> Result<(), DrivePacketError> {
    if stage.is_empty()
        || stage.len() > 64
        || !stage.as_bytes()[0].is_ascii_lowercase()
        || !stage.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
    {
        return Err(DrivePacketError::invalid(
            "final_stage must match ^[a-z][a-z0-9_.-]{0,63}$",
        ));
    }
    Ok(())
}

fn validate_text(field: &str, text: &str, max_len: usize) -> Result<(), DrivePacketError> {
    if text.trim().is_empty() || text.len() > max_len || text.chars().any(char::is_control) {
        return Err(DrivePacketError::invalid(format!(
            "{field} must be 1..={max_len} non-blank printable bytes"
        )));
    }
    Ok(())
}

fn validate_steps(steps: &[DrivePacketStepLog]) -> Result<(), DrivePacketError> {
    if steps.len() > MAX_STEP_LOGS {
        return Err(DrivePacketError::invalid(format!(
            "steps must contain at most {MAX_STEP_LOGS} entries"
        )));
    }
    for step in steps {
        step.validate()?;
    }
    Ok(())
}
