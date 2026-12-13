//! Domain types, invariants, and strict JSON payload codecs for the FSM Event-Store Kernel.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use uuid::Uuid;

pub const MAX_OVERVIEW_BYTES: usize = 32_768;
pub const MAX_PAYLOAD_BYTES: usize = 65_536;
pub const MAX_OUTBOX_PAYLOAD_BYTES: usize = 32_768;
pub const MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;

/// Actionable domain and persistence errors for the FSM Event-Store Kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelError {
    Validation(String),
    NotFound(String),
    Conflict(String),
    Unauthorized(String),
    PayloadCodec(String),
    Store(String),
}

impl fmt::Display for KernelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(msg) => write!(f, "kernel validation error: {msg}"),
            Self::NotFound(msg) => write!(f, "kernel resource not found: {msg}"),
            Self::Conflict(msg) => write!(f, "kernel concurrency conflict: {msg}"),
            Self::Unauthorized(msg) => write!(f, "kernel unauthorized operation: {msg}"),
            Self::PayloadCodec(msg) => write!(f, "kernel payload codec error: {msg}"),
            Self::Store(msg) => write!(f, "kernel store error: {msg}"),
        }
    }
}

impl std::error::Error for KernelError {}

/// Security and RLS isolation boundary replacing the parallel external-workflow schema.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisibilityBoundary {
    #[default]
    Internal,
    External,
}

impl VisibilityBoundary {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::External => "external",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, KernelError> {
        match raw {
            "internal" => Ok(Self::Internal),
            "external" => Ok(Self::External),
            _ => Err(KernelError::Validation(format!(
                "unknown visibility_boundary `{raw}`"
            ))),
        }
    }

    pub const fn can_observe(self, row_boundary: Self) -> bool {
        match self {
            Self::Internal => true,
            Self::External => matches!(row_boundary, Self::External),
        }
    }
}

/// Top-level orchestration lifecycle archetype.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleKind {
    CodingTask,
    PeerReview,
    CiGate,
    BranchGuardian,
    DefectRepair,
    ReleasePromotion,
    GpuInference,
}

impl LifecycleKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CodingTask => "coding_task",
            Self::PeerReview => "peer_review",
            Self::CiGate => "ci_gate",
            Self::BranchGuardian => "branch_guardian",
            Self::DefectRepair => "defect_repair",
            Self::ReleasePromotion => "release_promotion",
            Self::GpuInference => "gpu_inference",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, KernelError> {
        match raw {
            "coding_task" => Ok(Self::CodingTask),
            "peer_review" => Ok(Self::PeerReview),
            "ci_gate" => Ok(Self::CiGate),
            "branch_guardian" => Ok(Self::BranchGuardian),
            "defect_repair" => Ok(Self::DefectRepair),
            "release_promotion" => Ok(Self::ReleasePromotion),
            "gpu_inference" => Ok(Self::GpuInference),
            _ => Err(KernelError::Validation(format!(
                "unknown lifecycle_kind `{raw}`"
            ))),
        }
    }
}

/// Current FSM status stored on `forge_kernel.orchestrations`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrchestrationStatus {
    Queued,
    Leased,
    Blocked,
    Succeeded,
    Failed,
    Cancelled,
    Escalated,
}

impl OrchestrationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Leased => "leased",
            Self::Blocked => "blocked",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Escalated => "escalated",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, KernelError> {
        match raw {
            "queued" => Ok(Self::Queued),
            "leased" => Ok(Self::Leased),
            "blocked" => Ok(Self::Blocked),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "escalated" => Ok(Self::Escalated),
            _ => Err(KernelError::Validation(format!("unknown status `{raw}`"))),
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Escalated
        )
    }
}

/// Structural FSM node role on `forge_kernel.sub_events`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeRole {
    Starting,
    Stage,
    Terminal,
}

impl NodeRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Stage => "stage",
            Self::Terminal => "terminal",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, KernelError> {
        match raw {
            "starting" => Ok(Self::Starting),
            "stage" => Ok(Self::Stage),
            "terminal" => Ok(Self::Terminal),
            _ => Err(KernelError::Validation(format!(
                "unknown node_role `{raw}`"
            ))),
        }
    }
}

/// Provider token and latency accounting embedded in terminal sub-events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageMetrics {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub latency_ms: u64,
    pub model: String,
}

impl UsageMetrics {
    pub fn validate(&self) -> Result<(), KernelError> {
        if self.model.trim().is_empty() {
            return Err(KernelError::Validation(
                "usage.model must not be blank".into(),
            ));
        }
        Ok(())
    }

    pub fn to_json_value(&self) -> Value {
        json!({
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "latency_ms": self.latency_ms,
            "model": self.model,
        })
    }

    pub fn from_json_value(val: &Value) -> Result<Self, KernelError> {
        let obj = expect_only_keys(
            val,
            "usage",
            &["input_tokens", "output_tokens", "latency_ms", "model"],
        )?;
        Ok(Self {
            input_tokens: req_u64(obj, "input_tokens")?,
            output_tokens: req_u64(obj, "output_tokens")?,
            latency_ms: req_u64(obj, "latency_ms")?,
            model: req_non_empty_str(obj, "model")?,
        })
    }
}

/// Exhaustive typed payload enum for `forge_kernel.sub_events` (zero untyped catch-all).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubEventPayload {
    LifecycleStarted {
        title: String,
        base_revision: Option<String>,
        initial_queue: Option<String>,
        metadata: BTreeMap<String, String>,
    },
    StageQueued {
        stage: String,
        queue: String,
        reason: Option<String>,
    },
    StageLeased {
        stage: String,
        queue: String,
        holder: String,
        lease_token: Uuid,
        lease_ttl_secs: u64,
    },
    StageCheckpoint {
        stage: String,
        lease_token: Uuid,
        step_index: u32,
        summary: String,
    },
    ReviewVerdict {
        stage: String,
        lease_token: Uuid,
        approved: bool,
        findings_count: u32,
        next_queue: Option<String>,
        summary: String,
    },
    StageBlocked {
        stage: String,
        blocker_code: String,
        detail: String,
    },
    StageOneEvidence {
        stage: String,
        locator: String,
        evidence_rule: String,
        suite: String,
        execution_profile: String,
        policy_version: String,
        candidate_tree_sha: String,
    },
    LifecycleSucceeded {
        final_stage: String,
        result_revision: Option<String>,
        summary: String,
        usage: Option<UsageMetrics>,
    },
    LifecycleFailed {
        final_stage: String,
        error_code: String,
        detail: String,
        usage: Option<UsageMetrics>,
    },
    LifecycleCancelled {
        final_stage: String,
        reason: String,
    },
    LifecycleEscalated {
        final_stage: String,
        cause_code: String,
        reason: String,
    },
}

impl SubEventPayload {
    pub const fn node_kind(&self) -> &'static str {
        match self {
            Self::LifecycleStarted { .. } => "lifecycle.started",
            Self::StageQueued { .. } => "stage.queued",
            Self::StageLeased { .. } => "stage.leased",
            Self::StageCheckpoint { .. } => "stage.checkpoint",
            Self::ReviewVerdict { .. } => "review.verdict",
            Self::StageBlocked { .. } => "stage.blocked",
            Self::StageOneEvidence { .. } => "stage1.evidence",
            Self::LifecycleSucceeded { .. } => "lifecycle.succeeded",
            Self::LifecycleFailed { .. } => "lifecycle.failed",
            Self::LifecycleCancelled { .. } => "lifecycle.cancelled",
            Self::LifecycleEscalated { .. } => "lifecycle.escalated",
        }
    }

    pub const fn node_role(&self) -> NodeRole {
        match self {
            Self::LifecycleStarted { .. } => NodeRole::Starting,
            Self::StageQueued { .. }
            | Self::StageLeased { .. }
            | Self::StageCheckpoint { .. }
            | Self::ReviewVerdict { .. }
            | Self::StageBlocked { .. }
            | Self::StageOneEvidence { .. } => NodeRole::Stage,
            Self::LifecycleSucceeded { .. }
            | Self::LifecycleFailed { .. }
            | Self::LifecycleCancelled { .. }
            | Self::LifecycleEscalated { .. } => NodeRole::Terminal,
        }
    }

    /// Enforce payload size ceiling and strict JSON codec round-trip invariants before persistence.
    pub fn validate(&self) -> Result<(), KernelError> {
        match self {
            Self::LifecycleSucceeded { usage, .. } | Self::LifecycleFailed { usage, .. } => {
                if let Some(u) = usage {
                    u.validate()?;
                }
            }
            _ => {}
        }
        let encoded = self.to_json_value();
        if encoded.to_string().len() > MAX_PAYLOAD_BYTES {
            return Err(KernelError::Validation(format!(
                "sub_event payload exceeds {MAX_PAYLOAD_BYTES} bytes; use ArtifactBlob"
            )));
        }
        Self::from_json_value(self.node_kind(), &encoded).map_err(|err| {
            KernelError::Validation(format!("sub_event payload violates codec invariant: {err}"))
        })?;
        Ok(())
    }

    pub fn to_json_value(&self) -> Value {
        match self {
            Self::LifecycleStarted {
                title,
                base_revision,
                initial_queue,
                metadata,
            } => json!({
                "title": title,
                "base_revision": base_revision,
                "initial_queue": initial_queue,
                "metadata": metadata,
            }),
            Self::StageQueued {
                stage,
                queue,
                reason,
            } => json!({ "stage": stage, "queue": queue, "reason": reason }),
            Self::StageLeased {
                stage,
                queue,
                holder,
                lease_token,
                lease_ttl_secs,
            } => json!({
                "stage": stage,
                "queue": queue,
                "holder": holder,
                "lease_token": lease_token.to_string(),
                "lease_ttl_secs": lease_ttl_secs,
            }),
            Self::StageCheckpoint {
                stage,
                lease_token,
                step_index,
                summary,
            } => json!({
                "stage": stage,
                "lease_token": lease_token.to_string(),
                "step_index": step_index,
                "summary": summary,
            }),
            Self::ReviewVerdict {
                stage,
                lease_token,
                approved,
                findings_count,
                next_queue,
                summary,
            } => json!({
                "stage": stage,
                "lease_token": lease_token.to_string(),
                "approved": approved,
                "findings_count": findings_count,
                "next_queue": next_queue,
                "summary": summary,
            }),
            Self::StageBlocked {
                stage,
                blocker_code,
                detail,
            } => json!({
                "stage": stage,
                "blocker_code": blocker_code,
                "detail": detail,
            }),
            Self::StageOneEvidence {
                stage,
                locator,
                evidence_rule,
                suite,
                execution_profile,
                policy_version,
                candidate_tree_sha,
            } => json!({
                "stage": stage,
                "locator": locator,
                "evidence_rule": evidence_rule,
                "suite": suite,
                "execution_profile": execution_profile,
                "policy_version": policy_version,
                "candidate_tree_sha": candidate_tree_sha,
            }),
            Self::LifecycleSucceeded {
                final_stage,
                result_revision,
                summary,
                usage,
            } => json!({
                "final_stage": final_stage,
                "result_revision": result_revision,
                "summary": summary,
                "usage": usage.as_ref().map(UsageMetrics::to_json_value),
            }),
            Self::LifecycleFailed {
                final_stage,
                error_code,
                detail,
                usage,
            } => json!({
                "final_stage": final_stage,
                "error_code": error_code,
                "detail": detail,
                "usage": usage.as_ref().map(UsageMetrics::to_json_value),
            }),
            Self::LifecycleCancelled {
                final_stage,
                reason,
            } => json!({ "final_stage": final_stage, "reason": reason }),
            Self::LifecycleEscalated {
                final_stage,
                cause_code,
                reason,
            } => json!({
                "final_stage": final_stage,
                "cause_code": cause_code,
                "reason": reason,
            }),
        }
    }

    pub fn from_json_value(node_kind: &str, val: &Value) -> Result<Self, KernelError> {
        match node_kind {
            "lifecycle.started" => {
                let obj = expect_only_keys(
                    val,
                    node_kind,
                    &["title", "base_revision", "initial_queue", "metadata"],
                )?;
                let meta_obj = obj
                    .get("metadata")
                    .and_then(Value::as_object)
                    .ok_or_else(|| KernelError::PayloadCodec("metadata must be object".into()))?;
                let mut metadata = BTreeMap::new();
                for (k, v) in meta_obj {
                    let s = v.as_str().ok_or_else(|| {
                        KernelError::PayloadCodec(format!("metadata `{k}` must be string"))
                    })?;
                    metadata.insert(k.clone(), s.to_string());
                }
                Ok(Self::LifecycleStarted {
                    title: req_non_empty_str(obj, "title")?,
                    base_revision: opt_str(obj, "base_revision")?,
                    initial_queue: opt_str(obj, "initial_queue")?,
                    metadata,
                })
            }
            "stage.queued" => {
                let obj = expect_only_keys(val, node_kind, &["stage", "queue", "reason"])?;
                Ok(Self::StageQueued {
                    stage: req_non_empty_str(obj, "stage")?,
                    queue: req_non_empty_str(obj, "queue")?,
                    reason: opt_str(obj, "reason")?,
                })
            }
            "stage.leased" => {
                let obj = expect_only_keys(
                    val,
                    node_kind,
                    &["stage", "queue", "holder", "lease_token", "lease_ttl_secs"],
                )?;
                Ok(Self::StageLeased {
                    stage: req_non_empty_str(obj, "stage")?,
                    queue: req_non_empty_str(obj, "queue")?,
                    holder: req_non_empty_str(obj, "holder")?,
                    lease_token: req_uuid(obj, "lease_token")?,
                    lease_ttl_secs: req_u64(obj, "lease_ttl_secs")?,
                })
            }
            "stage.checkpoint" => {
                let obj = expect_only_keys(
                    val,
                    node_kind,
                    &["stage", "lease_token", "step_index", "summary"],
                )?;
                let step = u32::try_from(req_u64(obj, "step_index")?)
                    .map_err(|_| KernelError::PayloadCodec("step_index overflow".into()))?;
                Ok(Self::StageCheckpoint {
                    stage: req_non_empty_str(obj, "stage")?,
                    lease_token: req_uuid(obj, "lease_token")?,
                    step_index: step,
                    summary: req_non_empty_str(obj, "summary")?,
                })
            }
            "review.verdict" => {
                let obj = expect_only_keys(
                    val,
                    node_kind,
                    &[
                        "stage",
                        "lease_token",
                        "approved",
                        "findings_count",
                        "next_queue",
                        "summary",
                    ],
                )?;
                let count = u32::try_from(req_u64(obj, "findings_count")?)
                    .map_err(|_| KernelError::PayloadCodec("findings_count overflow".into()))?;
                let approved = obj
                    .get("approved")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| KernelError::PayloadCodec("missing bool `approved`".into()))?;
                Ok(Self::ReviewVerdict {
                    stage: req_non_empty_str(obj, "stage")?,
                    lease_token: req_uuid(obj, "lease_token")?,
                    approved,
                    findings_count: count,
                    next_queue: opt_str(obj, "next_queue")?,
                    summary: req_non_empty_str(obj, "summary")?,
                })
            }
            "stage.blocked" => {
                let obj = expect_only_keys(val, node_kind, &["stage", "blocker_code", "detail"])?;
                Ok(Self::StageBlocked {
                    stage: req_non_empty_str(obj, "stage")?,
                    blocker_code: req_non_empty_str(obj, "blocker_code")?,
                    detail: req_non_empty_str(obj, "detail")?,
                })
            }
            "stage1.evidence" => {
                let obj = expect_only_keys(
                    val,
                    node_kind,
                    &[
                        "stage",
                        "locator",
                        "evidence_rule",
                        "suite",
                        "execution_profile",
                        "policy_version",
                        "candidate_tree_sha",
                    ],
                )?;
                let stage = req_non_empty_str(obj, "stage")?;
                let locator = req_non_empty_str(obj, "locator")?;
                let evidence_rule = req_non_empty_str(obj, "evidence_rule")?;
                let suite = req_non_empty_str(obj, "suite")?;
                let execution_profile = req_non_empty_str(obj, "execution_profile")?;
                let policy_version = req_non_empty_str(obj, "policy_version")?;
                let candidate_tree_sha = req_non_empty_str(obj, "candidate_tree_sha")?;
                super::stage1_evidence::validate_stage1_fields(
                    &stage,
                    &locator,
                    &evidence_rule,
                    &suite,
                    &execution_profile,
                    &policy_version,
                    &candidate_tree_sha,
                )
                .map_err(|e| KernelError::PayloadCodec(e.to_string()))?;
                Ok(Self::StageOneEvidence {
                    stage,
                    locator,
                    evidence_rule,
                    suite,
                    execution_profile,
                    policy_version,
                    candidate_tree_sha,
                })
            }
            "lifecycle.succeeded" => {
                let obj = expect_only_keys(
                    val,
                    node_kind,
                    &["final_stage", "result_revision", "summary", "usage"],
                )?;
                Ok(Self::LifecycleSucceeded {
                    final_stage: req_non_empty_str(obj, "final_stage")?,
                    result_revision: opt_str(obj, "result_revision")?,
                    summary: req_non_empty_str(obj, "summary")?,
                    usage: opt_usage(obj)?,
                })
            }
            "lifecycle.failed" => {
                let obj = expect_only_keys(
                    val,
                    node_kind,
                    &["final_stage", "error_code", "detail", "usage"],
                )?;
                Ok(Self::LifecycleFailed {
                    final_stage: req_non_empty_str(obj, "final_stage")?,
                    error_code: req_non_empty_str(obj, "error_code")?,
                    detail: req_non_empty_str(obj, "detail")?,
                    usage: opt_usage(obj)?,
                })
            }
            "lifecycle.cancelled" => {
                let obj = expect_only_keys(val, node_kind, &["final_stage", "reason"])?;
                Ok(Self::LifecycleCancelled {
                    final_stage: req_non_empty_str(obj, "final_stage")?,
                    reason: req_non_empty_str(obj, "reason")?,
                })
            }
            "lifecycle.escalated" => {
                let obj =
                    expect_only_keys(val, node_kind, &["final_stage", "cause_code", "reason"])?;
                Ok(Self::LifecycleEscalated {
                    final_stage: req_non_empty_str(obj, "final_stage")?,
                    cause_code: req_non_empty_str(obj, "cause_code")?,
                    reason: req_non_empty_str(obj, "reason")?,
                })
            }
            other => Err(KernelError::PayloadCodec(format!(
                "unsupported sub_event node_kind `{other}`"
            ))),
        }
    }
}

/// Content-addressed immutable artifact blob stored in `forge_kernel.artifacts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactBlob {
    pub sha256: String,
    pub media_type: String,
    pub body: Vec<u8>,
}

impl ArtifactBlob {
    pub fn from_bytes(media_type: impl Into<String>, body: Vec<u8>) -> Result<Self, KernelError> {
        let sha256 = format!("{:x}", Sha256::digest(&body));
        let artifact = Self {
            sha256,
            media_type: media_type.into(),
            body,
        };
        artifact.validate()?;
        Ok(artifact)
    }

    pub fn validate(&self) -> Result<(), KernelError> {
        if self.media_type.trim().is_empty() || self.media_type.len() > 128 {
            return Err(KernelError::Validation(
                "artifact media_type must be 1..=128 bytes".into(),
            ));
        }
        if self.body.len() > MAX_ARTIFACT_BYTES {
            return Err(KernelError::Validation(format!(
                "artifact exceeds {MAX_ARTIFACT_BYTES} byte ceiling"
            )));
        }
        let actual = format!("{:x}", Sha256::digest(&self.body));
        if self.sha256 != actual {
            return Err(KernelError::Validation(format!(
                "artifact sha256 mismatch (expected `{}`, actual `{actual}`)",
                self.sha256
            )));
        }
        Ok(())
    }
}

/// Same-transaction NATS JetStream wakeup specification enqueued into `forge_kernel.outbox`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxWakeup {
    pub stream_name: String,
    pub subject: String,
    pub payload: Value,
}

impl OutboxWakeup {
    pub fn validate(&self) -> Result<(), KernelError> {
        validate_identifier("stream_name", &self.stream_name, 64)?;
        validate_identifier("subject", &self.subject, 128)?;
        if !self.payload.is_object() || self.payload.to_string().len() > MAX_OUTBOX_PAYLOAD_BYTES {
            return Err(KernelError::Validation(
                "outbox payload must be a JSON object <= 32768 bytes".into(),
            ));
        }
        Ok(())
    }
}

/// Stored row in `forge_kernel.outbox`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRecord {
    pub outbox_seq: i64,
    pub owner_id: String,
    pub correlation_id: Uuid,
    pub sub_event_id: Uuid,
    pub stream_name: String,
    pub subject: String,
    pub payload: Value,
    pub relay_session: Option<Uuid>,
    pub reserved_until_ms: Option<i64>,
    pub confirmed_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

/// Stored row in `forge_kernel.orchestrations`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrchestrationHead {
    pub correlation_id: Uuid,
    pub parent_correlation_id: Option<Uuid>,
    pub owner_id: String,
    pub project_alias: String,
    pub lifecycle_kind: LifecycleKind,
    pub visibility_boundary: VisibilityBoundary,
    pub current_stage: String,
    pub status: OrchestrationStatus,
    pub assigned_queue: Option<String>,
    pub lease_holder: Option<String>,
    pub lease_token: Option<Uuid>,
    pub lease_expires_at_ms: Option<i64>,
    pub version: i64,
    pub last_seq: i64,
    pub policy_digest: Option<String>,
    pub overview: Value,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub completed_at_ms: Option<i64>,
}

/// Stored row in `forge_kernel.sub_events`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubEventRecord {
    pub correlation_id: Uuid,
    pub seq: i64,
    pub sub_event_id: Uuid,
    pub node_role: NodeRole,
    pub node_kind: String,
    pub node_name: String,
    pub actor_id: String,
    pub idempotency_key: String,
    pub causation_ids: Vec<Uuid>,
    pub artifact_sha256: Option<String>,
    pub payload: SubEventPayload,
    pub created_at_ms: i64,
}

pub(crate) fn validate_identifier(
    field: &str,
    val: &str,
    max_len: usize,
) -> Result<(), KernelError> {
    if val.is_empty() || val.len() > max_len {
        return Err(KernelError::Validation(format!(
            "{field} must be 1..={max_len} characters"
        )));
    }
    if !val
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
    {
        return Err(KernelError::Validation(format!(
            "{field} `{val}` contains invalid characters"
        )));
    }
    Ok(())
}

fn expect_only_keys<'a>(
    val: &'a Value,
    ctx: &str,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, KernelError> {
    let obj = val
        .as_object()
        .ok_or_else(|| KernelError::PayloadCodec(format!("{ctx} payload must be JSON object")))?;
    for key in obj.keys() {
        if !allowed.iter().any(|k| k == key) {
            return Err(KernelError::PayloadCodec(format!(
                "unknown field `{key}` in `{ctx}` payload"
            )));
        }
    }
    Ok(obj)
}

fn req_non_empty_str(obj: &Map<String, Value>, key: &str) -> Result<String, KernelError> {
    let s = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| KernelError::PayloadCodec(format!("missing string `{key}`")))?;
    if s.trim().is_empty() {
        return Err(KernelError::PayloadCodec(format!(
            "string `{key}` must not be empty"
        )));
    }
    Ok(s.to_string())
}

fn opt_str(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, KernelError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
        _ => Err(KernelError::PayloadCodec(format!(
            "optional field `{key}` must be non-empty string or null"
        ))),
    }
}

fn req_u64(obj: &Map<String, Value>, key: &str) -> Result<u64, KernelError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| KernelError::PayloadCodec(format!("missing u64 `{key}`")))
}

fn req_uuid(obj: &Map<String, Value>, key: &str) -> Result<Uuid, KernelError> {
    let raw = req_non_empty_str(obj, key)?;
    Uuid::parse_str(&raw).map_err(|_| KernelError::PayloadCodec(format!("invalid UUID in `{key}`")))
}

fn opt_usage(obj: &Map<String, Value>) -> Result<Option<UsageMetrics>, KernelError> {
    match obj.get("usage") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => UsageMetrics::from_json_value(v).map(Some),
    }
}
