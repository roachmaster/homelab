//! Durable Stage 1 decisions and facts for admitted work items.

use super::{bind_internal_rls, decode_anchor, valid_hex, PgGuardianStore};
use crate::error::AdapterError;
use crate::io_client::{execute_transaction, TransactionMode};
use forge_work::branch_guardian::feature_merge::{
    MergeAdmission, MergedMain, TransitionBlockDecision,
};
use forge_work::branch_guardian::{
    BranchGuardianConfig, BranchPublished, GuardianError, Revision, Turn,
};
use forge_work::event_delivery::WorkspacePrReady;
use forge_work::kernel::parse_frozen_feature_merge_policy;
use serde_json::json;
use uuid::Uuid;

impl PgGuardianStore {
    /// Bind the PR to the admitted workspace order and the policy frozen for
    /// this orchestration. A completed merge can be resumed after broker replay.
    pub fn admit_feature_merge(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
    ) -> Result<MergeAdmission, GuardianError> {
        let workspace = &ready.workspace;
        if ready.validate().is_err()
            || ready.clone().into_event().map(|event| event.event_id).ok() != Some(event_id)
            || workspace.owner != self.owner_id
            || workspace.project != self.project_alias
        {
            return Err(GuardianError::InvalidEvent);
        }

        let mut result = Err(GuardianError::InvalidEvent);
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            bind_internal_rls(tx, &self.owner_id)
                .map_err(|_| AdapterError::Unavailable("cannot scope Stage 1 admission".into()))?;
            let rows = tx.query_rows(
                "SELECT fp.policy_kind, fp.spec,
                        EXISTS (
                            SELECT 1 FROM forge_kernel.stage_facts fact
                            WHERE fact.work_item_id = wi.work_item_id
                              AND fact.stage_fact = 'merged'
                              AND fact.candidate_commit_oid = wi.candidate_commit_oid
                              AND fact.candidate_tree_sha = wi.candidate_tree_sha
                              AND fact.metadata->>'event_id' = $8
                              AND fact.metadata->>'lease' = $7::uuid::text
                              AND fact.evidence_ref = $9
                              AND fact.metadata->'unit_test_run' = $10
                              AND fact.metadata->'component_test_report' = $11
                        ) AS merged, wi.work_state = 'stage1_verify' AS pending
                 FROM forge_kernel.work_items wi
                 JOIN forge_kernel.work_claim_workspace_bindings claim
                   ON claim.work_item_id = wi.work_item_id
                  AND claim.owner_id = wi.owner_id
                  AND claim.project_alias = wi.project_alias
                  AND claim.visibility_boundary = wi.visibility_boundary
                 JOIN forge_kernel.orchestration_stage_policy_bindings binding
                   ON binding.correlation_id = wi.correlation_id
                  AND binding.root_policy_digest = wi.policy_digest
                  AND binding.policy_scope = 'stage1_feature_merge'
                 JOIN forge_kernel.frozen_policies fp
                   ON fp.policy_digest = binding.policy_digest
                  AND fp.policy_kind = binding.policy_scope
                 WHERE wi.owner_id = $1 AND wi.project_alias = $2 AND wi.work_item_id = $3
                   AND wi.owner_agent = $4 AND wi.candidate_commit_oid = $5
                   AND wi.candidate_tree_sha = $6 AND wi.visibility_boundary = 'internal'
                   AND claim.workspace_order_lease = $7 AND claim.writer_job_uid IS NOT NULL
                   AND claim.superseded_at IS NULL",
                &[
                    &self.owner_id,
                    &self.project_alias,
                    &ready.work_item_id,
                    &workspace.agent,
                    &workspace.head_sha,
                    &ready.candidate_tree_sha,
                    &workspace.lease,
                    &event_id.to_string(),
                    &format!("pull/{}", ready.pr_number),
                    &json!(ready.unit_test_run),
                    &json!(ready.component_test_report),
                ],
            )?;
            if let [row] = rows.as_slice() {
                if row.try_get::<_, bool>("merged")? {
                    result = Ok(MergeAdmission::Settled);
                } else if row.try_get::<_, bool>("pending")? {
                    let branch = format!("refs/heads/{}", workspace.branch);
                    let defect = Self::lookup_open_defect_tx(
                        tx,
                        &self.owner_id,
                        &self.project_alias,
                        &branch,
                    )
                    .map_err(|_| {
                        AdapterError::Unavailable("cannot scope Stage 1 defect policy".into())
                    })?;
                    if defect.is_some_and(|defect| defect.required_order.rank() > 2) {
                        return Ok(());
                    }
                    let kind: String = row.try_get("policy_kind")?;
                    let spec = row.try_get("spec")?;
                    result = parse_frozen_feature_merge_policy(&kind, &spec)
                        .map(MergeAdmission::Pending)
                        .map_err(|_| GuardianError::Contract);
                }
            }
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        result
    }

    /// An acknowledged Stage 1 merge may still need its Order-2 turn after
    /// a restart. Recover the actual base and candidate from the merged fact.
    pub fn pending_merged_main(
        &self,
        event_id: Uuid,
        ready: &WorkspacePrReady,
    ) -> Result<Option<MergedMain>, GuardianError> {
        let mut pending = None;
        let source_branch = format!("refs/heads/{}", ready.workspace.branch);
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            bind_internal_rls(tx, &self.owner_id)
                .map_err(|_| AdapterError::Unavailable("cannot scope merged main".into()))?;
            let rows = tx.query_rows(
                "SELECT metadata->>'previous_main_oid' AS previous_oid,
                        metadata->>'main_commit_oid' AS oid, metadata->>'main_tree_sha' AS tree
                 FROM forge_kernel.stage_facts fact
                 WHERE owner_id = $1 AND project_alias = $2 AND work_item_id = $3
                   AND stage_fact = 'merged' AND metadata->>'event_id' = $4
                   AND candidate_commit_oid = $5 AND candidate_tree_sha = $6
                   AND NOT EXISTS (
                       SELECT 1 FROM forge_kernel.orchestrations turn
                       WHERE turn.owner_id = fact.owner_id AND turn.project_alias = fact.project_alias
                         AND turn.lifecycle_kind = 'branch_guardian'
                         AND turn.overview->>'tier' = 'main'
                         AND turn.overview->>'ref_name' = $7
                         AND CASE turn.current_stage
                             WHEN 'quarantined' THEN turn.overview->>'culprit_oid'
                             WHEN 'promoted' THEN turn.overview->>'after_oid'
                             WHEN 'echo' THEN turn.overview->>'after_oid'
                         END = fact.metadata->>'main_commit_oid'
                   )",
                &[
                    &self.owner_id, &self.project_alias, &ready.work_item_id,
                    &event_id.to_string(), &ready.workspace.head_sha, &ready.candidate_tree_sha,
                    &source_branch,
                ],
            )?;
            if let Some(row) = rows.first() {
                pending = Some(MergedMain {
                    previous_oid: row.try_get("previous_oid")?,
                    revision: Revision { oid: row.try_get("oid")?, tree: row.try_get("tree")? },
                });
            }
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        Ok(pending)
    }

    /// Claim or resume the exact landed revision. Unrelated main turns retain
    /// the exclusive anchor, including on redelivery after a process restart.
    pub fn claim_landed_main(&self, source: &BranchPublished) -> Result<Turn, GuardianError> {
        let mut result = Err(GuardianError::Port);
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            bind_internal_rls(tx, &self.owner_id)
                .map_err(|_| AdapterError::Unavailable("cannot scope Order-2 turn".into()))?;
            let rows = tx.query_rows(
                "SELECT branch_tier, ref_name, healthy_oid, healthy_tree_sha,
                        anchor_epoch, active_turn_id, active_candidate_oid, last_action
                 FROM forge_kernel.branch_anchors
                 WHERE owner_id = $1 AND project_alias = $2 AND branch_tier = 'main'
                 FOR UPDATE",
                &[&self.owner_id, &self.project_alias],
            )?;
            let Some(row) = rows.first() else {
                return Ok(());
            };
            let Ok(anchor) = decode_anchor(row) else {
                return Ok(());
            };
            let Some(author) = source.ref_name.strip_prefix("refs/heads/feature/") else {
                return Ok(());
            };
            if anchor.healthy.oid != source.before_oid {
                return Ok(());
            }
            let open_defect = Self::lookup_open_defect_tx(
                tx,
                &self.owner_id,
                &self.project_alias,
                &source.ref_name,
            )
            .map_err(|_| AdapterError::Unavailable("cannot resolve Order-2 turn".into()))?;
            if open_defect
                .as_ref()
                .is_some_and(|defect| defect.required_order.rank() > 2)
            {
                return Ok(());
            }
            let Some(turn_id) = anchor.active_turn_id else {
                result = Ok(Self::claim_tx(
                    tx,
                    &self.owner_id,
                    &self.project_alias,
                    BranchGuardianConfig::Main,
                    source,
                )
                .map_err(|_| AdapterError::Unavailable("cannot claim Order-2 turn".into()))?);
                return Ok(());
            };
            if anchor.active_candidate_oid.as_deref() != Some(source.after_oid.as_str()) {
                return Ok(());
            }
            let rows = tx.query_rows(
                "SELECT correlation_id FROM forge_kernel.orchestrations
                 WHERE correlation_id = $1 AND owner_id = $2 AND project_alias = $3
                   AND lifecycle_kind = 'branch_guardian' AND current_stage = 'claimed'
                   AND overview->>'tier' = 'main' AND overview->>'repository' = $4
                   AND overview->>'ref_name' = $5 AND overview->>'before_oid' = $6
                   AND overview->>'after_oid' = $7",
                &[
                    &turn_id,
                    &self.owner_id,
                    &self.project_alias,
                    &source.repository,
                    &source.ref_name,
                    &source.before_oid,
                    &source.after_oid,
                ],
            )?;
            if !rows.is_empty() {
                result = Ok(Turn {
                    id: turn_id,
                    healthy: anchor.healthy,
                    author: author.to_owned(),
                    source_branch: Some(source.ref_name.clone()),
                    defect_anchor: None,
                    qualified: None,
                    open_defect,
                });
            }
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        result
    }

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
