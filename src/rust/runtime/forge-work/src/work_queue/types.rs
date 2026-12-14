//! Locked domain contracts, aging arithmetic, and validation for the mechanical `WorkState` queue.
//!
//! Aligns strictly with migration `0090_sdlc_febok_kernel.sql` (LOCKED 7-state `WorkState`,
//! terminal-closure biconditional, 5 append-only stage facts, `transition_block_decisions`,
//! stage-fact-keyed `work_dependencies`) and migration `0091_work_queue_claiming.sql`
//! (`project_claim_sequences`, rank/aging/capability/lease/touched_files columns).

use crate::kernel::VisibilityBoundary;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fmt;
use uuid::Uuid;

pub const WORK_BACKLOG_ENQUEUE_KIND: &str = "work.backlog.enqueue@1";
pub const DRIVE_PACKET_SETTLE_KIND: &str = "drive.packet.settle@1";
pub const DEFAULT_BASE_RANK: i32 = 100;
pub const MIN_BASE_RANK: i32 = -1_000_000;
pub const MAX_BASE_RANK: i32 = 1_000_000;
pub const AGING_ROUNDS_PER_STEP: i64 = 3;
pub const DEFAULT_REQUIRED_CAPABILITY: &str = "coding.task.execute";
pub const MAX_TOUCHED_FILES: usize = 512;
pub const MAX_TOUCHED_FILE_BYTES: usize = 512;
pub const MIN_LEASE_TTL_SECS: u64 = 5;
pub const MAX_LEASE_TTL_SECS: u64 = 86_400;
pub const DEFAULT_LEASE_TTL_SECS: u64 = 900;

/// LOCKED closed 7-state SDLC pipeline enum from migration `0090`.
///
/// Authorization waits are NEVER a `WorkState`; they live exclusively in
/// `forge_kernel.transition_block_decisions` (`block_kind = 'authorization_gate'`).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    Queued,
    InProgress,
    Stage1Verify,
    Stage2Main,
    Stage3Rc,
    Stage4Qa,
    Done,
}

impl WorkState {
    pub const ALL: [Self; 7] = [
        Self::Queued,
        Self::InProgress,
        Self::Stage1Verify,
        Self::Stage2Main,
        Self::Stage3Rc,
        Self::Stage4Qa,
        Self::Done,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::InProgress => "in_progress",
            Self::Stage1Verify => "stage1_verify",
            Self::Stage2Main => "stage2_main",
            Self::Stage3Rc => "stage3_rc",
            Self::Stage4Qa => "stage4_qa",
            Self::Done => "done",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WorkQueueError> {
        match raw {
            "queued" => Ok(Self::Queued),
            "in_progress" => Ok(Self::InProgress),
            "stage1_verify" => Ok(Self::Stage1Verify),
            "stage2_main" => Ok(Self::Stage2Main),
            "stage3_rc" => Ok(Self::Stage3Rc),
            "stage4_qa" => Ok(Self::Stage4Qa),
            "done" => Ok(Self::Done),
            other => Err(WorkQueueError::Validation(format!(
                "unsupported work_state `{other}` outside locked 7-state set"
            ))),
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Done)
    }
}

/// Closed terminal closure outcome paired biconditionally with `WorkState::Done` and `settled_at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TerminalOutcome {
    Completed,
    Cancelled,
}

impl TerminalOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WorkQueueError> {
        match raw {
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(WorkQueueError::Validation(format!(
                "unsupported terminal_outcome `{other}`"
            ))),
        }
    }
}

/// Five strictly append-only stage facts kept distinct from `WorkState` (GOV-03).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StageFact {
    Merged,
    MainEmbeddedPassed,
    RcPassed,
    Deployed,
    QaPassed,
}

impl StageFact {
    pub const ALL: [Self; 5] = [
        Self::Merged,
        Self::MainEmbeddedPassed,
        Self::RcPassed,
        Self::Deployed,
        Self::QaPassed,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Merged => "merged",
            Self::MainEmbeddedPassed => "main_embedded_passed",
            Self::RcPassed => "rc_passed",
            Self::Deployed => "deployed",
            Self::QaPassed => "qa_passed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WorkQueueError> {
        match raw {
            "merged" => Ok(Self::Merged),
            "main_embedded_passed" => Ok(Self::MainEmbeddedPassed),
            "rc_passed" => Ok(Self::RcPassed),
            "deployed" => Ok(Self::Deployed),
            "qa_passed" => Ok(Self::QaPassed),
            other => Err(WorkQueueError::Validation(format!(
                "unsupported stage_fact `{other}`"
            ))),
        }
    }
}

/// Closed `block_kind` classification on `forge_kernel.transition_block_decisions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockKind {
    UnmetDependency,
    StageFailure,
    AuthorizationGate,
}

impl BlockKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnmetDependency => "unmet_dependency",
            Self::StageFailure => "stage_failure",
            Self::AuthorizationGate => "authorization_gate",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WorkQueueError> {
        match raw {
            "unmet_dependency" => Ok(Self::UnmetDependency),
            "stage_failure" => Ok(Self::StageFailure),
            "authorization_gate" => Ok(Self::AuthorizationGate),
            other => Err(WorkQueueError::Validation(format!(
                "unsupported block_kind `{other}`"
            ))),
        }
    }
}

/// Canonical queue intake kinds landing items into `WorkState::Queued`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntakeKind {
    WorkBacklogEnqueue,
    DrivePacketSettle,
}

impl IntakeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorkBacklogEnqueue => WORK_BACKLOG_ENQUEUE_KIND,
            Self::DrivePacketSettle => DRIVE_PACKET_SETTLE_KIND,
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WorkQueueError> {
        match raw {
            WORK_BACKLOG_ENQUEUE_KIND => Ok(Self::WorkBacklogEnqueue),
            DRIVE_PACKET_SETTLE_KIND => Ok(Self::DrivePacketSettle),
            other => Err(WorkQueueError::Validation(format!(
                "unsupported intake_kind `{other}`"
            ))),
        }
    }
}

/// Work item classification matching `forge_kernel.work_items.work_kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkItemKind {
    Feature,
    Defect,
    Chore,
    Spike,
    Release,
    Incident,
}

impl WorkItemKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Defect => "defect",
            Self::Chore => "chore",
            Self::Spike => "spike",
            Self::Release => "release",
            Self::Incident => "incident",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WorkQueueError> {
        match raw {
            "feature" => Ok(Self::Feature),
            "defect" => Ok(Self::Defect),
            "chore" => Ok(Self::Chore),
            "spike" => Ok(Self::Spike),
            "release" => Ok(Self::Release),
            "incident" => Ok(Self::Incident),
            other => Err(WorkQueueError::Validation(format!(
                "unsupported work_kind `{other}`"
            ))),
        }
    }
}

/// Strongly-typed work queue error surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkQueueError {
    Validation(String),
    Unauthorized(String),
    NotFound(String),
    Conflict(String),
    ClaimSelection {
        correlation_id: Uuid,
        matches: usize,
    },
    MissingStageFact {
        work_item_id: Uuid,
        target_state: WorkState,
        missing_fact: StageFact,
    },
    Blocked {
        work_item_id: Uuid,
        decision_id: Uuid,
        block_kind: BlockKind,
        rule_id: String,
    },
    InvalidTransition {
        work_item_id: Uuid,
        from: WorkState,
        to: WorkState,
        reason: String,
    },
    Store(String),
}

impl fmt::Display for WorkQueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(msg) => write!(f, "work queue validation error: {msg}"),
            Self::Unauthorized(msg) => write!(f, "work queue unauthorized: {msg}"),
            Self::NotFound(msg) => write!(f, "work queue not found: {msg}"),
            Self::Conflict(msg) => write!(f, "work queue conflict: {msg}"),
            Self::ClaimSelection { correlation_id, matches } => write!(
                f,
                "workspace claim for correlation `{correlation_id}` requires exactly one active item in the claim phase (found {matches})",
            ),
            Self::MissingStageFact {
                work_item_id,
                target_state,
                missing_fact,
            } => write!(
                f,
                "work item `{work_item_id}` cannot advance to `{}` without recorded stage fact `{}`",
                target_state.as_str(),
                missing_fact.as_str()
            ),
            Self::Blocked {
                work_item_id,
                decision_id,
                block_kind,
                rule_id,
            } => write!(
                f,
                "work item `{work_item_id}` is blocked by `{}` decision `{decision_id}` (rule `{rule_id}`)",
                block_kind.as_str()
            ),
            Self::InvalidTransition {
                work_item_id,
                from,
                to,
                reason,
            } => write!(
                f,
                "invalid work_state transition for `{work_item_id}` ({} -> {}): {reason}",
                from.as_str(),
                to.as_str()
            ),
            Self::Store(msg) => write!(f, "work queue store error: {msg}"),
        }
    }
}

impl std::error::Error for WorkQueueError {}

/// Pure virtual-round aging formula mirroring the exact SQL expression:
/// `dynamic_rank = base_rank - (GREATEST(0, current_claim_seq - enqueued_at_claim_seq) / 3)`.
///
/// Lower numeric `dynamic_rank` indicates higher claim priority; every 3 claim rounds
/// passed while queued drops the item's numeric rank by exactly 1.
#[must_use]
pub fn compute_dynamic_rank(
    base_rank: i32,
    enqueued_at_claim_seq: i64,
    current_claim_seq: i64,
) -> i64 {
    let passed_rounds = current_claim_seq
        .saturating_sub(enqueued_at_claim_seq)
        .max(0);
    i64::from(base_rank) - (passed_rounds / AGING_ROUNDS_PER_STEP)
}

/// Return the append-only stage facts that MUST already be recorded on `candidate_tree_sha`
/// before advancing `from` -> `to` along the forward SDLC pipeline.
pub fn required_stage_facts_for_advance(
    work_item_id: Uuid,
    from: WorkState,
    to: WorkState,
) -> Result<&'static [StageFact], WorkQueueError> {
    match (from, to) {
        (WorkState::InProgress, WorkState::Stage1Verify) => Ok(&[]),
        (WorkState::Stage1Verify, WorkState::Stage2Main) => Ok(&[StageFact::Merged]),
        (WorkState::Stage2Main, WorkState::Stage3Rc) => Ok(&[StageFact::MainEmbeddedPassed]),
        (WorkState::Stage3Rc, WorkState::Stage4Qa) => Ok(&[StageFact::RcPassed]),
        (WorkState::Stage4Qa, WorkState::Done) => Ok(&[StageFact::Deployed, StageFact::QaPassed]),
        _ => Err(WorkQueueError::InvalidTransition {
            work_item_id,
            from,
            to,
            reason: "transition is not an allowed forward stage advancement".into(),
        }),
    }
}

/// Enforce migration `0090`'s biconditional terminal-closure invariant in pure Rust.
pub fn validate_terminal_closure(
    state: WorkState,
    outcome: Option<TerminalOutcome>,
    settled_at_ms: Option<i64>,
) -> Result<(), WorkQueueError> {
    if outcome.is_some() != settled_at_ms.is_some() {
        return Err(WorkQueueError::Validation(
            "terminal_outcome and settled_at must either both be set or both be NULL".into(),
        ));
    }
    if (state == WorkState::Done) != (outcome.is_some() && settled_at_ms.is_some()) {
        return Err(WorkQueueError::Validation(
            "work_state='done' iff terminal_outcome IS NOT NULL AND settled_at IS NOT NULL".into(),
        ));
    }
    Ok(())
}

/// Normalize, validate, sort, and deduplicate repo-relative `touched_files` paths.
pub fn normalize_touched_files(paths: &[String]) -> Result<Vec<String>, WorkQueueError> {
    if paths.len() > MAX_TOUCHED_FILES {
        return Err(WorkQueueError::Validation(format!(
            "touched_files cannot exceed {MAX_TOUCHED_FILES} paths"
        )));
    }
    let mut normalized = BTreeSet::new();
    for raw in paths {
        let mut p = raw.trim();
        while let Some(stripped) = p.strip_prefix("./") {
            p = stripped;
        }
        if p.is_empty()
            || p.len() > MAX_TOUCHED_FILE_BYTES
            || p.starts_with('/')
            || p.ends_with('/')
            || p.contains('\\')
            || p.contains("//")
            || p.chars().any(char::is_control)
        {
            return Err(WorkQueueError::Validation(format!(
                "invalid repo-relative touched_files path `{raw}`"
            )));
        }
        for segment in p.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(WorkQueueError::Validation(format!(
                    "touched_files path `{raw}` contains forbidden segment `{segment}`"
                )));
            }
        }
        normalized.insert(p.to_string());
    }
    Ok(normalized.into_iter().collect())
}

/// Return `true` iff two normalized `touched_files` slices share at least one path.
#[must_use]
pub fn touched_files_intersect(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let set_a: BTreeSet<&str> = a.iter().map(String::as_str).collect();
    b.iter().any(|path| set_a.contains(path.as_str()))
}

pub fn validate_owner_id(owner_id: &str) -> Result<(), WorkQueueError> {
    if owner_id.trim().is_empty() || owner_id.len() > 128 {
        return Err(WorkQueueError::Validation(
            "owner_id must be 1..=128 non-blank bytes".into(),
        ));
    }
    Ok(())
}

pub fn validate_project_alias(project_alias: &str) -> Result<(), WorkQueueError> {
    if project_alias.is_empty()
        || project_alias.len() > 64
        || !project_alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(WorkQueueError::Validation(format!(
            "invalid project_alias `{project_alias}`"
        )));
    }
    Ok(())
}

pub fn validate_capability(cap: &str) -> Result<(), WorkQueueError> {
    let bytes = cap.as_bytes();
    if bytes.len() < 2
        || bytes.len() > 96
        || !bytes[0].is_ascii_lowercase()
        || !bytes.iter().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'_' | b'.' | b':' | b'/' | b'-')
        })
    {
        return Err(WorkQueueError::Validation(format!(
            "invalid required_capability `{cap}`"
        )));
    }
    Ok(())
}

pub fn validate_principal_id(principal_id: &str) -> Result<(), WorkQueueError> {
    if principal_id.is_empty()
        || principal_id.len() > 128
        || !principal_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
    {
        return Err(WorkQueueError::Validation(format!(
            "invalid principal_id `{principal_id}`"
        )));
    }
    Ok(())
}

pub fn validate_hex40(field: &str, value: &str) -> Result<(), WorkQueueError> {
    if value.len() != 40
        || !value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(WorkQueueError::Validation(format!(
            "{field} must be 40 lowercase hex characters"
        )));
    }
    Ok(())
}

pub fn validate_idempotency_key(key: &str) -> Result<(), WorkQueueError> {
    if key.is_empty()
        || key.len() > 128
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
    {
        return Err(WorkQueueError::Validation(format!(
            "invalid idempotency_key `{key}`"
        )));
    }
    Ok(())
}

pub fn validate_work_key(key: &str) -> Result<(), WorkQueueError> {
    if key.is_empty()
        || key.len() > 96
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
    {
        return Err(WorkQueueError::Validation(format!(
            "invalid work_key `{key}`"
        )));
    }
    Ok(())
}

pub fn validate_base_rank(rank: i32) -> Result<(), WorkQueueError> {
    if !(MIN_BASE_RANK..=MAX_BASE_RANK).contains(&rank) {
        return Err(WorkQueueError::Validation(format!(
            "base_rank {rank} must be within {MIN_BASE_RANK}..={MAX_BASE_RANK}"
        )));
    }
    Ok(())
}

pub fn validate_non_blank(field: &str, value: &str, max_len: usize) -> Result<(), WorkQueueError> {
    if value.trim().is_empty() || value.len() > max_len {
        return Err(WorkQueueError::Validation(format!(
            "{field} must be 1..={max_len} non-blank bytes"
        )));
    }
    Ok(())
}

pub fn validate_metadata(metadata: &Value) -> Result<(), WorkQueueError> {
    if !metadata.is_object() {
        return Err(WorkQueueError::Validation(
            "metadata must be a JSON object".into(),
        ));
    }
    if metadata.to_string().len() > 32_768 {
        return Err(WorkQueueError::Validation(
            "metadata exceeds 32768 byte bound".into(),
        ));
    }
    Ok(())
}

/// Persisted `forge_kernel.work_items` record after migration `0091`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkItemRecord {
    pub work_item_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub visibility_boundary: VisibilityBoundary,
    pub correlation_id: Option<Uuid>,
    pub parent_work_item_id: Option<Uuid>,
    pub work_key: Option<String>,
    pub work_kind: WorkItemKind,
    pub title: String,
    pub work_state: WorkState,
    pub terminal_outcome: Option<TerminalOutcome>,
    pub candidate_tree_sha: Option<String>,
    pub candidate_commit_oid: Option<String>,
    pub owner_agent: Option<String>,
    pub policy_digest: Option<String>,
    pub base_rank: i32,
    pub enqueued_at_claim_seq: i64,
    pub required_capability: String,
    pub claimed_by: Option<String>,
    pub claimed_at_ms: Option<i64>,
    pub lease_token: Option<Uuid>,
    pub lease_expires_at_ms: Option<i64>,
    pub touched_files: Vec<String>,
    pub intake_kind: Option<IntakeKind>,
    pub idempotency_key: Option<String>,
    pub version: i64,
    pub state_entered_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub settled_at_ms: Option<i64>,
    pub metadata: Value,
}

/// Explicit dependency edge specification (`forge_kernel.work_dependencies`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplicitDependencySpec {
    pub depends_on_work_item_id: Uuid,
    pub required_stage_fact: StageFact,
}

/// Persisted `forge_kernel.work_dependencies` edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkDependencyEdge {
    pub owner_id: String,
    pub project_alias: String,
    pub work_item_id: Uuid,
    pub depends_on_work_item_id: Uuid,
    pub required_stage_fact: StageFact,
    pub created_at_ms: i64,
}

/// Persisted append-only `forge_kernel.stage_facts` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageFactRecord {
    pub fact_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub visibility_boundary: VisibilityBoundary,
    pub candidate_tree_sha: String,
    pub candidate_commit_oid: Option<String>,
    pub work_item_id: Option<Uuid>,
    pub stage_fact: StageFact,
    pub actor_id: String,
    pub evidence_ref: String,
    pub artifact_sha256: Option<String>,
    pub correlation_id: Option<Uuid>,
    pub metadata: Value,
    pub recorded_at_ms: i64,
}

/// Persisted `forge_kernel.transition_block_decisions` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionBlockDecision {
    pub decision_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub visibility_boundary: VisibilityBoundary,
    pub work_item_id: Uuid,
    pub correlation_id: Option<Uuid>,
    pub transition: String,
    pub from_state: Option<WorkState>,
    pub to_state: Option<WorkState>,
    pub block_kind: BlockKind,
    pub rule_id: String,
    pub policy_version: String,
    pub evidence_ref: Option<String>,
    pub resolution: Option<String>,
    pub blocked_at_ms: i64,
    pub resolved_at_ms: Option<i64>,
    pub resolved_by: Option<String>,
    pub metadata: Value,
}

/// Single-item intake command (`work.backlog.enqueue@1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacklogEnqueueInput {
    pub work_item_id: Option<Uuid>,
    pub project_alias: String,
    pub visibility_boundary: VisibilityBoundary,
    pub correlation_id: Option<Uuid>,
    pub parent_work_item_id: Option<Uuid>,
    pub work_key: Option<String>,
    pub work_kind: WorkItemKind,
    pub title: String,
    pub base_rank: i32,
    pub required_capability: String,
    pub touched_files: Vec<String>,
    pub explicit_dependencies: Vec<ExplicitDependencySpec>,
    pub policy_digest: Option<String>,
    pub idempotency_key: Option<String>,
    pub metadata: Value,
    pub now_unix_ms: i64,
}

impl BacklogEnqueueInput {
    pub fn normalize_and_validate(mut self) -> Result<Self, WorkQueueError> {
        validate_project_alias(&self.project_alias)?;
        validate_non_blank("title", &self.title, 512)?;
        validate_base_rank(self.base_rank)?;
        validate_capability(&self.required_capability)?;
        if let Some(key) = &self.work_key {
            validate_work_key(key)?;
        }
        if let Some(key) = &self.idempotency_key {
            validate_idempotency_key(key)?;
        }
        if let Some(id) = self.work_item_id {
            if id.is_nil() {
                return Err(WorkQueueError::Validation(
                    "work_item_id must not be nil".into(),
                ));
            }
        }
        self.touched_files = normalize_touched_files(&self.touched_files)?;
        validate_metadata(&self.metadata)?;
        Ok(self)
    }
}

/// Slice specification unpacked from a settled Drive packet (`drive.packet.settle@1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketSliceSpec {
    pub work_item_id: Option<Uuid>,
    pub work_key: Option<String>,
    pub work_kind: WorkItemKind,
    pub title: String,
    pub base_rank: i32,
    pub required_capability: String,
    pub touched_files: Vec<String>,
    pub explicit_dependencies: Vec<ExplicitDependencySpec>,
    pub idempotency_key: Option<String>,
    pub metadata: Value,
}

impl PacketSliceSpec {
    pub fn normalize_and_validate(mut self) -> Result<Self, WorkQueueError> {
        validate_non_blank("title", &self.title, 512)?;
        validate_base_rank(self.base_rank)?;
        validate_capability(&self.required_capability)?;
        if let Some(key) = &self.work_key {
            validate_work_key(key)?;
        }
        if let Some(key) = &self.idempotency_key {
            validate_idempotency_key(key)?;
        }
        if let Some(id) = self.work_item_id {
            if id.is_nil() {
                return Err(WorkQueueError::Validation(
                    "work_item_id must not be nil".into(),
                ));
            }
        }
        self.touched_files = normalize_touched_files(&self.touched_files)?;
        validate_metadata(&self.metadata)?;
        Ok(self)
    }
}

/// Multi-slice intake command triggered by `drive.packet.settle@1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketSettleIntakeInput {
    pub project_alias: String,
    pub visibility_boundary: VisibilityBoundary,
    pub correlation_id: Option<Uuid>,
    pub policy_digest: Option<String>,
    pub slices: Vec<PacketSliceSpec>,
    pub now_unix_ms: i64,
}

impl PacketSettleIntakeInput {
    pub fn normalize_and_validate(mut self) -> Result<Self, WorkQueueError> {
        validate_project_alias(&self.project_alias)?;
        if self.slices.is_empty() || self.slices.len() > 128 {
            return Err(WorkQueueError::Validation(
                "drive.packet.settle@1 intake requires 1..=128 slices".into(),
            ));
        }
        let mut validated = Vec::with_capacity(self.slices.len());
        for slice in self.slices {
            validated.push(slice.normalize_and_validate()?);
        }
        self.slices = validated;
        Ok(self)
    }
}

/// Receipt returned when an item lands in `'queued'` via intake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnqueuedWorkItem {
    pub item: WorkItemRecord,
    pub auto_dependency_ids: Vec<Uuid>,
    pub replayed: bool,
}

/// Workspace order identity to bind in the queue claim transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimWorkspaceOrderBindingInput {
    /// Optional explicit `claim_id`; defaults to `ClaimWorkInput.lease_token` when `None`.
    pub claim_id: Option<Uuid>,
    /// Target workspace order lease (`forge_agent.workspace_job_orders.lease`).
    pub workspace_order_lease: Uuid,
    /// A correlation selects a reservation in the queued/in-progress claim phase.
    pub correlation_id: Option<Uuid>,
    /// Historical callers may provide an already observed Job UID.
    pub writer_job_uid: Option<Uuid>,
}

impl ClaimWorkspaceOrderBindingInput {
    pub fn reserve(correlation_id: Uuid, workspace_order_lease: Uuid) -> Self {
        Self {
            claim_id: None,
            workspace_order_lease,
            correlation_id: Some(correlation_id),
            writer_job_uid: None,
        }
    }

    pub fn validate(&self) -> Result<(), WorkQueueError> {
        match (self.correlation_id, self.writer_job_uid, self.claim_id) {
            (Some(id), None, None) if !id.is_nil() => {}
            (None, Some(job), _) if !job.is_nil() => {}
            _ => {
                return Err(WorkQueueError::Validation(
                    "invalid workspace claim binding identities".into(),
                ))
            }
        }
        if let Some(id) = self.claim_id {
            if id.is_nil() {
                return Err(WorkQueueError::Validation(
                    "claim_id must not be nil".into(),
                ));
            }
        }
        if self.workspace_order_lease.is_nil() {
            return Err(WorkQueueError::Validation(
                "workspace_order_lease must not be nil".into(),
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn resolved_claim_id(&self, lease_token: Uuid) -> Uuid {
        self.claim_id.unwrap_or(lease_token)
    }
}

/// Persisted claim binding. The writer UID is populated once at grant time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkClaimWorkspaceBinding {
    pub claim_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub visibility_boundary: VisibilityBoundary,
    pub work_item_id: Uuid,
    pub claimed_by: String,
    pub workspace_order_lease: Uuid,
    pub writer_job_uid: Option<Uuid>,
    pub claimed_at_ms: i64,
}

/// Agent-agnostic claim request (`FOR UPDATE SKIP LOCKED` + virtual-round aging).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimWorkInput {
    pub project_alias: String,
    pub principal_id: String,
    pub lease_token: Uuid,
    pub lease_ttl_secs: u64,
    pub now_unix_ms: i64,
    /// Optional workspace order binding written inside the claim transaction.
    pub workspace_binding: Option<ClaimWorkspaceOrderBindingInput>,
}

impl ClaimWorkInput {
    pub fn validate(&self) -> Result<(), WorkQueueError> {
        validate_project_alias(&self.project_alias)?;
        validate_principal_id(&self.principal_id)?;
        if self.lease_token.is_nil() {
            return Err(WorkQueueError::Validation(
                "lease_token must not be nil".into(),
            ));
        }
        if !(MIN_LEASE_TTL_SECS..=MAX_LEASE_TTL_SECS).contains(&self.lease_ttl_secs) {
            return Err(WorkQueueError::Validation(format!(
                "lease_ttl_secs must be within {MIN_LEASE_TTL_SECS}..={MAX_LEASE_TTL_SECS}"
            )));
        }
        if let Some(binding) = &self.workspace_binding {
            binding.validate()?;
        }
        Ok(())
    }
}

/// Claimed work item returned after transitioning `queued -> in_progress` and advancing `claim_seq`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimedWorkItem {
    pub item: WorkItemRecord,
    pub dynamic_rank: i64,
    pub claim_seq_before: i64,
    pub claim_seq_after: i64,
    pub workspace_binding: Option<WorkClaimWorkspaceBinding>,
}

/// Append-only stage fact recording request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordStageFactInput {
    pub project_alias: String,
    pub visibility_boundary: VisibilityBoundary,
    pub candidate_tree_sha: String,
    pub candidate_commit_oid: Option<String>,
    pub work_item_id: Option<Uuid>,
    pub stage_fact: StageFact,
    pub actor_id: String,
    pub evidence_ref: String,
    pub artifact_sha256: Option<String>,
    pub correlation_id: Option<Uuid>,
    pub metadata: Value,
    pub now_unix_ms: i64,
}

impl RecordStageFactInput {
    pub fn validate(&self) -> Result<(), WorkQueueError> {
        validate_project_alias(&self.project_alias)?;
        validate_hex40("candidate_tree_sha", &self.candidate_tree_sha)?;
        if let Some(oid) = &self.candidate_commit_oid {
            validate_hex40("candidate_commit_oid", oid)?;
        }
        validate_non_blank("actor_id", &self.actor_id, 128)?;
        validate_non_blank("evidence_ref", &self.evidence_ref, 512)?;
        validate_metadata(&self.metadata)?;
        Ok(())
    }
}

/// Stage advancement request enforcing recorded stage facts and zero open block decisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvanceStageInput {
    pub work_item_id: Uuid,
    pub expected_version: i64,
    pub target_state: WorkState,
    pub candidate_tree_sha: Option<String>,
    pub candidate_commit_oid: Option<String>,
    pub now_unix_ms: i64,
}

impl AdvanceStageInput {
    pub fn validate(&self) -> Result<(), WorkQueueError> {
        if self.work_item_id.is_nil() {
            return Err(WorkQueueError::Validation(
                "work_item_id must not be nil".into(),
            ));
        }
        if self.expected_version < 1 {
            return Err(WorkQueueError::Validation(
                "expected_version must be >= 1".into(),
            ));
        }
        if let Some(tree) = &self.candidate_tree_sha {
            validate_hex40("candidate_tree_sha", tree)?;
        }
        if let Some(oid) = &self.candidate_commit_oid {
            validate_hex40("candidate_commit_oid", oid)?;
        }
        if self.target_state == WorkState::Queued || self.target_state == WorkState::InProgress {
            return Err(WorkQueueError::Validation(format!(
                "target_state `{}` is not a forward stage advancement target",
                self.target_state.as_str()
            )));
        }
        Ok(())
    }
}

/// Atomic terminal transition request (`work_state = 'done'`, `terminal_outcome`, `settled_at`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalSettleInput {
    pub work_item_id: Uuid,
    pub expected_version: i64,
    pub outcome: TerminalOutcome,
    pub now_unix_ms: i64,
}

impl TerminalSettleInput {
    pub fn validate(&self) -> Result<(), WorkQueueError> {
        if self.work_item_id.is_nil() {
            return Err(WorkQueueError::Validation(
                "work_item_id must not be nil".into(),
            ));
        }
        if self.expected_version < 1 {
            return Err(WorkQueueError::Validation(
                "expected_version must be >= 1".into(),
            ));
        }
        Ok(())
    }
}

/// Request opening a persisted `TransitionBlockDecision` WITHOUT changing `work_state`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenBlockDecisionInput {
    pub decision_id: Option<Uuid>,
    pub work_item_id: Uuid,
    pub correlation_id: Option<Uuid>,
    pub transition: String,
    pub to_state: Option<WorkState>,
    pub block_kind: BlockKind,
    pub rule_id: String,
    pub policy_version: String,
    pub evidence_ref: Option<String>,
    pub resolution: Option<String>,
    pub metadata: Value,
    pub now_unix_ms: i64,
}

impl OpenBlockDecisionInput {
    pub fn validate(&self) -> Result<(), WorkQueueError> {
        if self.work_item_id.is_nil() {
            return Err(WorkQueueError::Validation(
                "work_item_id must not be nil".into(),
            ));
        }
        validate_non_blank("transition", &self.transition, 128)?;
        if self.rule_id.is_empty()
            || self.rule_id.len() > 128
            || !self
                .rule_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
        {
            return Err(WorkQueueError::Validation(format!(
                "invalid rule_id `{}`",
                self.rule_id
            )));
        }
        validate_non_blank("policy_version", &self.policy_version, 128)?;
        if let Some(ev) = &self.evidence_ref {
            validate_non_blank("evidence_ref", ev, 512)?;
        }
        if let Some(res) = &self.resolution {
            validate_non_blank("resolution", res, 2048)?;
        }
        validate_metadata(&self.metadata)?;
        Ok(())
    }
}

/// Request resolving an open `TransitionBlockDecision` (`resolved_at = now`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveBlockDecisionInput {
    pub decision_id: Uuid,
    pub resolved_by: String,
    pub resolution: Option<String>,
    pub now_unix_ms: i64,
}

impl ResolveBlockDecisionInput {
    pub fn validate(&self) -> Result<(), WorkQueueError> {
        if self.decision_id.is_nil() {
            return Err(WorkQueueError::Validation(
                "decision_id must not be nil".into(),
            ));
        }
        validate_non_blank("resolved_by", &self.resolved_by, 128)?;
        if let Some(res) = &self.resolution {
            validate_non_blank("resolution", res, 2048)?;
        }
        Ok(())
    }
}

pub fn empty_metadata() -> Value {
    Value::Object(Map::new())
}
