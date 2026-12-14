//! Translates a verifier report into the PostgreSQL Stage-1 append contract.

use forge_ci_common::stage1_evidence::{
    AppendStage1Evidence, Stage1AppendError, Stage1AppendReceipt, Stage1EvidenceAppend,
    Stage1EvidenceRule,
};
use forge_postgres::stage1_append::{
    ArtifactBlob, KernelError, Stage1EvidenceAppendInput, Stage1EvidenceRule as PgRule,
};
use forge_postgres::{PgConfig, PgStage1EvidenceStore};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub struct PgStage1EvidenceAppend {
    store: PgStage1EvidenceStore,
}

impl PgStage1EvidenceAppend {
    pub fn new(config: PgConfig) -> Self {
        // The append resolves project and entitlements from the orchestration.
        // The DAO's project selector applies only to guardian-side reads.
        Self {
            store: PgStage1EvidenceStore::new(config, ""),
        }
    }
}

impl Stage1EvidenceAppend for PgStage1EvidenceAppend {
    fn append(
        &self,
        command: &AppendStage1Evidence,
    ) -> Result<Stage1AppendReceipt, Stage1AppendError> {
        let binding = &command.binding;
        let report = &command.report;
        if binding.candidate_tree_sha != report.candidate_tree_sha
            || binding.policy_version != report.policy_version
        {
            return Err(Stage1AppendError::BindingMismatch);
        }
        let parse_uuid =
            |value: &str| Uuid::parse_str(value).map_err(|_| Stage1AppendError::BindingMismatch);
        let body = serde_json::to_vec(report).map_err(|_| Stage1AppendError::Transport)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Stage1AppendError::Transport)?;
        let input = Stage1EvidenceAppendInput {
            correlation_id: parse_uuid(&binding.orchestration_correlation_id)?,
            expected_version: binding.expected_version,
            expected_last_seq: binding.expected_last_seq,
            sub_event_id: parse_uuid(&command.sub_event_id)?,
            node_name: "forge-ci-service".into(),
            claimed_actor_id: None,
            idempotency_key: command.idempotency_key.clone(),
            causation_ids: Vec::new(),
            stage: "stage1_verify".into(),
            locator: command.locator.clone(),
            evidence_rule: match command.rule {
                Stage1EvidenceRule::UnitTestRun => PgRule::UnitTestRun,
                Stage1EvidenceRule::ComponentTestReport => PgRule::ComponentTestReport,
            },
            suite: report.suite.clone(),
            execution_profile: report.execution_profile.clone(),
            policy_version: binding.policy_version.clone(),
            candidate_tree_sha: binding.candidate_tree_sha.clone(),
            artifact: ArtifactBlob::from_bytes("application/json", body).map_err(map_error)?,
            now_unix_ms: i64::try_from(now.as_millis())
                .map_err(|_| Stage1AppendError::Transport)?,
        };

        self.store
            .append_evidence_checked(&input, |receipt| {
                if receipt.policy_digest.trim().is_empty() {
                    return Err(KernelError::Store("missing frozen policy digest".into()));
                }
                if binding
                    .expected_policy_digest
                    .as_ref()
                    .is_some_and(|expected| *expected != receipt.policy_digest)
                {
                    return Err(KernelError::Validation(
                        "frozen policy digest mismatch".into(),
                    ));
                }
                Ok(Stage1AppendReceipt {
                    version: receipt.version,
                    seq: receipt.seq,
                    authenticated_verifier: receipt.authenticated_principal,
                    artifact_sha256: receipt.artifact_sha256,
                    frozen_policy_digest: receipt.policy_digest,
                })
            })
            .map_err(map_error)
    }
}

fn map_error(error: KernelError) -> Stage1AppendError {
    match error {
        KernelError::Unauthorized(_) => Stage1AppendError::Authentication,
        KernelError::Validation(_) => Stage1AppendError::BindingMismatch,
        KernelError::Conflict(message) if message.starts_with("replayed Stage-1 evidence") => {
            Stage1AppendError::DuplicateDelivery
        }
        KernelError::Conflict(message)
            if message.starts_with("stale CAS")
                || message.starts_with("concurrent CAS")
                || message.contains("is already terminal") =>
        {
            Stage1AppendError::HeadConflict
        }
        _ => Stage1AppendError::Transport,
    }
}
