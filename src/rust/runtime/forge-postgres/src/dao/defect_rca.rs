//! RCA persistence and corrective work intake on the defect ledger.

use super::{bind_internal_rls, map_adapter_err, PgDefectDlqStore};
use crate::dao::work_queue::PgWorkQueueStore;
use crate::error::AdapterError;
use crate::io_client::{execute_transaction, TransactionMode};
use crate::tx::Tx;
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::dlq::{DefectRca, DlqError, QaRepairIntake};
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{EnqueuedWorkItem, WorkQueueRequest, WorkQueueResponse};
use serde_json::Value;
use uuid::Uuid;

impl PgDefectDlqStore {
    /// Record a completed analysis. Replays of the same RCA are idempotent.
    pub fn record_defect_rca(&self, rca: &DefectRca) -> Result<(), DlqError> {
        rca.validate()?;
        self.rca_transaction(|tx| {
            if rca.transition_block_decision_id.is_some() {
                let matches_evidence = tx
                    .query_rows(
                        "SELECT 1
                   FROM forge_kernel.transition_block_decisions b
                   JOIN forge_kernel.work_items w USING (work_item_id, owner_id, project_alias)
                  WHERE b.decision_id = $1 AND b.work_item_id = $2
                    AND b.owner_id = $3 AND b.project_alias = $4
                    AND w.candidate_tree_sha = $5
                    AND b.from_state = 'stage4_qa' AND b.block_kind = 'stage_failure'
                    AND NULLIF(btrim(b.evidence_ref), '') IS NOT NULL
                    AND NULLIF(btrim(b.resolution), '') IS NOT NULL",
                        &[
                            &rca.transition_block_decision_id,
                            &rca.work_item_id,
                            &self.owner_id,
                            &rca.project_alias,
                            &rca.candidate_tree_sha,
                        ],
                    )
                    .map_err(map_adapter_err)?;
                if matches_evidence.is_empty() {
                    return Err(DlqError::Invalid(
                        "missing Stage-4 failure decision for the affected candidate".into(),
                    ));
                }
            }
            insert_rca(tx, &self.owner_id, rca)
        })
    }

    pub fn get_defect_rca(&self, rca_id: Uuid) -> Result<Option<DefectRca>, DlqError> {
        self.rca_transaction(|tx| load_rca(tx, &self.owner_id, rca_id))
    }

    /// Persist the analysis before making a repair claimable. Retrying after a
    /// queue write failure reuses the RCA and the queue's idempotency key.
    pub fn enqueue_qa_repair(&self, intake: &QaRepairIntake) -> Result<EnqueuedWorkItem, DlqError> {
        let input = intake.backlog_input()?;
        self.record_defect_rca(&intake.rca)?;

        let queue = PgWorkQueueStore::with_transactions(
            self.owner_id.clone(),
            VisibilityBoundary::Internal,
            self.transactions.clone(),
        );
        let response = queue
            .execute(WorkQueueRequest::EnqueueBacklog(input.clone()))
            .map_err(|error| DlqError::Store(error.to_string()))?;
        let WorkQueueResponse::Enqueued(enqueued) = response else {
            return Err(DlqError::Contract(
                "unexpected QA repair enqueue response".into(),
            ));
        };
        if enqueued.item.metadata != input.metadata {
            return Err(DlqError::Invalid(
                "RCA already links to a different QA repair".into(),
            ));
        }
        Ok(enqueued)
    }

    fn rca_transaction<T>(
        &self,
        run: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, DlqError>,
    ) -> Result<T, DlqError> {
        let mut rejected = None;
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            bind_internal_rls(tx, &self.owner_id)
                .and_then(|()| run(tx))
                .map_err(|error| {
                    let rollback = AdapterError::OutcomeConflict(error.to_string());
                    rejected = Some(error);
                    rollback
                })
        })
        .map_err(|error| rejected.unwrap_or_else(|| map_adapter_err(error)))
    }
}

fn load_rca(tx: &mut Tx<'_, '_>, owner: &str, rca_id: Uuid) -> Result<Option<DefectRca>, DlqError> {
    let rows = tx
        .query_rows(
            "SELECT to_jsonb(r) || jsonb_build_object(
                    'what_failed', r.metadata->'what_failed',
                    'transition_block_decision_id', r.metadata->'transition_block_decision_id'
                )
           FROM forge_kernel.defect_rcas r
          WHERE owner_id = $1 AND rca_id = $2",
            &[&owner, &rca_id],
        )
        .map_err(map_adapter_err)?;
    rows.first()
        .map(|row| {
            let body: Value = row.get(0);
            let rca: DefectRca = serde_json::from_value(body)
                .map_err(|error| DlqError::Contract(error.to_string()))?;
            rca.validate()?;
            Ok(rca)
        })
        .transpose()
}

fn insert_rca(tx: &mut Tx<'_, '_>, owner: &str, rca: &DefectRca) -> Result<(), DlqError> {
    let record =
        serde_json::to_value(rca).map_err(|error| DlqError::Contract(error.to_string()))?;
    tx.execute_count(
        "INSERT INTO forge_kernel.defect_rcas (
            rca_id, owner_id, project_alias, work_item_id, defect_id, candidate_tree_sha,
            introduced_in, discovery_source, caught_at_stage, expected_catch_stage,
            defect_codes, escape_root_cause, stage_ratchet_test, evidence_artifact_sha256,
            created_by, metadata
         )
         SELECT r.rca_id, $2, r.project_alias, r.work_item_id, r.defect_id, r.candidate_tree_sha,
                r.introduced_in, r.discovery_source, r.caught_at_stage, r.expected_catch_stage,
                r.defect_codes, r.escape_root_cause, r.stage_ratchet_test, r.evidence_artifact_sha256,
                r.created_by, jsonb_build_object(
                    'what_failed', $1::jsonb->'what_failed',
                    'transition_block_decision_id', $1::jsonb->'transition_block_decision_id'
                )
           FROM jsonb_populate_record(NULL::forge_kernel.defect_rcas, $1::jsonb) r
          WHERE r.defect_id IS NULL OR EXISTS (
                SELECT 1 FROM forge_kernel.branch_defects d
                 WHERE d.defect_id = r.defect_id AND d.owner_id = $2
                   AND d.project_alias = r.project_alias
          )
         ON CONFLICT (rca_id) DO NOTHING",
        &[&record, &owner],
    ).map_err(map_adapter_err)?;
    match load_rca(tx, owner, rca.rca_id)? {
        Some(stored) if stored == *rca => Ok(()),
        Some(_) => Err(DlqError::Invalid(
            "RCA id already refers to a different analysis".into(),
        )),
        None => Err(DlqError::NotFound(
            "RCA or linked defect is outside the defect scope".into(),
        )),
    }
}
