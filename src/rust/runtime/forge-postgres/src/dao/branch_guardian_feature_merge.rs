//! Durable Stage 1 decisions and facts for admitted work items.

use super::{bind_internal_rls, valid_hex, PgGuardianStore};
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
                    &decision_id,
                    &decision.transition,
                    &decision.rule_id,
                    &decision.policy_version,
                    &decision.evidence_ref,
                    &decision.resolution,
                    &metadata,
                    &self.owner_id,
                    &self.project_alias,
                    &ready.work_item_id,
                    &ready.workspace.agent,
                    &ready.workspace.head_sha,
                    &ready.candidate_tree_sha,
                ],
            )? == 1
                || !tx
                    .query_rows(
                        "SELECT decision_id FROM forge_kernel.transition_block_decisions
                     WHERE decision_id = $1 AND owner_id = $2 AND project_alias = $3
                       AND work_item_id = $4 AND metadata = $5",
                        &[
                            &decision_id,
                            &self.owner_id,
                            &self.project_alias,
                            &ready.work_item_id,
                            &metadata,
                        ],
                    )?
                    .is_empty();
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

impl PgGuardianStore {
    /// Append the candidate's merged fact and enter Stage 2 in one transaction.
    /// Record the actual main revision separately from the verified feature tree.
    pub fn record_feature_merge(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
        policy_version: &str,
        main: &forge_work::branch_guardian::feature_merge::MergedMain,
    ) -> Result<(), GuardianError> {
        use forge_work::branch_guardian::routes::GUARDIAN_PRINCIPAL;

        if ready.validate().is_err()
            || event_id.is_nil()
            || ready.workspace.owner != self.owner_id
            || ready.workspace.project != self.project_alias
            || policy_version.is_empty()
            || !valid_hex(&main.previous_oid, 40)
            || !valid_hex(&main.revision.oid, 40)
            || !valid_hex(&main.revision.tree, 40)
            || main.previous_oid == main.revision.oid
        {
            return Err(GuardianError::InvalidEvent);
        }

        let locator = format!("pull/{}", ready.pr_number);
        let metadata = json!({
            "event_id": event_id,
            "lease": ready.workspace.lease,
            "policy_version": policy_version,
            "unit_test_run": ready.unit_test_run,
            "component_test_report": ready.component_test_report,
            "previous_main_oid": main.previous_oid,
            "main_commit_oid": main.revision.oid,
            "main_tree_sha": main.revision.tree,
        });
        let mut recorded = false;
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            bind_internal_rls(tx, &self.owner_id)
                .map_err(|_| AdapterError::Unavailable("cannot scope Stage 1 merge".into()))?;
            let inserted = tx.execute_count(
                "INSERT INTO forge_kernel.stage_facts (
                     owner_id, project_alias, work_item_id, correlation_id,
                     candidate_commit_oid, candidate_tree_sha, stage_fact, actor_id,
                     evidence_ref, metadata
                 )
                 SELECT owner_id, project_alias, work_item_id, correlation_id,
                        candidate_commit_oid, candidate_tree_sha, 'merged', $1, $2, $3
                 FROM forge_kernel.work_items
                 WHERE owner_id = $4 AND project_alias = $5 AND work_item_id = $6
                   AND owner_agent = $7 AND candidate_commit_oid = $8 AND candidate_tree_sha = $9
                   AND work_state = 'stage1_verify' AND visibility_boundary = 'internal'
                 FOR UPDATE
                 ON CONFLICT (owner_id, project_alias, candidate_tree_sha, stage_fact) DO NOTHING",
                &[
                    &GUARDIAN_PRINCIPAL,
                    &locator,
                    &metadata,
                    &self.owner_id,
                    &self.project_alias,
                    &ready.work_item_id,
                    &ready.workspace.agent,
                    &ready.workspace.head_sha,
                    &ready.candidate_tree_sha,
                ],
            )?;
            if inserted == 0 {
                recorded = !tx
                    .query_rows(
                        "SELECT fact_id FROM forge_kernel.stage_facts
                     WHERE owner_id = $1 AND project_alias = $2 AND work_item_id = $3
                       AND candidate_commit_oid = $4 AND candidate_tree_sha = $5
                       AND stage_fact = 'merged' AND metadata = $6",
                        &[
                            &self.owner_id,
                            &self.project_alias,
                            &ready.work_item_id,
                            &ready.workspace.head_sha,
                            &ready.candidate_tree_sha,
                            &metadata,
                        ],
                    )?
                    .is_empty();
                return Ok(());
            }

            let advanced = tx.execute_count(
                "UPDATE forge_kernel.work_items
                 SET work_state = 'stage2_main', state_entered_at = pg_catalog.clock_timestamp(),
                     updated_at = pg_catalog.clock_timestamp(), version = version + 1
                 WHERE owner_id = $1 AND project_alias = $2 AND work_item_id = $3",
                &[&self.owner_id, &self.project_alias, &ready.work_item_id],
            )?;
            if advanced != 1 {
                return Err(AdapterError::Unavailable(
                    "cannot advance merged work item".into(),
                ));
            }
            recorded = true;
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        recorded.then_some(()).ok_or(GuardianError::InvalidEvent)
    }
}
