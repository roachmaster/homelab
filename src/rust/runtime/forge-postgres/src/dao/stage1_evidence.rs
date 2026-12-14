//! Production PostgreSQL Stage-1 evidence append and guardian-side resolver DAOs
//! (`PgStage1EvidenceStore`) over migration `0092_stage1_evidence_authority.sql`.

use super::kernel_store::PgKernelStore;
use super::kernel_store_rows::{map_adapter_err, ms_to_utc};
use crate::boot::native_transactions;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{execute_transaction, DatabaseRow, TransactionClient, TransactionMode};
use crate::tx::Tx;
use forge_work::branch_guardian::feature_merge::{
    EvidenceResolver, FeatureMergePolicy, ResolvedArtifact,
};
use forge_work::branch_guardian::GuardianError;
use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady};
use forge_work::kernel::{
    evaluate_transition, parse_frozen_feature_merge_policy, ArtifactBlob, CommittedEvent,
    KernelError, OrchestrationHead, OutboxWakeup, Stage1EvidenceAppendInput, Stage1EvidenceReceipt,
    Stage1EvidenceRule, TransitionAction, TransitionCommand, VisibilityBoundary,
    MAX_STAGE1_REPORT_BYTES,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

pub const APPEND_STAGE1_EVIDENCE_SQL: &str =
    "SELECT next_version, next_seq, verifier_principal, verifier_db_role, frozen_policy_digest \
       FROM forge_kernel.append_stage1_evidence( \
           $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19 \
       )";

pub const RESOLVE_STAGE1_EVIDENCE_SQL: &str =
    "SELECT authenticated_verifier, authenticated_db_role, policy_digest, policy_version, \
            evidence_rule, suite, execution_profile, sub_event_id, correlation_id, body \
       FROM forge_kernel.resolve_stage1_evidence($1, $2, $3, $4, $5, $6, $7)";

pub const RESOLVE_STAGE1_EVIDENCE_FOR_ORCHESTRATION_SQL: &str =
    "SELECT authenticated_verifier, authenticated_db_role, policy_digest, policy_version, \
            evidence_rule, suite, execution_profile, sub_event_id, correlation_id, body \
       FROM forge_kernel.resolve_stage1_evidence_for_orchestration($1, $2, $3, $4, $5, $6)";

pub const LOAD_FROZEN_POLICY_SQL: &str =
    "SELECT policy_kind, spec FROM forge_kernel.frozen_policies WHERE policy_digest = $1";

fn valid_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn decode_resolved_artifact(
    row: &DatabaseRow,
    expected_sha256: &str,
) -> Result<Option<ResolvedArtifact>, KernelError> {
    let col = |e: crate::io_client::ColumnError| KernelError::Store(e.to_string());
    let authenticated_verifier: String = row.try_get("authenticated_verifier").map_err(col)?;
    let body: Vec<u8> = row.try_get("body").map_err(col)?;
    if authenticated_verifier.trim().is_empty()
        || body.is_empty()
        || body.len() > MAX_STAGE1_REPORT_BYTES
        || format!("{:x}", Sha256::digest(&body)) != expected_sha256
    {
        return Ok(None);
    }
    Ok(Some(ResolvedArtifact {
        authenticated_verifier,
        body,
    }))
}

/// Execute `forge_kernel.append_stage1_evidence(...)` inside an already-RLS-bound
/// PostgreSQL transaction `tx`.
pub(crate) fn append_stage1_evidence_tx(
    tx: &mut Tx<'_, '_>,
    input: &Stage1EvidenceAppendInput,
) -> Result<Stage1EvidenceReceipt, KernelError> {
    input.validate()?;
    let now_dt = ms_to_utc(input.now_unix_ms)?;
    let evidence_rule = input.evidence_rule.as_str();
    let rows = tx
        .query_rows(
            APPEND_STAGE1_EVIDENCE_SQL,
            &[
                &input.correlation_id,
                &input.expected_version,
                &input.expected_last_seq,
                &input.sub_event_id,
                &input.node_name,
                &input.claimed_actor_id,
                &input.idempotency_key,
                &input.causation_ids,
                &input.stage,
                &input.locator,
                &evidence_rule,
                &input.suite,
                &input.execution_profile,
                &input.policy_version,
                &input.candidate_tree_sha,
                &input.artifact.sha256,
                &input.artifact.media_type,
                &input.artifact.body,
                &now_dt,
            ],
        )
        .map_err(map_adapter_err)?;
    let row = rows.first().ok_or_else(|| {
        KernelError::Store("forge_kernel.append_stage1_evidence returned zero rows".into())
    })?;
    let col = |e: crate::io_client::ColumnError| KernelError::Store(e.to_string());
    Ok(Stage1EvidenceReceipt {
        correlation_id: input.correlation_id,
        version: row.try_get("next_version").map_err(col)?,
        seq: row.try_get("next_seq").map_err(col)?,
        sub_event_id: input.sub_event_id,
        authenticated_principal: row.try_get("verifier_principal").map_err(col)?,
        authenticated_db_role: row.try_get("verifier_db_role").map_err(col)?,
        policy_digest: row.try_get("frozen_policy_digest").map_err(col)?,
        artifact_sha256: input.artifact.sha256.clone(),
    })
}

/// Execute `TransitionAction::RecordStageOneEvidence` inside a `PgKernelStore`
/// transaction strictly through `forge_kernel.append_stage1_evidence(...)`
/// (never raw `sub_events` INSERT, never silent idempotency replay).
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_stage1_evidence_transition_tx(
    tx: &mut Tx<'_, '_>,
    current: &OrchestrationHead,
    correlation_id: Uuid,
    expected_version: i64,
    expected_last_seq: i64,
    command: TransitionCommand,
    artifact: Option<ArtifactBlob>,
    wakeup: Option<OutboxWakeup>,
    now_unix_ms: i64,
) -> Result<CommittedEvent, KernelError> {
    let TransitionAction::RecordStageOneEvidence {
        stage,
        locator,
        evidence_rule,
        suite,
        execution_profile,
        policy_version,
        candidate_tree_sha,
    } = &command.action
    else {
        return Err(KernelError::Validation(
            "expected RecordStageOneEvidence transition action".into(),
        ));
    };
    let art = artifact.ok_or_else(|| {
        KernelError::Validation(
            "Stage-1 evidence transition requires matching artifact bytes".into(),
        )
    })?;
    let rule = Stage1EvidenceRule::parse(evidence_rule)?;
    let input = Stage1EvidenceAppendInput {
        correlation_id,
        expected_version,
        expected_last_seq,
        sub_event_id: command.sub_event_id,
        node_name: command.node_name.clone(),
        claimed_actor_id: Some(command.actor_id.clone()),
        idempotency_key: command.idempotency_key.clone(),
        causation_ids: command.causation_ids.clone(),
        stage: stage.clone(),
        locator: locator.clone(),
        evidence_rule: rule,
        suite: suite.clone(),
        execution_profile: execution_profile.clone(),
        policy_version: policy_version.clone(),
        candidate_tree_sha: candidate_tree_sha.clone(),
        artifact: art,
        now_unix_ms,
    };
    let receipt = append_stage1_evidence_tx(tx, &input)?;
    let mut auth_command = command;
    auth_command.actor_id = receipt.authenticated_principal;
    let (mut next_head, mut event) = evaluate_transition(current, &auth_command, now_unix_ms)?;
    next_head.version = receipt.version;
    next_head.last_seq = receipt.seq;
    event.seq = receipt.seq;
    if let Some(w) = &wakeup {
        PgKernelStore::insert_outbox_tx(
            tx,
            &next_head.owner_id,
            correlation_id,
            event.sub_event_id,
            w,
            now_unix_ms,
        )?;
    }
    Ok(CommittedEvent {
        head: next_head,
        event,
        replayed: false,
    })
}

/// PostgreSQL adapter for authenticated Stage-1 evidence append (dedicated verifier role)
/// and guardian-side authenticated resolution (`EvidenceResolver`).
#[derive(Clone)]
pub struct PgStage1EvidenceStore {
    owner_id: String,
    project_alias: String,
    visibility_boundary: VisibilityBoundary,
    transactions: Arc<dyn TransactionClient>,
}

impl PgStage1EvidenceStore {
    pub fn new(config: PgConfig, project_alias: impl Into<String>) -> Self {
        let owner_id = config.owner.clone();
        Self {
            owner_id,
            project_alias: project_alias.into(),
            visibility_boundary: VisibilityBoundary::Internal,
            transactions: native_transactions(config),
        }
    }

    pub fn with_transactions(
        owner_id: impl Into<String>,
        project_alias: impl Into<String>,
        transactions: Arc<dyn TransactionClient>,
    ) -> Self {
        Self {
            owner_id: owner_id.into(),
            project_alias: project_alias.into(),
            visibility_boundary: VisibilityBoundary::Internal,
            transactions,
        }
    }

    pub const fn with_boundary(mut self, visibility_boundary: VisibilityBoundary) -> Self {
        self.visibility_boundary = visibility_boundary;
        self
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn project_alias(&self) -> &str {
        &self.project_alias
    }

    pub const fn visibility_boundary(&self) -> VisibilityBoundary {
        self.visibility_boundary
    }

    fn run_tx<T>(
        &self,
        body: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, KernelError>,
    ) -> Result<T, KernelError> {
        let owner = self.owner_id.clone();
        let boundary = self.visibility_boundary;
        let mut domain_error: Option<KernelError> = None;
        let outcome =
            execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
                if let Err(kerr) = PgKernelStore::bind_rls_scope_tx(tx, &owner, boundary) {
                    let msg = kerr.to_string();
                    domain_error = Some(kerr);
                    return Err(AdapterError::OutcomeConflict(msg));
                }
                match body(tx) {
                    Ok(val) => Ok(val),
                    Err(kerr) => {
                        let msg = kerr.to_string();
                        domain_error = Some(kerr);
                        Err(AdapterError::OutcomeConflict(msg))
                    }
                }
            });
        if let Some(kerr) = domain_error {
            return Err(kerr);
        }
        outcome.map_err(map_adapter_err)
    }

    /// Append one Stage-1 evidence sub-event and attestation authenticated strictly by the
    /// PostgreSQL session role (`session_user`). Any rejection rolls back with zero partial state.
    pub fn append_evidence(
        &self,
        input: &Stage1EvidenceAppendInput,
    ) -> Result<Stage1EvidenceReceipt, KernelError> {
        input.validate()?;
        self.append_evidence_checked(input, Ok)
    }

    /// Check the authoritative receipt inside the transaction before committing.
    pub fn append_evidence_checked<T>(
        &self,
        input: &Stage1EvidenceAppendInput,
        check: impl FnOnce(Stage1EvidenceReceipt) -> Result<T, KernelError>,
    ) -> Result<T, KernelError> {
        self.run_tx(|tx| check(append_stage1_evidence_tx(tx, input)?))
    }

    /// Load and strictly decode a frozen `stage1_feature_merge` policy from `forge_kernel.frozen_policies`.
    pub fn load_frozen_feature_merge_policy(
        &self,
        policy_digest: &str,
    ) -> Result<Option<FeatureMergePolicy>, KernelError> {
        if !valid_hex(policy_digest, 64) {
            return Err(KernelError::Validation(format!(
                "invalid policy_digest `{policy_digest}`"
            )));
        }
        let digest = policy_digest.to_string();
        self.run_tx(|tx| {
            let rows = tx
                .query_rows(LOAD_FROZEN_POLICY_SQL, &[&digest])
                .map_err(map_adapter_err)?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            let col = |e: crate::io_client::ColumnError| KernelError::Store(e.to_string());
            let policy_kind: String = row.try_get("policy_kind").map_err(col)?;
            let spec: Value = row.try_get("spec").map_err(col)?;
            parse_frozen_feature_merge_policy(&policy_kind, &spec).map(Some)
        })
    }

    /// Resolve one Stage-1 evidence artifact bound directly to an orchestration `correlation_id`,
    /// verifying attestation, sub-event, active session binding, active principal + grant,
    /// artifact digest, and frozen policy entitlement.
    pub fn resolve_for_orchestration(
        &self,
        correlation_id: Uuid,
        candidate_tree_sha: &str,
        reference: &StageOneArtifactRef,
    ) -> Result<Option<ResolvedArtifact>, KernelError> {
        if correlation_id.is_nil()
            || !valid_hex(candidate_tree_sha, 40)
            || reference.locator.is_empty()
            || reference.locator.len() > 512
            || !reference.locator.bytes().all(|b| b.is_ascii_graphic())
            || !valid_hex(&reference.sha256, 64)
        {
            return Err(KernelError::Validation(
                "invalid Stage-1 evidence resolution parameters".into(),
            ));
        }
        let owner = self.owner_id.clone();
        let project = self.project_alias.clone();
        let tree = candidate_tree_sha.to_string();
        let locator = reference.locator.clone();
        let sha = reference.sha256.clone();
        self.run_tx(|tx| {
            let rows = tx
                .query_rows(
                    RESOLVE_STAGE1_EVIDENCE_FOR_ORCHESTRATION_SQL,
                    &[&owner, &project, &correlation_id, &tree, &locator, &sha],
                )
                .map_err(map_adapter_err)?;
            match rows.first() {
                None => Ok(None),
                Some(row) => decode_resolved_artifact(row, &sha),
            }
        })
    }
}

impl EvidenceResolver for PgStage1EvidenceStore {
    fn resolve(
        &self,
        ready: &WorkspacePrReady,
        reference: &StageOneArtifactRef,
    ) -> Result<Option<ResolvedArtifact>, GuardianError> {
        if ready.validate().is_err()
            || ready.workspace.owner != self.owner_id
            || ready.workspace.project != self.project_alias
            || reference.locator.is_empty()
            || reference.locator.len() > 512
            || !reference.locator.bytes().all(|b| b.is_ascii_graphic())
            || !valid_hex(&reference.sha256, 64)
        {
            return Err(GuardianError::InvalidEvent);
        }
        let owner = self.owner_id.clone();
        let project = self.project_alias.clone();
        let work_item_id = ready.work_item_id;
        let agent = ready.workspace.agent.clone();
        let tree = ready.candidate_tree_sha.clone();
        let locator = reference.locator.clone();
        let sha = reference.sha256.clone();
        self.run_tx(|tx| {
            let rows = tx
                .query_rows(
                    RESOLVE_STAGE1_EVIDENCE_SQL,
                    &[
                        &owner,
                        &project,
                        &work_item_id,
                        &agent,
                        &tree,
                        &locator,
                        &sha,
                    ],
                )
                .map_err(map_adapter_err)?;
            match rows.first() {
                None => Ok(None),
                Some(row) => decode_resolved_artifact(row, &sha),
            }
        })
        .map_err(|_| GuardianError::Port)
    }
}
