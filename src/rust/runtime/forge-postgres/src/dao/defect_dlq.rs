//! Production PostgreSQL `IoClient` adapter (`PgDefectDlqStore`) for the
//! `defect.dlq.claim` and `defect.dlq.settle` front-door destinations and
//! Main-guardian `QuarantinePrecheck` ledger queries over migration `0087`'s
//! `forge_kernel.branch_defects` table.
//!
//! Every transaction binds transaction-local RLS GUCs (`forge.kernel_owner`,
//! `forge.kernel_boundary = 'internal'`) before touching `forge_kernel.*`.

use crate::boot::native_transactions;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{execute_transaction, DatabaseRow, TransactionClient, TransactionMode};
use crate::tx::Tx;
use chrono::{DateTime, Duration, TimeZone, Utc};
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::dlq::{
    compute_settle_transition, ClaimedDefect, DefectRecord, DefectStatus, DefectTier,
    DlqClaimRequest, DlqError, DlqRequest, DlqResponse, DlqSettleOutcome, DlqSettleReceipt,
    DlqSettleRequest,
};
use forge_work::branch_guardian::{Notification, OpenDefect};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

#[path = "defect_notices.rs"]
mod defect_notices;
#[path = "defect_rca.rs"]
mod defect_rca;

const DEFECT_COLUMNS: &str = "defect_id, owner_id, project_alias, guardian_turn_id, failed_tier, \
    required_order, healthy_anchor_oid, healthy_tree_sha, culprit_oid, author_agent, \
    source_branch, repro_target, failure_summary, failure_artifact_sha256, status, \
    assigned_agent, lease_token, lease_expires_at, repair_attempts, max_attempts, \
    no_progress_streak, last_attempt_tree_sha, resolved_by_oid, created_at";

pub type ClockMsFn = Arc<dyn Fn() -> i64 + Send + Sync>;

fn system_clock_ms() -> ClockMsFn {
    Arc::new(|| Utc::now().timestamp_millis())
}

fn ms_to_utc(ms: i64) -> Result<DateTime<Utc>, DlqError> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .ok_or_else(|| DlqError::Contract(format!("timestamp out of range: {ms}")))
}

fn map_adapter_err(err: AdapterError) -> DlqError {
    DlqError::Store(err.to_string())
}

fn bind_internal_rls(tx: &mut Tx<'_, '_>, owner_id: &str) -> Result<(), DlqError> {
    tx.call_void(
        "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                pg_catalog.set_config('forge.kernel_boundary', 'internal', true)",
        &[&owner_id],
    )
    .map_err(map_adapter_err)
}

fn decode_defect_row(row: &DatabaseRow) -> Result<DefectRecord, DlqError> {
    let failed_tier_raw: String = row.get(4);
    let failed_tier = DefectTier::parse(&failed_tier_raw).ok_or_else(|| {
        DlqError::Contract(format!("unsupported failed_tier '{failed_tier_raw}'"))
    })?;
    let required_order: i16 = row.get(5);
    if required_order != failed_tier.required_order_i16() {
        return Err(DlqError::Contract(format!(
            "branch_defects required_order {required_order} disagrees with failed_tier {failed_tier_raw}"
        )));
    }
    let status_raw: String = row.get(14);
    let status = DefectStatus::parse(&status_raw)
        .ok_or_else(|| DlqError::Contract(format!("unsupported defect status '{status_raw}'")))?;
    let lease_expires_at: Option<DateTime<Utc>> = row.get(17);
    let repair_attempts: i16 = row.get(18);
    let max_attempts: i16 = row.get(19);
    let no_progress_streak: i16 = row.get(20);
    let created_at: DateTime<Utc> = row.get(23);
    Ok(DefectRecord {
        defect_id: row.get(0),
        owner_id: row.get(1),
        project_alias: row.get(2),
        guardian_turn_id: row.get(3),
        failed_tier,
        healthy_anchor_oid: row.get(6),
        healthy_tree_sha: row.get(7),
        culprit_oid: row.get(8),
        author_agent: row.get(9),
        source_branch: row.get(10),
        repro_target: row.get(11),
        failure_summary: row.get(12),
        failure_artifact_sha256: row.get(13),
        status,
        assigned_agent: row.get(15),
        lease_token: row.get(16),
        lease_expires_at_unix_ms: lease_expires_at.map(|ts| ts.timestamp_millis()),
        repair_attempts: u16::try_from(repair_attempts)
            .map_err(|_| DlqError::Contract("negative repair_attempts".into()))?,
        max_attempts: u16::try_from(max_attempts)
            .map_err(|_| DlqError::Contract("negative max_attempts".into()))?,
        no_progress_streak: u16::try_from(no_progress_streak)
            .map_err(|_| DlqError::Contract("negative no_progress_streak".into()))?,
        last_attempt_tree_sha: row.get(21),
        resolved_by_oid: row.get(22),
        created_at_unix_ms: created_at.timestamp_millis(),
    })
}

/// PostgreSQL-backed `DlqStorePort` operating on migration `0087`'s
/// `forge_kernel.branch_defects` and `0083`'s `forge_kernel.{orchestrations,
/// sub_events, outbox}` tables under internal RLS.
#[derive(Clone)]
pub struct PgDefectDlqStore {
    owner_id: String,
    transactions: Arc<dyn TransactionClient>,
    clock: ClockMsFn,
}

impl PgDefectDlqStore {
    pub fn new(config: PgConfig) -> Self {
        Self::with_clock(config, system_clock_ms())
    }

    pub fn with_clock(config: PgConfig, clock: ClockMsFn) -> Self {
        let owner_id = config.owner.clone();
        Self {
            owner_id,
            transactions: native_transactions(config),
            clock,
        }
    }

    pub fn with_transactions(
        owner_id: impl Into<String>,
        transactions: Arc<dyn TransactionClient>,
    ) -> Self {
        Self::with_transactions_and_clock(owner_id, transactions, system_clock_ms())
    }

    pub fn with_transactions_and_clock(
        owner_id: impl Into<String>,
        transactions: Arc<dyn TransactionClient>,
        clock: ClockMsFn,
    ) -> Self {
        Self {
            owner_id: owner_id.into(),
            transactions,
            clock,
        }
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    /// Return the highest-order open `branch_defects` record gating
    /// `(project_alias, branch)` (either `source_branch` or an assigned peer
    /// agent's repair branch under `claimed`/`verifying_high_order`).
    pub fn open_elevated_defect(
        &self,
        project_alias: &str,
        branch: &str,
    ) -> Result<Option<OpenDefect>, DlqError> {
        self.open_defect(project_alias, Some(branch))
    }

    /// With no verified branch identity, conservatively check the whole project.
    pub(crate) fn open_defect(
        &self,
        project_alias: &str,
        branch: Option<&str>,
    ) -> Result<Option<OpenDefect>, DlqError> {
        let owner = self.owner_id.clone();
        let mut found: Result<Option<OpenDefect>, DlqError> = Ok(None);
        execute_transaction(
            self.transactions.as_ref(),
            TransactionMode::Default,
            |tx| {
                if let Err(err) = bind_internal_rls(tx, &owner) {
                    found = Err(err);
                    return Ok(());
                }
                let sql = format!(
                    "SELECT {DEFECT_COLUMNS} \
                       FROM forge_kernel.branch_defects \
                      WHERE owner_id = $1 \
                        AND project_alias = $2 \
                        AND ( \
                            $3::text IS NULL OR source_branch = $3 \
                            OR (status IN ('claimed', 'verifying_high_order') \
                                AND assigned_agent IS NOT NULL \
                                AND ('refs/heads/feature/' || assigned_agent) = $3) \
                        ) \
                        AND status IN ('open', 'claimed', 'verifying_high_order', 'unclaimed_pool') \
                      ORDER BY required_order DESC, created_at ASC, defect_id ASC \
                      LIMIT 1"
                );
                let rows = match tx.query_rows(&sql, &[&owner, &project_alias, &branch]) {
                    Ok(rows) => rows,
                    Err(err) => {
                        found = Err(map_adapter_err(err));
                        return Ok(());
                    }
                };
                found = match rows.first() {
                    Some(row) => decode_defect_row(row).map(|r| Some(r.to_open_defect())),
                    None => Ok(None),
                };
                Ok(())
            },
        )
        .map_err(map_adapter_err)?;
        found
    }

    /// Record a `QuarantinePrecheck` failure on `defect_id` without touching
    /// `refs/heads/main`, escalating to `unclaimed_pool` when budget is spent.
    pub fn record_precheck_failure(
        &self,
        defect_id: Uuid,
        candidate_tree_sha: Option<&str>,
    ) -> Result<DefectStatus, DlqError> {
        let owner = self.owner_id.clone();
        let candidate_tree = candidate_tree_sha.map(str::to_owned);
        let mut rejected = None;
        let result =
            execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
                let outcome = Self::record_precheck_failure_in_tx(
                    tx,
                    &owner,
                    defect_id,
                    candidate_tree.as_deref(),
                )
                .and_then(|(correlation, receipt)| {
                    let payload = json!({
                        "defect_id": defect_id,
                        "status": receipt.status.as_str(),
                        "repair_attempts": receipt.repair_attempts,
                        "no_progress_streak": receipt.no_progress_streak,
                    });
                    Self::append_event(
                        tx,
                        &owner,
                        correlation,
                        "precheck_failed",
                        forge_work::branch_guardian::routes::GUARDIAN_PRINCIPAL,
                        &format!("defect-precheck:{defect_id}"),
                        &payload,
                        receipt.notification.as_ref(),
                    )?;
                    Ok(receipt.status)
                });
                outcome.map_err(|error| {
                    let rollback = AdapterError::OutcomeConflict(error.to_string());
                    rejected = Some(error);
                    rollback
                })
            });
        result.map_err(|error| rejected.unwrap_or_else(|| map_adapter_err(error)))
    }

    /// Resolve a `branch_defects` row upon clean promotion on `main`.
    pub fn resolve_defect(&self, defect_id: Uuid, resolved_by_oid: &str) -> Result<(), DlqError> {
        let valid = resolved_by_oid.len() == 40
            && resolved_by_oid
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !valid {
            return Err(DlqError::Invalid("invalid resolved_by_oid".into()));
        }
        let owner = self.owner_id.clone();
        let oid = resolved_by_oid.to_owned();
        let mut outcome: Result<(), DlqError> = Ok(());
        execute_transaction(
            self.transactions.as_ref(),
            TransactionMode::Default,
            |tx| {
                if let Err(err) = bind_internal_rls(tx, &owner) {
                    outcome = Err(err);
                    return Ok(());
                }
                let updated = tx
                    .execute_count(
                        "UPDATE forge_kernel.branch_defects \
                            SET status = 'resolved', \
                                lease_token = NULL, \
                                lease_expires_at = NULL, \
                                resolved_by_oid = $1, \
                                resolved_at = pg_catalog.clock_timestamp(), \
                                updated_at = pg_catalog.clock_timestamp() \
                          WHERE owner_id = $2 \
                            AND defect_id = $3 \
                            AND status IN ('open', 'claimed', 'verifying_high_order', 'unclaimed_pool')",
                        &[&oid, &owner, &defect_id],
                    )
                    .map_err(map_adapter_err);
                outcome = match updated {
                    Ok(1) => Ok(()),
                    Ok(_) => Err(DlqError::NotFound("open defect not found for resolution".into())),
                    Err(err) => Err(err),
                };
                Ok(())
            },
        )
        .map_err(map_adapter_err)?;
        outcome
    }

    fn claim_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        req: &DlqClaimRequest,
        clock: &ClockMsFn,
    ) -> Result<Option<ClaimedDefect>, DlqError> {
        req.validate()?;
        bind_internal_rls(tx, owner_id)?;
        let now_utc = ms_to_utc(clock())?;
        let sql = format!(
            "SELECT {DEFECT_COLUMNS} \
               FROM forge_kernel.branch_defects \
              WHERE owner_id = $1 \
                AND ($2::text IS NULL OR project_alias = $2) \
                AND ($3::uuid IS NULL OR defect_id = $3) \
                AND ( \
                    (status = 'open' AND (assigned_agent = $4 OR (assigned_agent IS NULL AND author_agent = $4))) \
                    OR status = 'unclaimed_pool' \
                    OR (status = 'claimed' \
                        AND lease_expires_at <= $5 \
                        AND (author_agent = $4 \
                             OR assigned_agent = $4 \
                             OR assigned_agent <> author_agent \
                             OR repair_attempts >= max_attempts \
                             OR no_progress_streak >= 2)) \
                ) \
              ORDER BY \
                CASE WHEN status = 'open' THEN 0 WHEN status = 'claimed' THEN 1 ELSE 2 END, \
                created_at ASC, \
                defect_id ASC \
              LIMIT 1 \
                FOR UPDATE SKIP LOCKED"
        );
        let rows = tx
            .query_rows(
                &sql,
                &[
                    &owner_id,
                    &req.project_alias,
                    &req.defect_id,
                    &req.agent,
                    &now_utc,
                ],
            )
            .map_err(map_adapter_err)?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let record = decode_defect_row(row)?;
        let lease_token = Uuid::new_v4();
        let expires_utc = ms_to_utc(clock())? + Duration::seconds(i64::from(req.lease_ttl_secs));
        let affected = tx
            .execute_count(
                "UPDATE forge_kernel.branch_defects \
                    SET status = 'claimed', \
                        assigned_agent = $1, \
                        lease_token = $2, \
                        lease_expires_at = $3, \
                        updated_at = pg_catalog.clock_timestamp() \
                  WHERE owner_id = $4 AND defect_id = $5",
                &[
                    &req.agent,
                    &lease_token,
                    &expires_utc,
                    &owner_id,
                    &record.defect_id,
                ],
            )
            .map_err(map_adapter_err)?;
        if affected != 1 {
            return Err(DlqError::Store(
                "failed to persist defect claim lease".into(),
            ));
        }
        Ok(Some(ClaimedDefect {
            defect_id: record.defect_id,
            owner_id: record.owner_id,
            project_alias: record.project_alias,
            guardian_turn_id: record.guardian_turn_id,
            failed_tier: record.failed_tier,
            required_order: record.failed_tier.required_order(),
            healthy_anchor_oid: record.healthy_anchor_oid,
            healthy_tree_sha: record.healthy_tree_sha,
            culprit_oid: record.culprit_oid,
            author_agent: record.author_agent,
            source_branch: record.source_branch,
            repro_target: record.repro_target,
            failure_summary: record.failure_summary,
            failure_artifact_sha256: record.failure_artifact_sha256,
            assigned_agent: req.agent.clone(),
            lease_token,
            lease_expires_at_unix_ms: expires_utc.timestamp_millis(),
            repair_attempts: record.repair_attempts,
            max_attempts: record.max_attempts,
            no_progress_streak: record.no_progress_streak,
            last_attempt_tree_sha: record.last_attempt_tree_sha,
        }))
    }

    fn settle_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        req: &DlqSettleRequest,
        clock: &ClockMsFn,
    ) -> Result<DlqSettleReceipt, DlqError> {
        req.validate()?;
        bind_internal_rls(tx, owner_id)?;
        let select_sql = format!(
            "SELECT {DEFECT_COLUMNS} \
               FROM forge_kernel.branch_defects \
              WHERE owner_id = $1 AND defect_id = $2 \
                FOR UPDATE"
        );
        let rows = tx
            .query_rows(&select_sql, &[&owner_id, &req.defect_id])
            .map_err(map_adapter_err)?;
        let Some(row) = rows.first() else {
            return Err(DlqError::NotFound("defect not found".into()));
        };
        let existing = decode_defect_row(row)?;
        if existing.status != DefectStatus::Claimed
            || existing.assigned_agent.as_deref() != Some(req.agent.as_str())
            || existing.lease_token != Some(req.lease_token)
        {
            return Err(DlqError::LeaseMismatch(
                "defect lease token or assigned agent does not match".into(),
            ));
        }
        if existing
            .lease_expires_at_unix_ms
            .is_none_or(|exp| exp <= clock())
        {
            return Err(DlqError::LeaseExpired("defect lease has expired".into()));
        }
        let receipt = compute_settle_transition(&existing, &req.outcome)?;
        let next_status = receipt.status.as_str();
        let next_attempts = i16::try_from(receipt.repair_attempts)
            .map_err(|_| DlqError::Contract("repair_attempts overflow".into()))?;
        let next_no_progress = i16::try_from(receipt.no_progress_streak)
            .map_err(|_| DlqError::Contract("no_progress_streak overflow".into()))?;
        let updated = tx
            .execute_count(
                "UPDATE forge_kernel.branch_defects \
                    SET status = $1, \
                        assigned_agent = $2, \
                        lease_token = NULL, \
                        lease_expires_at = NULL, \
                        repair_attempts = $3, \
                        no_progress_streak = $4, \
                        last_attempt_tree_sha = $5, \
                        updated_at = pg_catalog.clock_timestamp() \
                  WHERE owner_id = $6 AND defect_id = $7",
                &[
                    &next_status,
                    &receipt.assigned_agent,
                    &next_attempts,
                    &next_no_progress,
                    &receipt.last_attempt_tree_sha,
                    &owner_id,
                    &req.defect_id,
                ],
            )
            .map_err(map_adapter_err)?;
        if updated != 1 {
            return Err(DlqError::Store(
                "failed to update branch_defects row".into(),
            ));
        }

        let (node_name, summary_text) = match &req.outcome {
            DlqSettleOutcome::RepairSubmitted { summary, .. } => {
                ("repair_submitted", summary.as_deref().unwrap_or(""))
            }
            DlqSettleOutcome::AttemptFailed { summary, .. } => ("attempt_failed", summary.as_str()),
            DlqSettleOutcome::EscalateBudgetSpent { summary, .. } => {
                ("escalate_budget_spent", summary.as_str())
            }
        };
        let actor_id = format!("forge_coding_worker:{}", req.agent);
        let idempotency_key = format!("defect-dlq:{}:{}", req.defect_id, req.lease_token);
        let sub_payload = json!({
            "defect_id": req.defect_id.to_string(),
            "agent": req.agent,
            "status": next_status,
            "repair_attempts": receipt.repair_attempts,
            "no_progress_streak": receipt.no_progress_streak,
            "repair_commit_oid": receipt.repair_commit_oid,
            "last_attempt_tree_sha": receipt.last_attempt_tree_sha,
            "summary": summary_text,
        });
        Self::append_event(
            tx,
            owner_id,
            existing.guardian_turn_id,
            node_name,
            &actor_id,
            &idempotency_key,
            &sub_payload,
            receipt.notification.as_ref(),
        )?;
        Ok(receipt)
    }

    #[allow(clippy::too_many_arguments)]
    fn append_event(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        correlation: Uuid,
        node_name: &str,
        actor_id: &str,
        event_key: &str,
        sub_payload: &Value,
        notification: Option<&Notification>,
    ) -> Result<(), DlqError> {
        // Append an immutable kernel sub-event on the defect's guardian turn
        // recording the repair commit or escalation, plus any atomic outbox wakeup.
        let seq_rows = tx
            .query_rows(
                "UPDATE forge_kernel.orchestrations \
                    SET last_seq = last_seq + 1, \
                        version = version + 1, \
                        updated_at = pg_catalog.clock_timestamp() \
                  WHERE owner_id = $1 AND correlation_id = $2 \
                  RETURNING last_seq",
                &[&owner_id, &correlation],
            )
            .map_err(map_adapter_err)?;
        let Some(seq_row) = seq_rows.first() else {
            return Err(DlqError::Store(
                "guardian orchestration row missing for branch_defect".into(),
            ));
        };
        let next_seq: i64 = seq_row.get(0);
        let sub_event_id = Uuid::new_v4();
        let idempotency_key = format!("{event_key}:{next_seq}");
        tx.execute_count(
            "INSERT INTO forge_kernel.sub_events ( \
                 correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                 actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
             ) VALUES ($1, $2, $3, 'stage', 'defect_dlq', $4, $5, $6, '{}'::uuid[], NULL, $7)",
            &[
                &correlation,
                &next_seq,
                &sub_event_id,
                &node_name,
                &actor_id,
                &idempotency_key,
                &sub_payload,
            ],
        )
        .map_err(map_adapter_err)?;

        if let Some(notice) = notification {
            let outbox_payload: Value = serde_json::from_slice(&notice.payload)
                .map_err(|_| DlqError::Contract("invalid defect notification JSON".into()))?;
            let stream_name = notice.stream;
            tx.execute_count(
                "INSERT INTO forge_kernel.outbox ( \
                     owner_id, correlation_id, sub_event_id, stream_name, subject, payload \
                 ) VALUES ($1, $2, $3, $4, $5, $6)",
                &[
                    &owner_id,
                    &correlation,
                    &sub_event_id,
                    &stream_name,
                    &notice.subject,
                    &outbox_payload,
                ],
            )
            .map_err(map_adapter_err)?;
        }
        Ok(())
    }

    pub(crate) fn record_precheck_failure_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        defect_id: Uuid,
        candidate_tree_sha: Option<&str>,
    ) -> Result<(Uuid, DlqSettleReceipt), DlqError> {
        bind_internal_rls(tx, owner_id)?;
        let select_sql = format!(
            "SELECT {DEFECT_COLUMNS} \
               FROM forge_kernel.branch_defects \
              WHERE owner_id = $1 AND defect_id = $2 \
                FOR UPDATE"
        );
        let rows = tx
            .query_rows(&select_sql, &[&owner_id, &defect_id])
            .map_err(map_adapter_err)?;
        let Some(row) = rows.first() else {
            return Err(DlqError::NotFound("defect not found".into()));
        };
        let existing = decode_defect_row(row)?;
        if !existing.status.is_quarantine_open() {
            return Err(DlqError::NotFound(
                "open defect not found for precheck failure".into(),
            ));
        }
        let next_attempts = existing.repair_attempts.saturating_add(1);
        let (next_no_progress, next_tree) = match candidate_tree_sha {
            Some(tree) if existing.last_attempt_tree_sha.as_deref() == Some(tree) => (
                existing.no_progress_streak.saturating_add(1).min(2),
                Some(tree.to_owned()),
            ),
            Some(tree) => (0, Some(tree.to_owned())),
            None => (
                existing.no_progress_streak,
                existing.last_attempt_tree_sha.clone(),
            ),
        };
        let exhausted = next_attempts >= existing.max_attempts || next_no_progress >= 2;
        let (next_status, next_assigned): (DefectStatus, Option<String>) = if exhausted {
            (DefectStatus::UnclaimedPool, None)
        } else {
            (DefectStatus::Open, None)
        };
        let next_status_str = next_status.as_str();
        let next_attempts_i16 = i16::try_from(next_attempts)
            .map_err(|_| DlqError::Contract("repair_attempts overflow".into()))?;
        let next_no_progress_i16 = i16::try_from(next_no_progress)
            .map_err(|_| DlqError::Contract("no_progress_streak overflow".into()))?;
        tx.execute_count(
            "UPDATE forge_kernel.branch_defects \
                SET status = $1, \
                    assigned_agent = $2, \
                    lease_token = NULL, \
                    lease_expires_at = NULL, \
                    repair_attempts = $3, \
                    no_progress_streak = $4, \
                    last_attempt_tree_sha = $5, \
                    updated_at = pg_catalog.clock_timestamp() \
              WHERE owner_id = $6 AND defect_id = $7",
            &[
                &next_status_str,
                &next_assigned,
                &next_attempts_i16,
                &next_no_progress_i16,
                &next_tree,
                &owner_id,
                &defect_id,
            ],
        )
        .map_err(map_adapter_err)?;
        let notification = forge_work::branch_guardian::dlq::build_defect_notification(
            defect_id,
            existing.failed_tier,
            if exhausted {
                "unclaimed"
            } else {
                &existing.author_agent
            },
            &existing.culprit_oid,
            &existing.healthy_anchor_oid,
            &existing.source_branch,
            &existing.repro_target,
            &existing.failure_artifact_sha256,
            existing.max_attempts.saturating_sub(next_attempts),
        )?;
        Ok((
            existing.guardian_turn_id,
            DlqSettleReceipt {
                defect_id,
                status: next_status,
                assigned_agent: next_assigned,
                repair_attempts: next_attempts,
                max_attempts: existing.max_attempts,
                no_progress_streak: next_no_progress,
                last_attempt_tree_sha: next_tree,
                repair_commit_oid: None,
                notification: Some(notification),
            },
        ))
    }
}

impl IoClient for PgDefectDlqStore {
    type Request = DlqRequest;
    type Response = DlqResponse;
    type Error = DlqError;

    fn execute(&self, request: DlqRequest) -> Result<DlqResponse, DlqError> {
        let owner = self.owner_id.clone();
        let mut rejected = None;
        let result =
            execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
                let outcome = match &request {
                    DlqRequest::Claim(req) => {
                        Self::claim_tx(tx, &owner, req, &self.clock).map(DlqResponse::Claimed)
                    }
                    DlqRequest::Settle(req) => {
                        Self::settle_tx(tx, &owner, req, &self.clock).map(DlqResponse::Settled)
                    }
                };
                outcome.map_err(|error| {
                    let rollback = AdapterError::OutcomeConflict(error.to_string());
                    rejected = Some(error);
                    rollback
                })
            });
        result.map_err(|error| rejected.unwrap_or_else(|| map_adapter_err(error)))
    }
}

#[cfg(test)]
#[path = "defect_dlq_tests.rs"]
mod tests;
