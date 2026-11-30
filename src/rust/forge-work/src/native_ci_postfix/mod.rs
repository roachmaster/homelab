//! work_native_ci_postfix.py + work_native_ci_reprepare.py:
//! private, once-only verification recoveries for stopped
//! native CI contexts.
//!
//! The post-fix exception (M38) appends one exact stopped-
//! source review after the proven helper fix, with the
//! automatic infrastructure allowance exhausted; it grants
//! no author turn or code approval. The reprepare recovery
//! re-queues verification for a stopped context change
//! (native_ci_review_changed) under the existing budgets.
//!
//! Both are operator-only: no public route, no polling. The
//! flows run in one workflow transaction (the plan_lineage
//! shape); the bound review decide goes through the
//! decisions port (the fused split: the adapter re-validates
//! the authority against the locked task in its own
//! transaction). Filesystem proof and the private retry-
//! event ledger are operator-injected ports.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::decision_requests::{ReviewDecideRequest, ReviewDecision};
use crate::execution_policy::sha256_canonical;
use crate::owner_reverification::SOURCE;
use crate::pinned_recipe::PinnedRecipe;
use crate::work_error::WorkError;
use crate::workflow::{
    bool_of, int_of, operator_actor, present, ready_for_recipe, text, uuid_of, WorkflowStore,
    NATIVE_POLICY_DIGESTS,
};
use crate::workflow_continuation::recipe;
use crate::workflow_ingress::BoundPreparationRetryAuthority;
use crate::workflow_tx::WorkflowTx;

pub const POSTFIX_POLICY: &str = "forge-native-ci-postfix-m38-v1";
pub const POSTFIX_REASON: &str = "infrastructure_retries_exhausted";
pub const REPREPARE_POLICY: &str = "forge-native-ci-reprepare-v1";
pub const REPREPARE_REASON: &str = "native_ci_review_changed";

pub(super) fn rejected(status: u16, code: &str) -> WorkError {
    WorkError::rejected(status, code)
}

pub(super) fn not_reviewable() -> WorkError {
    rejected(409, "not_reviewable")
}

pub(super) fn reconcile_required() -> WorkError {
    rejected(409, "reconcile_required")
}

pub(super) fn mismatch() -> WorkError {
    rejected(409, "result_mismatch")
}

pub(crate) fn hex_ok(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn alias_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub(super) fn key_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub(super) fn note_ok(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 1536
}

pub(super) fn source_identity_of(review: &Value) -> Vec<Value> {
    SOURCE.iter().map(|key| review[*key].clone()).collect()
}

pub(super) fn stop_proof_ok(receipt: &Value, attempt: &Value) -> bool {
    let proof = &receipt["stop_proof"];
    proof["scope_stopped"].as_bool() == Some(true)
        && proof["source"].as_str() == Some("systemd")
        && proof["unit_name"] == attempt["unit_name"]
}

/// The post-fix command (work_native_ci_postfix.NativeCiPostfix,
/// validated at construction exactly as the dataclass).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCiPostfix {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub review_id: Uuid,
    pub reconciliation_receipt_id: Uuid,
    pub event_id: Uuid,
    pub deployed_fix_revision: String,
    pub new_helper_sha256: String,
    pub idempotency_key: String,
    pub note: String,
}

impl NativeCiPostfix {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project_alias: String,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        reconciliation_receipt_id: Uuid,
        event_id: Uuid,
        deployed_fix_revision: String,
        new_helper_sha256: String,
        idempotency_key: String,
        note: String,
    ) -> Result<Self, String> {
        let command = Self {
            project_alias,
            task_id,
            expected_revision,
            review_id,
            reconciliation_receipt_id,
            event_id,
            deployed_fix_revision,
            new_helper_sha256,
            idempotency_key,
            note,
        };
        if !alias_ok(&command.project_alias)
            || !(1..(1i64 << 53)).contains(&command.expected_revision)
            || !hex_ok(&command.deployed_fix_revision, 40)
            || !hex_ok(&command.new_helper_sha256, 64)
            || !key_ok(&command.idempotency_key)
            || !note_ok(&command.note)
        {
            return Err("Invalid native post-fix command".to_string());
        }
        Ok(command)
    }

    fn request(&self) -> Value {
        json!({
            "project_alias": self.project_alias,
            "task_id": self.task_id.to_string(),
            "expected_revision": self.expected_revision,
            "review_id": self.review_id.to_string(),
            "reconciliation_receipt_id": self.reconciliation_receipt_id.to_string(),
            "event_id": self.event_id.to_string(),
            "deployed_fix_revision": self.deployed_fix_revision,
            "new_helper_sha256": self.new_helper_sha256,
            "idempotency_key": self.idempotency_key,
            "note": self.note,
        })
    }
}

/// The reprepare command (work_native_ci_reprepare
/// .NativeCiReprepare, validated at construction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCiReprepare {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub review_id: Uuid,
    pub reconciliation_receipt_id: Uuid,
    pub idempotency_key: String,
    pub note: String,
}

impl NativeCiReprepare {
    pub fn new(
        project_alias: String,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        reconciliation_receipt_id: Uuid,
        idempotency_key: String,
        note: String,
    ) -> Result<Self, String> {
        let command = Self {
            project_alias,
            task_id,
            expected_revision,
            review_id,
            reconciliation_receipt_id,
            idempotency_key,
            note,
        };
        if !alias_ok(&command.project_alias)
            || !(1..(1i64 << 53)).contains(&command.expected_revision)
            || !key_ok(&command.idempotency_key)
            || !note_ok(&command.note)
        {
            return Err("Invalid native CI recovery command".to_string());
        }
        Ok(command)
    }

    fn request(&self) -> Value {
        json!({
            "project_alias": self.project_alias,
            "task_id": self.task_id.to_string(),
            "expected_revision": self.expected_revision,
            "review_id": self.review_id.to_string(),
            "reconciliation_receipt_id": self.reconciliation_receipt_id.to_string(),
            "idempotency_key": self.idempotency_key,
            "note": self.note,
        })
    }
}

/// Trusted post-fix evidence (NativePostfixEvidence): the
/// proof document must carry cleanup_confirmed, exactly zero
/// checks executed, and the M38 policy match.
#[derive(Debug, Clone, PartialEq)]
pub struct NativePostfixEvidence {
    pub review_id: Uuid,
    pub candidate_commit: String,
    pub event_digest: String,
    pub deployed_fix_revision: String,
    pub new_helper_sha256: String,
    pub proof: Value,
}

impl NativePostfixEvidence {
    pub fn new(
        review_id: Uuid,
        candidate_commit: String,
        event_digest: String,
        deployed_fix_revision: String,
        new_helper_sha256: String,
        proof: Value,
    ) -> Result<Self, String> {
        let evidence = Self {
            review_id,
            candidate_commit,
            event_digest,
            deployed_fix_revision,
            new_helper_sha256,
            proof,
        };
        if !hex_ok(&evidence.candidate_commit, 40)
            || !hex_ok(&evidence.event_digest, 64)
            || !hex_ok(&evidence.deployed_fix_revision, 40)
            || !hex_ok(&evidence.new_helper_sha256, 64)
            || !evidence.proof.is_object()
            || evidence.proof["cleanup_confirmed"].as_bool() != Some(true)
            || evidence.proof["checks_executed"].as_i64() != Some(0)
            || evidence.proof["matched_m38_policy"].as_bool() != Some(true)
        {
            return Err("Invalid trusted post-fix evidence".to_string());
        }
        Ok(evidence)
    }
}

/// BoundPostfixVerificationAuthority: the post-fix subclass
/// of the owner verification authority - the existing exact
/// manual append, never a reset. Minted only inside the
/// recovery, after the locked proof (Python raises TypeError
/// without its private admission token).
pub struct BoundPostfixVerificationAuthority {
    inner: BoundPreparationRetryAuthority,
    owner_id: String,
    project_alias: String,
    infrastructure_retries: i64,
    candidate_commit: String,
    gate_manifest_sha256: String,
    verification_sha256: String,
    source_identity: Vec<Value>,
    admitted: bool,
}

impl BoundPostfixVerificationAuthority {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn admit(
        inner: BoundPreparationRetryAuthority,
        owner_id: String,
        project_alias: String,
        infrastructure_retries: i64,
        candidate_commit: String,
        gate_manifest_sha256: String,
        verification_sha256: String,
        source_identity: Vec<Value>,
    ) -> Self {
        Self {
            inner,
            owner_id,
            project_alias,
            infrastructure_retries,
            candidate_commit,
            gate_manifest_sha256,
            verification_sha256,
            source_identity,
            admitted: true,
        }
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn project_alias(&self) -> &str {
        &self.project_alias
    }

    /// The task binding plus the owner binding (the adapter
    /// additionally scopes every query by its own store
    /// owner, Python's authority.store check).
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if !self.admitted {
            return Err(crate::workflow::denied());
        }
        self.inner.validate(task, kind)?;
        if text(task, "owner_id") != self.owner_id
            || text(task, "project_alias") != self.project_alias
        {
            return Err(crate::workflow::denied());
        }
        Ok(())
    }

    pub fn validate_review_decision(
        &self,
        decision: ReviewDecision,
        review_id: Uuid,
    ) -> Result<(), WorkError> {
        self.inner.validate_review_decision(decision, review_id)
    }

    /// validate_append over pre-fetched rows: the review must
    /// be the exact bound exhausted review - local handoff
    /// under infrastructure_retries_exhausted, the SOURCE
    /// identity, both counters at 20, the bound candidate and
    /// gate manifest, the verification digest - and the
    /// latest review of its task. (No failed-CI witness: the
    /// bound review's checks never ran.)
    pub fn validate_append_rows(
        &self,
        task: &Value,
        review: &Value,
        max_review_no: Option<i64>,
    ) -> Result<(), WorkError> {
        self.validate(task, "code")?;
        self.validate_review_decision(
            ReviewDecision::RetryInfrastructure,
            uuid_of(review, "review_id"),
        )?;
        if text(review, "phase") != "local"
            || text(review, "status") != "handoff"
            || text(review, "reason") != POSTFIX_REASON
            || source_identity_of(review) != self.source_identity
            || int_of(review, "infrastructure_retries") != 20
            || self.infrastructure_retries != 20
            || text(review, "candidate_commit") != self.candidate_commit
            || text(review, "gate_manifest_sha256") != self.gate_manifest_sha256
            || sha256_canonical(&review["verification"]) != self.verification_sha256
        {
            return Err(not_reviewable());
        }
        if max_review_no != Some(int_of(review, "review_no")) {
            return Err(not_reviewable());
        }
        Ok(())
    }
}

/// The operator-injected deployment/CI proof for the
/// post-fix exception (NativePostfixProof.acquire).
pub trait PostfixProofPort {
    fn acquire(
        &self,
        command: &NativeCiPostfix,
        task: &Value,
        review: &Value,
        workflow: &Value,
    ) -> Result<NativePostfixEvidence, WorkError>;
}

/// A held lock over one exhausted retry event (the private
/// ledger's FOR SHARE lock, held for the whole recovery).
pub trait PostfixEventLock {
    fn event_id(&self) -> Uuid;
    fn source_digest(&self) -> &str;
}

/// The private evidence ledger (NativePostfixLedger): binds
/// all twenty admissions to one exact workflow, latest
/// source review, failure digest and observation.
pub trait PostfixLedgerPort {
    fn acquire(
        &self,
        owner: &str,
        project: &str,
        workflow_id: Uuid,
        review_id: Uuid,
        event_id: Uuid,
    ) -> Result<Box<dyn PostfixEventLock>, WorkError>;
}

/// The operator-injected stopped-context proof for the
/// reprepare recovery (NativeCiStoppedProof.acquire): the
/// proof document, whose process_started must be false.
pub trait ReprepareProofPort {
    fn acquire(&self, task: &Value, review: &Value, workflow: &Value) -> Result<Value, WorkError>;
}

/// The escalated-workflow gate shared by both recoveries:
/// disabled, escalated under the bound reason, the task at
/// the expected revision in awaiting_review as an implement
/// workflow task with no workflow review or cancellation.
pub(super) fn workflow_gate(
    workflow: Option<Value>,
    task: &Value,
    expected_revision: i64,
    reason: &str,
) -> Result<Value, WorkError> {
    let gate_failed = match &workflow {
        None => true,
        Some(w) => {
            bool_of(w, "enabled")
                || text(w, "phase") != "escalated"
                || text(w, "escalation_reason") != reason
                || int_of(task, "revision") != expected_revision
                || text(task, "status") != "awaiting_review"
                || text(task, "mode") != "implement"
                || !bool_of(task, "workflow_required")
                || present(task, "workflow_review_id")
                || present(task, "cancelled_at")
        }
    };
    if gate_failed {
        return Err(not_reviewable());
    }
    Ok(workflow.unwrap())
}

/// The snapshot author recipe binding both recoveries
/// require of the task: the snapshot's author profile, the
/// pinned recipe document and its digest.
pub(super) fn author_recipe(
    flow: &WorkflowStore,
    tx: &mut dyn WorkflowTx,
    workflow: &Value,
    task: &Value,
) -> Result<(Value, PinnedRecipe), WorkError> {
    flow.current_policy(tx, workflow)?;
    let snapshot = flow.snapshot_of(workflow)?;
    let author = recipe(flow, &snapshot, "author_implement")?;
    if text(task, "agent_profile") != text(&snapshot, "author_profile")
        || task["pinned_recipe"] != author.to_dict()
        || text(task, "recipe_digest") != author.digest
    {
        return Err(mismatch());
    }
    Ok((snapshot, author))
}

/// The readiness gate: grant the role and prove a fresh
/// worker readiness row for its recipe.
pub(super) fn grant_and_ready(
    flow: &WorkflowStore,
    tx: &mut dyn WorkflowTx,
    workflow: &Value,
    snapshot: &Value,
    project: &str,
    selection: (&str, &str, &str),
) -> Result<(), WorkError> {
    let (role, mode, entry) = selection;
    let profile = text(snapshot, role);
    flow.grant(tx, workflow, profile, mode)?;
    let digests: Vec<String> = NATIVE_POLICY_DIGESTS
        .iter()
        .map(|d| d.to_string())
        .collect();
    let rows = tx.readiness(Some(&digests))?;
    let entry_recipe = recipe(flow, snapshot, entry)?;
    if !ready_for_recipe(&rows, project, profile, mode, &entry_recipe) {
        return Err(rejected(503, "unavailable"));
    }
    Ok(())
}

/// The review-decide request both recoveries issue under
/// their bound authority.
pub(super) fn decide_request(
    project: &str,
    task: &Value,
    review_id: Uuid,
    note: &str,
    idempotency_key: &str,
    owner: &str,
) -> ReviewDecideRequest {
    ReviewDecideRequest {
        project_alias: project.to_string(),
        task_id: uuid_of(task, "id"),
        expected_revision: int_of(task, "revision"),
        review_id,
        decision: ReviewDecision::RetryInfrastructure,
        agent_profile: None,
        note: note.to_string(),
        idempotency_key: idempotency_key.to_string(),
        findings: json!([]),
        verified_finding_ids: Vec::new(),
        recipe_digest: None,
        actor: operator_actor(owner),
    }
}

/// Clear the appended review's candidate binding exactly
/// as both recoveries do (each then verifies the post-
/// update row against its own successor contract).
pub(super) fn clear_review_fields(
    tx: &mut dyn WorkflowTx,
    new_review_id: Uuid,
) -> Result<(), WorkError> {
    tx.update_review_row(
        new_review_id,
        &json!({
            "candidate_commit": Value::Null,
            "gate_manifest_sha256": Value::Null,
            "verification": {},
            "owner_decision": Value::Null,
        }),
    )?;
    Ok(())
}

mod recovery;

pub use recovery::{NativeCiPostfixRecovery, NativeCiReprepareRecovery};

#[cfg(test)]
mod tests;
