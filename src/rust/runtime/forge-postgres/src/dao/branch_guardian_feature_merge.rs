//! Durable Stage 1 denials scoped to the admitted work item and candidate.

use super::{bind_internal_rls, PgGuardianStore};
use crate::error::AdapterError;
use crate::io_client::{execute_transaction, TransactionMode};
use forge_work::branch_guardian::feature_merge::TransitionBlockDecision;
use forge_work::branch_guardian::GuardianError;
use forge_work::event_delivery::WorkspacePrReady;
use serde_json::json;
use uuid::Uuid;

impl PgGuardianStore {
    /// A delivery retry may encounter the same decision. Persist at most one
    /// copy of that decision and refuse writes for a superseded assignment.
    pub fn record_feature_merge_block(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
        decision: &TransitionBlockDecision,
    ) -> Result<(), GuardianError> {
        if ready.validate().is_err()
            || event_id.is_nil()
            || ready.workspace.owner != self.owner_id
            || ready.workspace.project != self.project_alias
        {
            return Err(GuardianError::InvalidEvent);
        }
        let identity = json!([
            self.owner_id,
            self.project_alias,
            ready.work_item_id,
            decision.transition,
            decision.rule_id,
            decision.policy_version,
            decision.evidence_ref,
            decision.resolution,
        ]);
        let decision_id = Uuid::new_v5(&event_id, identity.to_string().as_bytes());
        let metadata = json!({
            "event_id": event_id.to_string(),
            "lease": ready.workspace.lease.to_string(),
            "pr_number": ready.pr_number,
            "candidate_head_sha": ready.workspace.head_sha,
            "candidate_tree_sha": ready.candidate_tree_sha,
        });
        let mut recorded = false;
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            bind_internal_rls(tx, &self.owner_id)
                .map_err(|_| AdapterError::Unavailable("cannot scope Stage 1 denial".into()))?;
            recorded = tx.execute_count(
                "INSERT INTO forge_kernel.transition_block_decisions (
                     decision_id, owner_id, project_alias, work_item_id, correlation_id,
                     transition, from_state, to_state, block_kind, rule_id,
                     policy_version, evidence_ref, resolution, metadata
                 )
                 SELECT $1, owner_id, project_alias, work_item_id, correlation_id,
                        $2, 'stage1_verify', 'stage2_main', 'stage_failure', $3, $4, $5, $6, $7
                 FROM forge_kernel.work_items
                 WHERE owner_id = $8 AND project_alias = $9 AND work_item_id = $10
                   AND owner_agent = $11 AND candidate_commit_oid = $12 AND candidate_tree_sha = $13
                   AND work_state = 'stage1_verify' AND visibility_boundary = 'internal'
                 FOR UPDATE
                 ON CONFLICT (decision_id) DO NOTHING",
                &[
                    &decision_id, &decision.transition, &decision.rule_id, &decision.policy_version,
                    &decision.evidence_ref, &decision.resolution, &metadata, &self.owner_id,
                    &self.project_alias, &ready.work_item_id, &ready.workspace.agent,
                    &ready.workspace.head_sha, &ready.candidate_tree_sha,
                ],
            )? == 1
                || !tx.query_rows(
                    "SELECT decision_id FROM forge_kernel.transition_block_decisions
                     WHERE decision_id = $1 AND owner_id = $2 AND project_alias = $3
                       AND work_item_id = $4 AND metadata = $5",
                    &[&decision_id, &self.owner_id, &self.project_alias, &ready.work_item_id, &metadata],
                )?.is_empty();
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        if recorded {
            Ok(())
        } else {
            Err(GuardianError::InvalidEvent)
        }
    }
}
