//! Production PostgreSQL `IoClient` adapter (`PgGuardianStore`) implementing
//! `forge_work::branch_guardian::GuardianStorePort` over migration `0087`'s
//! `forge_kernel.branch_anchors` / `forge_kernel.branch_defects` and `0083`/`0084`
//! `forge_kernel.{orchestrations, artifacts, sub_events, outbox}` tables.
//!
//! Every transaction binds transaction-local internal RLS (`forge.kernel_owner`,
//! `forge.kernel_boundary = 'internal'`) and commits ledger state, terminal
//! sub-events, defect rows, and `forge_kernel.outbox` wakeups atomically in
//! one PostgreSQL transaction (matching `record_published_atomic`).

use crate::boot::native_transactions;
use crate::config::PgConfig;
use crate::io_client::{execute_transaction, DatabaseRow, TransactionClient, TransactionMode};
use crate::tx::Tx;
use forge_work::branch_guardian::dlq::DefectRecord;
use forge_work::branch_guardian::routes::GUARDIAN_PRINCIPAL;
use forge_work::branch_guardian::{
    BranchGuardianConfig, BranchPublished, GuardianError, OpenDefect, QualifyingReceipt,
    RefusalReason, Revision, Turn, VerificationOrder,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

#[path = "branch_guardian_settle.rs"]
mod settle;
use settle::decode_defect_for_guardian;

/// Snapshot of a `forge_kernel.branch_anchors` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchAnchorState {
    pub tier: String,
    pub ref_name: String,
    pub healthy: Revision,
    pub anchor_epoch: i64,
    pub active_turn_id: Option<Uuid>,
    pub active_candidate_oid: Option<String>,
    pub last_action: String,
}

fn tier_name(config: BranchGuardianConfig) -> &'static str {
    match config {
        BranchGuardianConfig::Main => "main",
        BranchGuardianConfig::Rc => "rc",
        BranchGuardianConfig::Release => "release",
    }
}

pub(super) fn bind_internal_rls(tx: &mut Tx<'_, '_>, owner_id: &str) -> Result<(), GuardianError> {
    tx.call_void(
        "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                pg_catalog.set_config('forge.kernel_boundary', 'internal', true)",
        &[&owner_id],
    )
    .map_err(|_| GuardianError::Port)
}

fn valid_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn decode_anchor(row: &DatabaseRow) -> Result<BranchAnchorState, GuardianError> {
    let tier: String = row
        .try_get("branch_tier")
        .map_err(|_| GuardianError::Contract)?;
    let ref_name: String = row
        .try_get("ref_name")
        .map_err(|_| GuardianError::Contract)?;
    let healthy_oid: String = row
        .try_get("healthy_oid")
        .map_err(|_| GuardianError::Contract)?;
    let healthy_tree: String = row
        .try_get("healthy_tree_sha")
        .map_err(|_| GuardianError::Contract)?;
    let anchor_epoch: i64 = row
        .try_get("anchor_epoch")
        .map_err(|_| GuardianError::Contract)?;
    let active_turn_id: Option<Uuid> = row
        .try_get("active_turn_id")
        .map_err(|_| GuardianError::Contract)?;
    let active_candidate_oid: Option<String> = row
        .try_get("active_candidate_oid")
        .map_err(|_| GuardianError::Contract)?;
    let last_action: String = row
        .try_get("last_action")
        .map_err(|_| GuardianError::Contract)?;
    Ok(BranchAnchorState {
        tier,
        ref_name,
        healthy: Revision {
            oid: healthy_oid,
            tree: healthy_tree,
        },
        anchor_epoch,
        active_turn_id,
        active_candidate_oid,
        last_action,
    })
}

pub(super) fn refusal_reason_str(reason: RefusalReason) -> &'static str {
    match reason {
        RefusalReason::NoQualifyingReceipt => "no_qualifying_receipt",
        RefusalReason::ReceiptMismatch => "receipt_mismatch",
    }
}

/// PostgreSQL-backed `GuardianStorePort` operating on migration `0087`'s
/// `forge_kernel.branch_anchors` and `forge_kernel.branch_defects` plus
/// `forge_kernel.{orchestrations, artifacts, sub_events, outbox}` under internal RLS.
#[derive(Clone)]
pub struct PgGuardianStore {
    owner_id: String,
    project_alias: String,
    transactions: Arc<dyn TransactionClient>,
}

impl PgGuardianStore {
    pub fn new(config: PgConfig, project_alias: impl Into<String>) -> Self {
        let owner_id = config.owner.clone();
        Self {
            owner_id,
            project_alias: project_alias.into(),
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
            transactions,
        }
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn project_alias(&self) -> &str {
        &self.project_alias
    }

    /// Idempotently seed a `forge_kernel.branch_anchors` row for `config`.
    pub fn initialize_anchor(
        &self,
        config: BranchGuardianConfig,
        healthy: &Revision,
    ) -> Result<(), GuardianError> {
        if !valid_hex(&healthy.oid, 40) || !valid_hex(&healthy.tree, 40) {
            return Err(GuardianError::Contract);
        }
        let owner = self.owner_id.clone();
        let project = self.project_alias.clone();
        let tier = tier_name(config);
        let ref_name = config.owned_ref();
        let oid = healthy.oid.clone();
        let tree = healthy.tree.clone();
        let mut outcome: Result<(), GuardianError> = Ok(());
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            if let Err(err) = bind_internal_rls(tx, &owner) {
                outcome = Err(err);
                return Ok(());
            }
            if tx
                .execute_count(
                    "INSERT INTO forge_kernel.branch_anchors ( \
                             owner_id, project_alias, branch_tier, ref_name, \
                             healthy_oid, healthy_tree_sha, last_action \
                         ) VALUES ($1, $2, $3, $4, $5, $6, 'initialized') \
                         ON CONFLICT (owner_id, project_alias, branch_tier) DO NOTHING",
                    &[&owner, &project, &tier, &ref_name, &oid, &tree],
                )
                .is_err()
            {
                outcome = Err(GuardianError::Port);
            }
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        outcome
    }

    /// Record an operator-approved baseline for the tier's current healthy revision.
    /// The anchor lock serializes seeding with claims and promotion settlement.
    pub fn seed_baseline_promotion(
        &self,
        config: BranchGuardianConfig,
        baseline_oid: &str,
    ) -> Result<(), GuardianError> {
        if !valid_hex(baseline_oid, 40) || baseline_oid.bytes().all(|byte| byte == b'0') {
            return Err(GuardianError::InvalidEvent);
        }
        let owner = self.owner_id.as_str();
        let project = self.project_alias.as_str();
        let tier = tier_name(config);
        let mut outcome = Ok(());
        let tx_result = execute_transaction(
            self.transactions.as_ref(),
            TransactionMode::Default,
            |tx| {
                outcome = (|| {
                    bind_internal_rls(tx, owner)?;
                    let rows = tx
                        .query_rows(
                            "SELECT healthy_tree_sha FROM forge_kernel.branch_anchors \
                      WHERE owner_id = $1 AND project_alias = $2 AND branch_tier = $3 \
                        AND healthy_oid = $4 FOR UPDATE",
                            &[&owner, &project, &tier, &baseline_oid],
                        )
                        .map_err(|_| GuardianError::Port)?;
                    let row = rows.first().ok_or(GuardianError::InvalidEvent)?;
                    let tree: String = row.get(0);
                    let scope = json!([owner, project, tier, baseline_oid]).to_string();
                    let id = Uuid::new_v5(&Uuid::NAMESPACE_OID, scope.as_bytes());
                    let event_id = Uuid::new_v5(&id, b"baseline_promotion");
                    let overview = json!({
                        "tier": tier,
                        "decision": "promoted",
                        "source": "operator_baseline",
                        "promoted_oid": baseline_oid,
                        "promoted_tree": tree,
                    });
                    let inserted = tx
                        .execute_count(
                            "INSERT INTO forge_kernel.orchestrations ( \
                             correlation_id, owner_id, project_alias, lifecycle_kind, \
                             visibility_boundary, current_stage, status, overview, completed_at \
                         ) SELECT $1, $2, $3, 'branch_guardian', 'internal', 'promoted', \
                                  'succeeded', $4, pg_catalog.clock_timestamp() \
                            WHERE NOT EXISTS ( \
                                SELECT 1 FROM forge_kernel.orchestrations old \
                                 WHERE old.owner_id = $2 AND old.project_alias = $3 \
                                   AND old.lifecycle_kind = 'branch_guardian' \
                                   AND old.current_stage = 'promoted' AND old.status = 'succeeded' \
                                   AND old.overview->>'tier' = $4::jsonb->>'tier' \
                                   AND old.overview->>'promoted_oid' = $4::jsonb->>'promoted_oid' \
                            ) ON CONFLICT (correlation_id) DO NOTHING",
                            &[&id, &owner, &project, &overview],
                        )
                        .map_err(|_| GuardianError::Port)?;
                    // The sub-event RLS policy must see the newly inserted parent.
                    if inserted == 1 {
                        tx.execute_count(
                            "INSERT INTO forge_kernel.sub_events ( \
                                 correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                                 actor_id, idempotency_key, payload \
                             ) VALUES ($1, 1, $2, 'starting', 'branch_guardian', \
                                       'baseline_promotion', $3, 'baseline_promotion', $4)",
                            &[&id, &event_id, &GUARDIAN_PRINCIPAL, &overview],
                        ).map_err(|_| GuardianError::Port)?;
                    }
                    Ok(())
                })();
                outcome.as_ref().map(|_| ()).map_err(|_| {
                    crate::error::AdapterError::Unavailable("baseline promotion failed".into())
                })
            },
        );
        outcome?;
        tx_result.map_err(|_| GuardianError::Port)
    }

    /// Read the current `forge_kernel.branch_anchors` state for `config`.
    pub fn read_anchor(
        &self,
        config: BranchGuardianConfig,
    ) -> Result<Option<BranchAnchorState>, GuardianError> {
        let owner = self.owner_id.clone();
        let project = self.project_alias.clone();
        let tier = tier_name(config);
        let mut outcome: Result<Option<BranchAnchorState>, GuardianError> = Ok(None);
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            if let Err(err) = bind_internal_rls(tx, &owner) {
                outcome = Err(err);
                return Ok(());
            }
            let rows = match tx.query_rows(
                "SELECT branch_tier, ref_name, healthy_oid, healthy_tree_sha, \
                            anchor_epoch, active_turn_id, active_candidate_oid, last_action \
                       FROM forge_kernel.branch_anchors \
                      WHERE owner_id = $1 AND project_alias = $2 AND branch_tier = $3",
                &[&owner, &project, &tier],
            ) {
                Ok(rows) => rows,
                Err(_) => {
                    outcome = Err(GuardianError::Port);
                    return Ok(());
                }
            };
            outcome = rows.first().map(decode_anchor).transpose();
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        outcome
    }

    /// Persist a content-addressed artifact under internal RLS and return its 64-hex SHA-256.
    pub fn store_artifact(&self, media_type: &str, body: &[u8]) -> Result<String, GuardianError> {
        if media_type.is_empty() || media_type.len() > 128 {
            return Err(GuardianError::Contract);
        }
        let byte_len = i32::try_from(body.len()).map_err(|_| GuardianError::Contract)?;
        let sha256 = format!("{:x}", Sha256::digest(body));
        let owner = self.owner_id.clone();
        let media = media_type.to_owned();
        let raw = body.to_vec();
        let digest = sha256.clone();
        let mut outcome: Result<(), GuardianError> = Ok(());
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            if let Err(err) = bind_internal_rls(tx, &owner) {
                outcome = Err(err);
                return Ok(());
            }
            if tx
                .execute_count(
                    "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
                         VALUES ($1, $2, $3, $4) ON CONFLICT (sha256) DO NOTHING",
                    &[&digest, &media, &byte_len, &raw],
                )
                .is_err()
            {
                outcome = Err(GuardianError::Port);
            }
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        outcome?;
        Ok(sha256)
    }

    /// Read a `forge_kernel.branch_defects` record by `defect_id`.
    pub fn read_defect(&self, defect_id: Uuid) -> Result<Option<DefectRecord>, GuardianError> {
        let owner = self.owner_id.clone();
        let mut outcome: Result<Option<DefectRecord>, GuardianError> = Ok(None);
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            if let Err(err) = bind_internal_rls(tx, &owner) {
                outcome = Err(err);
                return Ok(());
            }
            let rows = match tx.query_rows(
                "SELECT defect_id, owner_id, project_alias, guardian_turn_id, failed_tier, \
                            required_order, healthy_anchor_oid, healthy_tree_sha, culprit_oid, \
                            author_agent, source_branch, repro_target, failure_summary, \
                            failure_artifact_sha256, status, assigned_agent, lease_token, \
                            lease_expires_at, repair_attempts, max_attempts, no_progress_streak, \
                            last_attempt_tree_sha, resolved_by_oid, created_at \
                       FROM forge_kernel.branch_defects \
                      WHERE owner_id = $1 AND defect_id = $2",
                &[&owner, &defect_id],
            ) {
                Ok(rows) => rows,
                Err(_) => {
                    outcome = Err(GuardianError::Port);
                    return Ok(());
                }
            };
            outcome = rows.first().map(decode_defect_for_guardian).transpose();
            Ok(())
        })
        .map_err(|_| GuardianError::Port)?;
        outcome
    }

    pub(super) fn claim_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        config: BranchGuardianConfig,
        event: &BranchPublished,
    ) -> Result<Turn, GuardianError> {
        bind_internal_rls(tx, owner_id)?;
        let tier = tier_name(config);
        let anchor_rows = tx
            .query_rows(
                "SELECT branch_tier, ref_name, healthy_oid, healthy_tree_sha, \
                        anchor_epoch, active_turn_id, active_candidate_oid, last_action \
                   FROM forge_kernel.branch_anchors \
                  WHERE owner_id = $1 AND project_alias = $2 AND branch_tier = $3 \
                    FOR UPDATE",
                &[&owner_id, &project_alias, &tier],
            )
            .map_err(|_| GuardianError::Port)?;
        let Some(anchor_row) = anchor_rows.first() else {
            return Err(GuardianError::Contract);
        };
        let anchor = decode_anchor(anchor_row)?;
        if anchor.active_turn_id.is_some() {
            return Err(GuardianError::Port);
        }

        let (author, source_branch, defect_anchor, qualified, open_defect) =
            Self::resolve_claim_context_tx(tx, owner_id, project_alias, config, event)?;

        let turn_id = Uuid::new_v4();
        let overview = json!({
            "tier": tier,
            "repository": event.repository,
            "ref_name": event.ref_name,
            "before_oid": event.before_oid,
            "after_oid": event.after_oid,
            "healthy_oid": anchor.healthy.oid,
            "healthy_tree_sha": anchor.healthy.tree,
            "author": author,
            "source_branch": source_branch,
        });
        tx.execute_count(
            "INSERT INTO forge_kernel.orchestrations ( \
                 correlation_id, owner_id, project_alias, lifecycle_kind, \
                 visibility_boundary, current_stage, status, overview \
             ) VALUES ($1, $2, $3, 'branch_guardian', 'internal', 'claimed', 'blocked', $4)",
            &[&turn_id, &owner_id, &project_alias, &overview],
        )
        .map_err(|_| GuardianError::Port)?;

        let sub_event_id = Uuid::new_v4();
        let idempotency_key = format!("guardian-claim:{turn_id}");
        let claim_payload = json!({
            "tier": tier,
            "ref_name": event.ref_name,
            "before_oid": event.before_oid,
            "after_oid": event.after_oid,
            "healthy_oid": anchor.healthy.oid,
            "healthy_tree_sha": anchor.healthy.tree,
        });
        tx.execute_count(
            "INSERT INTO forge_kernel.sub_events ( \
                 correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                 actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
             ) VALUES ($1, 1, $2, 'starting', 'branch_guardian', 'turn_claimed', \
                       $3, $4, '{}'::uuid[], NULL, $5)",
            &[
                &turn_id,
                &sub_event_id,
                &GUARDIAN_PRINCIPAL,
                &idempotency_key,
                &claim_payload,
            ],
        )
        .map_err(|_| GuardianError::Port)?;

        let updated = tx
            .execute_count(
                "UPDATE forge_kernel.branch_anchors \
                    SET active_turn_id = $1, \
                        active_candidate_oid = $2, \
                        updated_at = pg_catalog.clock_timestamp() \
                  WHERE owner_id = $3 AND project_alias = $4 AND branch_tier = $5",
                &[&turn_id, &event.after_oid, &owner_id, &project_alias, &tier],
            )
            .map_err(|_| GuardianError::Port)?;
        if updated != 1 {
            return Err(GuardianError::Port);
        }

        Ok(Turn {
            id: turn_id,
            healthy: anchor.healthy,
            author,
            source_branch,
            defect_anchor,
            qualified,
            open_defect,
        })
    }

    #[allow(clippy::type_complexity)]
    fn resolve_claim_context_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        config: BranchGuardianConfig,
        event: &BranchPublished,
    ) -> Result<
        (
            String,
            Option<String>,
            Option<Revision>,
            Option<QualifyingReceipt>,
            Option<OpenDefect>,
        ),
        GuardianError,
    > {
        match config {
            BranchGuardianConfig::Main => {
                if let Some(agent) = event.ref_name.strip_prefix("refs/heads/feature/") {
                    let open_defect =
                        Self::lookup_open_defect_tx(tx, owner_id, project_alias, &event.ref_name)?;
                    Ok((
                        agent.to_owned(),
                        Some(event.ref_name.clone()),
                        None,
                        None,
                        open_defect,
                    ))
                } else if event.ref_name == "refs/heads/main" {
                    // Excise turn: bind the notice against the rc defect row keyed by culprit_oid.
                    let rows = tx
                        .query_rows(
                            "SELECT author_agent, source_branch, healthy_anchor_oid, healthy_tree_sha \
                               FROM forge_kernel.branch_defects \
                              WHERE owner_id = $1 \
                                AND project_alias = $2 \
                                AND failed_tier = 'rc' \
                                AND culprit_oid = $3 \
                              LIMIT 1",
                            &[&owner_id, &project_alias, &event.after_oid],
                        )
                        .map_err(|_| GuardianError::Port)?;
                    if let Some(row) = rows.first() {
                        let author: String = row.get(0);
                        let source_branch: String = row.get(1);
                        let oid: String = row.get(2);
                        let tree: String = row.get(3);
                        Ok((
                            author,
                            Some(source_branch),
                            Some(Revision { oid, tree }),
                            None,
                            None,
                        ))
                    } else {
                        Ok(("unclaimed".to_owned(), None, None, None, None))
                    }
                } else {
                    Err(GuardianError::InvalidEvent)
                }
            }
            BranchGuardianConfig::Rc => {
                let rows = tx
                    .query_rows(
                        "SELECT overview->>'author', overview->>'source_branch' \
                           FROM forge_kernel.orchestrations \
                          WHERE owner_id = $1 \
                            AND project_alias = $2 \
                            AND lifecycle_kind = 'branch_guardian' \
                            AND current_stage = 'promoted' \
                            AND status = 'succeeded' \
                            AND overview->>'tier' = 'main' \
                            AND overview->>'promoted_oid' = $3 \
                          ORDER BY updated_at DESC \
                          LIMIT 1",
                        &[&owner_id, &project_alias, &event.after_oid],
                    )
                    .map_err(|_| GuardianError::Port)?;
                if let Some(row) = rows.first() {
                    let author: Option<String> = row.get(0);
                    let source_branch: Option<String> = row.get(1);
                    Ok((
                        author.unwrap_or_else(|| "unclaimed".to_owned()),
                        source_branch,
                        None,
                        None,
                        None,
                    ))
                } else {
                    Ok(("unclaimed".to_owned(), None, None, None, None))
                }
            }
            BranchGuardianConfig::Release => {
                let rows = tx
                    .query_rows(
                        "SELECT correlation_id, overview->>'promoted_oid', overview->>'promoted_tree' \
                           FROM forge_kernel.orchestrations \
                          WHERE owner_id = $1 \
                            AND project_alias = $2 \
                            AND lifecycle_kind = 'branch_guardian' \
                            AND current_stage = 'promoted' \
                            AND status = 'succeeded' \
                            AND overview->>'tier' = 'rc' \
                            AND overview->>'promoted_oid' = $3 \
                          ORDER BY updated_at DESC \
                          LIMIT 1",
                        &[&owner_id, &project_alias, &event.after_oid],
                    )
                    .map_err(|_| GuardianError::Port)?;
                let qualified = match rows.first() {
                    Some(row) => {
                        let turn_id: Uuid = row.get(0);
                        let oid: Option<String> = row.get(1);
                        let tree: Option<String> = row.get(2);
                        match (oid, tree) {
                            (Some(oid), Some(tree))
                                if valid_hex(&oid, 40) && valid_hex(&tree, 40) =>
                            {
                                Some(QualifyingReceipt {
                                    turn_id,
                                    candidate: Revision { oid, tree },
                                })
                            }
                            _ => None,
                        }
                    }
                    None => None,
                };
                Ok(("unclaimed".to_owned(), None, None, qualified, None))
            }
        }
    }

    pub(super) fn lookup_open_defect_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        branch: &str,
    ) -> Result<Option<OpenDefect>, GuardianError> {
        let rows = tx
            .query_rows(
                "SELECT defect_id, required_order, repair_attempts, max_attempts, \
                        culprit_oid, repro_target \
                   FROM forge_kernel.branch_defects \
                  WHERE owner_id = $1 \
                    AND project_alias = $2 \
                    AND ( \
                        source_branch = $3 \
                        OR (status IN ('claimed', 'verifying_high_order') \
                            AND assigned_agent IS NOT NULL \
                            AND ('refs/heads/feature/' || assigned_agent) = $3) \
                    ) \
                    AND status IN ('open', 'claimed', 'verifying_high_order', 'unclaimed_pool') \
                  ORDER BY required_order DESC, created_at ASC, defect_id ASC \
                  LIMIT 1",
                &[&owner_id, &project_alias, &branch],
            )
            .map_err(|_| GuardianError::Port)?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let required_order_i16: i16 = row.get(1);
        let required_order = match required_order_i16 {
            2 => VerificationOrder::MainEmbeddedE2e,
            3 => VerificationOrder::RcExternalBrowserE2e,
            _ => return Err(GuardianError::Contract),
        };
        let repair_attempts: i16 = row.get(2);
        let max_attempts: i16 = row.get(3);
        Ok(Some(OpenDefect {
            defect_id: row.get(0),
            required_order,
            repair_attempts: u16::try_from(repair_attempts).map_err(|_| GuardianError::Contract)?,
            max_attempts: u16::try_from(max_attempts).map_err(|_| GuardianError::Contract)?,
            culprit_oid: row.get(4),
            repro_target: row.get(5),
        }))
    }
}

#[cfg(test)]
#[path = "branch_guardian_tests.rs"]
mod tests;

#[path = "branch_guardian_feature_merge.rs"]
mod feature_merge;
