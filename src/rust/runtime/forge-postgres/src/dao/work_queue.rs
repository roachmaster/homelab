//! Production PostgreSQL `IoClient` adapter (`PgWorkQueueStore`) for the mechanical
//! `WorkState` queue over migrations `0090` + `0091` (`forge_kernel.*`).

use super::work_queue_rows::{
    decode_block_decision, decode_claim_workspace_binding, decode_defect_escape, decode_dependency,
    decode_dora_metrics, decode_open_block_summary, decode_stage_fact, decode_toc_gate_dwell,
    decode_toc_gate_summary, decode_toc_wip_aging, decode_work_item, map_adapter_err, ms_to_utc,
};
use crate::boot::native_transactions;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{execute_transaction, TransactionClient, TransactionMode};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{
    required_stage_facts_for_advance, validate_terminal_closure, AdvanceStageInput,
    BacklogEnqueueInput, ClaimWorkInput, ClaimedWorkItem, DoraMetricsQuery, DoraMetricsView,
    EnqueuedWorkItem, ExplicitDependencySpec, IntakeKind, OpenBlockDecisionInput,
    PacketSettleIntakeInput, RecordStageFactInput, ResolveBlockDecisionInput, StageFact,
    StageFactRecord, TerminalOutcome, TerminalSettleInput, TocAuthorizationGateSummaryView,
    TocTelemetryQuery, TocTelemetryView, TransitionBlockDecision, WorkItemKind, WorkItemRecord,
    WorkQueueError, WorkQueueRequest, WorkQueueResponse, WorkState,
};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

pub(crate) const WORK_ITEM_COLUMNS: &str = "work_item_id, owner_id, project_alias, \
    visibility_boundary, correlation_id, parent_work_item_id, work_key, work_kind, title, \
    work_state, terminal_outcome, candidate_tree_sha, candidate_commit_oid, owner_agent, \
    policy_digest, base_rank, enqueued_at_claim_seq, required_capability, claimed_by, \
    claimed_at, lease_token, lease_expires_at, touched_files, intake_kind, idempotency_key, \
    version, state_entered_at, created_at, updated_at, settled_at, metadata";

const STAGE_FACT_COLUMNS: &str = "fact_id, owner_id, project_alias, visibility_boundary, \
    candidate_tree_sha, candidate_commit_oid, work_item_id, stage_fact, actor_id, evidence_ref, \
    artifact_sha256, correlation_id, metadata, recorded_at";

const BLOCK_DECISION_COLUMNS: &str = "decision_id, owner_id, project_alias, visibility_boundary, \
    work_item_id, correlation_id, transition, from_state, to_state, block_kind, rule_id, \
    policy_version, evidence_ref, resolution, blocked_at, resolved_at, resolved_by, metadata";

const CLAIM_WORKSPACE_BINDING_COLUMNS: &str = "claim_id, owner_id, project_alias, \
    visibility_boundary, work_item_id, claimed_by, workspace_order_lease, writer_job_uid, \
    claimed_at";

/// Canonical pure-SQL claim query using virtual-round aging and `FOR UPDATE OF wi SKIP LOCKED`.
///
/// Parameters:
/// - `$1`: `owner_id` (`text`)
/// - `$2`: `project_alias` (`text`)
/// - `$3`: `current_claim_seq` (`bigint`)
/// - `$4`: `principal_id` (`text`)
/// - `$5`: `now` (`timestamptz`)
/// - `$6`: `visibility_boundary` (`text`)
pub const CLAIM_NEXT_WORK_ITEM_SQL: &str = "\
SELECT wi.work_item_id, \
       wi.version, \
       (wi.base_rank::bigint - (GREATEST(0::bigint, $3::bigint - wi.enqueued_at_claim_seq) / 3)) AS dynamic_rank \
  FROM forge_kernel.work_items wi \
 WHERE wi.owner_id = $1 \
   AND wi.project_alias = $2 \
   AND wi.work_state = 'queued' \
   AND EXISTS ( \
       SELECT 1 \
         FROM forge_kernel.principals p \
         JOIN forge_kernel.capability_grants g \
           ON g.principal_id = p.principal_id \
        WHERE p.principal_id = $4 \
          AND p.owner_id = $1 \
          AND p.active = true \
          AND g.owner_id = $1 \
          AND g.project_alias = $2 \
          AND g.capability = wi.required_capability \
          AND g.revoked_at IS NULL \
          AND (g.expires_at IS NULL OR g.expires_at > $5) \
          AND ($6 = 'internal' OR (p.visibility_boundary = 'external' AND g.visibility_boundary = 'external')) \
   ) \
   AND NOT EXISTS ( \
       SELECT 1 \
         FROM forge_kernel.work_dependency_satisfaction_v dep \
        WHERE dep.owner_id = wi.owner_id \
          AND dep.project_alias = wi.project_alias \
          AND dep.work_item_id = wi.work_item_id \
          AND NOT dep.satisfied \
   ) \
   AND NOT EXISTS ( \
       SELECT 1 \
         FROM forge_kernel.transition_block_decisions tbd \
        WHERE tbd.owner_id = wi.owner_id \
          AND tbd.project_alias = wi.project_alias \
          AND tbd.work_item_id = wi.work_item_id \
          AND tbd.resolved_at IS NULL \
   ) \
 ORDER BY (wi.base_rank::bigint - (GREATEST(0::bigint, $3::bigint - wi.enqueued_at_claim_seq) / 3)) ASC, \
          wi.enqueued_at_claim_seq ASC, \
          wi.created_at ASC, \
          wi.work_item_id ASC \
 LIMIT 1 \
 FOR UPDATE OF wi SKIP LOCKED";

impl super::worker::WorkspaceReservation for Tx<'_, '_> {
    fn reserve_workspace(
        &mut self,
        owner: &str,
        claim: &super::worker::Claim,
    ) -> Result<(), AdapterError> {
        let project = &claim.project_alias;
        let Some(order) = super::workspace_jobs::active_claim_order(self, owner, project)? else {
            return Ok(());
        };
        let correlation_id =
            Uuid::parse_str(&claim.task_id).map_err(|e| AdapterError::Protocol(e.to_string()))?;
        let expiry = super::kernel_dual_write_worker::read_attempt_lease_expiry_tx(
            self,
            claim.attempt_id,
            claim.attempt_token,
        )?;
        let token = claim.attempt_token;
        let agent = &order.assignment.scope.agent;
        let principal = "forge_coding_worker";
        let now = Utc::now();
        let boundary = VisibilityBoundary::Internal;
        super::kernel_store::PgKernelStore::bind_rls_scope_tx(self, owner, boundary)
            .map_err(super::kernel_dual_write_worker::to_adapter_err)?;
        let items = self.query_rows(
            "SELECT work_item_id, visibility_boundary FROM forge_kernel.work_items
              WHERE owner_id = $1 AND project_alias = $2 AND correlation_id = $3
                AND work_state IN ('queued', 'in_progress')
              ORDER BY work_item_id LIMIT 2 FOR UPDATE",
            &[&owner, project, &correlation_id],
        )?;
        let [item] = items.as_slice() else {
            return Err(AdapterError::OutcomeConflict(format!(
                "coding claim {correlation_id} requires exactly one correlated work item; found {}",
                items.len()
            )));
        };
        let item_id: Uuid = item
            .try_get("work_item_id")
            .map_err(|e| AdapterError::Protocol(e.to_string()))?;
        let item_boundary: String = item
            .try_get("visibility_boundary")
            .map_err(|e| AdapterError::Protocol(e.to_string()))?;
        let seq = PgWorkQueueStore::ensure_and_read_claim_seq_tx(self, owner, project, boundary)
            .map_err(|e| AdapterError::OutcomeConflict(e.to_string()))?;
        let claim_sql = CLAIM_NEXT_WORK_ITEM_SQL.replace(
            "wi.work_state = 'queued'",
            "wi.work_item_id = $7 AND (wi.work_state = 'queued' OR
             (wi.work_state = 'in_progress' AND wi.lease_expires_at <= $5))
             AND (wi.owner_agent IS NULL OR wi.owner_agent = $8)",
        );
        let eligible = self.query_rows(
            &claim_sql,
            &[
                &owner,
                project,
                &seq,
                &principal,
                &now,
                &boundary.as_str(),
                &item_id,
                agent,
            ],
        )?;
        if eligible.is_empty() {
            return Err(AdapterError::OutcomeConflict(format!(
                "work item {item_id} is ineligible for the coding claim"
            )));
        }
        self.execute_count(
            "UPDATE forge_kernel.work_items
                SET work_state = 'in_progress', owner_agent = $2, claimed_by = $3,
                    claimed_at = $4, lease_token = $5, lease_expires_at = $6,
                    state_entered_at = $4, updated_at = $4, version = version + 1
              WHERE work_item_id = $1",
            &[&item_id, agent, &principal, &now, &token, &expiry],
        )?;
        supersede_workspace_reservation(self, order.lease, now)?;
        self.execute_count(
            "INSERT INTO forge_kernel.work_claim_workspace_bindings
                 (claim_id, owner_id, project_alias, visibility_boundary, work_item_id,
                  claimed_by, workspace_order_lease, claimed_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
            &[
                &token,
                &owner,
                project,
                &item_boundary,
                &item_id,
                &principal,
                &order.lease,
                &now,
            ],
        )?;
        self.execute_count(
            "UPDATE forge_kernel.project_claim_sequences
                SET claim_seq = claim_seq + 1, updated_at = $3
              WHERE owner_id = $1 AND project_alias = $2",
            &[&owner, project, &now],
        )?;
        Ok(())
    }
}

fn supersede_workspace_reservation(
    tx: &mut Tx<'_, '_>,
    order_lease: Uuid,
    now: DateTime<Utc>,
) -> Result<(), AdapterError> {
    tx.execute_count(
        "UPDATE forge_kernel.work_claim_workspace_bindings b
            SET superseded_at = $2
          WHERE b.workspace_order_lease = $1 AND b.superseded_at IS NULL
            AND b.writer_job_uid IS NULL
            AND NOT EXISTS (
                SELECT 1 FROM forge_kernel.work_items wi
                 WHERE wi.work_item_id = b.work_item_id
                   AND wi.lease_token = b.claim_id
                   AND wi.work_state = 'in_progress' AND wi.lease_expires_at > $2
            )",
        &[&order_lease, &now],
    )?;
    Ok(())
}

/// PostgreSQL `IoClient` adapter for the mechanical `WorkState` queue.
#[derive(Clone)]
pub struct PgWorkQueueStore {
    owner_id: String,
    visibility_boundary: VisibilityBoundary,
    transactions: Arc<dyn TransactionClient>,
}

impl PgWorkQueueStore {
    pub fn new(config: PgConfig, visibility_boundary: VisibilityBoundary) -> Self {
        let owner_id = config.owner.clone();
        Self {
            owner_id,
            visibility_boundary,
            transactions: native_transactions(config),
        }
    }

    pub fn with_transactions(
        owner_id: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
        transactions: Arc<dyn TransactionClient>,
    ) -> Self {
        Self {
            owner_id: owner_id.into(),
            visibility_boundary,
            transactions,
        }
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub const fn visibility_boundary(&self) -> VisibilityBoundary {
        self.visibility_boundary
    }

    fn bind_rls_scope_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
    ) -> Result<(), WorkQueueError> {
        let boundary = visibility_boundary.as_str();
        tx.call_void(
            "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                    pg_catalog.set_config('forge.kernel_boundary', $2, true)",
            &[&owner_id, &boundary],
        )
        .map_err(map_adapter_err)
    }

    fn run_tx<T>(
        &self,
        mode: TransactionMode,
        body: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, WorkQueueError>,
    ) -> Result<T, WorkQueueError> {
        let owner = self.owner_id.clone();
        let boundary = self.visibility_boundary;
        let mut domain_error: Option<WorkQueueError> = None;
        let outcome = execute_transaction(self.transactions.as_ref(), mode, |tx| {
            if let Err(err) = Self::bind_rls_scope_tx(tx, &owner, boundary) {
                let msg = err.to_string();
                domain_error = Some(err);
                return Err(AdapterError::OutcomeConflict(msg));
            }
            match body(tx) {
                Ok(val) => Ok(val),
                Err(err) => {
                    let msg = err.to_string();
                    domain_error = Some(err);
                    Err(AdapterError::OutcomeConflict(msg))
                }
            }
        });
        if let Some(err) = domain_error {
            return Err(err);
        }
        outcome.map_err(map_adapter_err)
    }

    fn ensure_and_read_claim_seq_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        visibility_boundary: VisibilityBoundary,
    ) -> Result<i64, WorkQueueError> {
        let boundary = visibility_boundary.as_str();
        tx.execute_count(
            "INSERT INTO forge_kernel.project_claim_sequences \
             (owner_id, project_alias, visibility_boundary, claim_seq) \
             VALUES ($1, $2, $3, 0) \
             ON CONFLICT (owner_id, project_alias) DO NOTHING",
            &[&owner_id, &project_alias, &boundary],
        )
        .map_err(map_adapter_err)?;
        let rows = tx
            .query_rows(
                "SELECT claim_seq \
                   FROM forge_kernel.project_claim_sequences \
                  WHERE owner_id = $1 AND project_alias = $2",
                &[&owner_id, &project_alias],
            )
            .map_err(map_adapter_err)?;
        let Some(row) = rows.first() else {
            return Err(WorkQueueError::Store(format!(
                "missing project_claim_sequences row for ({owner_id}, {project_alias})"
            )));
        };
        row.try_get("claim_seq")
            .map_err(|e| WorkQueueError::Store(e.to_string()))
    }

    fn load_work_item_tx(
        tx: &mut Tx<'_, '_>,
        work_item_id: Uuid,
        for_update: bool,
    ) -> Result<Option<WorkItemRecord>, WorkQueueError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT {WORK_ITEM_COLUMNS} FROM forge_kernel.work_items \
              WHERE work_item_id = $1{lock}"
        );
        let rows = tx
            .query_rows(&sql, &[&work_item_id])
            .map_err(map_adapter_err)?;
        rows.first().map(decode_work_item).transpose()
    }

    fn find_open_block_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        work_item_id: Uuid,
    ) -> Result<Option<(Uuid, forge_work::work_queue::BlockKind, String)>, WorkQueueError> {
        let rows = tx
            .query_rows(
                "SELECT decision_id, block_kind, rule_id \
                   FROM forge_kernel.transition_block_decisions \
                  WHERE owner_id = $1 \
                    AND project_alias = $2 \
                    AND work_item_id = $3 \
                    AND resolved_at IS NULL \
                  ORDER BY blocked_at ASC, decision_id ASC \
                  LIMIT 1",
                &[&owner_id, &project_alias, &work_item_id],
            )
            .map_err(map_adapter_err)?;
        rows.first().map(decode_open_block_summary).transpose()
    }

    fn verify_stage_facts_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        work_item_id: Uuid,
        target_state: WorkState,
        candidate_tree_sha: &str,
        required: &[StageFact],
    ) -> Result<(), WorkQueueError> {
        for &fact in required {
            let fact_str = fact.as_str();
            let rows = tx
                .query_rows(
                    "SELECT 1 \
                       FROM forge_kernel.stage_facts \
                      WHERE owner_id = $1 \
                        AND project_alias = $2 \
                        AND candidate_tree_sha = $3 \
                        AND stage_fact = $4 \
                      LIMIT 1",
                    &[&owner_id, &project_alias, &candidate_tree_sha, &fact_str],
                )
                .map_err(map_adapter_err)?;
            if rows.is_empty() {
                return Err(WorkQueueError::MissingStageFact {
                    work_item_id,
                    target_state,
                    missing_fact: fact,
                });
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_work_item_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        store_boundary: VisibilityBoundary,
        project_alias: &str,
        visibility_boundary: VisibilityBoundary,
        work_item_id: Option<Uuid>,
        correlation_id: Option<Uuid>,
        parent_work_item_id: Option<Uuid>,
        work_key: Option<&str>,
        work_kind: WorkItemKind,
        title: &str,
        base_rank: i32,
        enqueued_at_claim_seq: i64,
        required_capability: &str,
        touched_files: &[String],
        explicit_dependencies: &[ExplicitDependencySpec],
        policy_digest: Option<&str>,
        intake_kind: IntakeKind,
        idempotency_key: Option<&str>,
        metadata: &Value,
        now_dt: DateTime<Utc>,
    ) -> Result<EnqueuedWorkItem, WorkQueueError> {
        if !store_boundary.can_observe(visibility_boundary) {
            return Err(WorkQueueError::Unauthorized(format!(
                "store boundary `{}` cannot insert `{}` work item",
                store_boundary.as_str(),
                visibility_boundary.as_str()
            )));
        }

        if let Some(idem) = idempotency_key {
            let replay_sql = format!(
                "SELECT {WORK_ITEM_COLUMNS} FROM forge_kernel.work_items \
                  WHERE owner_id = $1 AND project_alias = $2 AND idempotency_key = $3"
            );
            let existing = tx
                .query_rows(&replay_sql, &[&owner_id, &project_alias, &idem])
                .map_err(map_adapter_err)?;
            if let Some(row) = existing.first() {
                let item = decode_work_item(row)?;
                let dep_rows = tx
                    .query_rows(
                        "SELECT depends_on_work_item_id \
                           FROM forge_kernel.work_dependencies \
                          WHERE owner_id = $1 AND project_alias = $2 AND work_item_id = $3 \
                          ORDER BY created_at ASC, depends_on_work_item_id ASC",
                        &[&owner_id, &project_alias, &item.work_item_id],
                    )
                    .map_err(map_adapter_err)?;
                let mut auto_dep_ids = Vec::with_capacity(dep_rows.len());
                for dep_row in &dep_rows {
                    auto_dep_ids.push(
                        dep_row
                            .try_get("depends_on_work_item_id")
                            .map_err(|e| WorkQueueError::Store(e.to_string()))?,
                    );
                }
                return Ok(EnqueuedWorkItem {
                    item,
                    auto_dependency_ids: auto_dep_ids,
                    replayed: true,
                });
            }
        }

        let item_id = work_item_id.unwrap_or_else(Uuid::new_v4);
        let boundary_str = visibility_boundary.as_str();
        let kind_str = work_kind.as_str();
        let intake_str = intake_kind.as_str();
        let touched_vec: Vec<String> = touched_files.to_vec();
        let insert_sql = format!(
            "INSERT INTO forge_kernel.work_items ( \
                work_item_id, owner_id, project_alias, visibility_boundary, correlation_id, \
                parent_work_item_id, work_key, work_kind, title, work_state, policy_digest, \
                base_rank, enqueued_at_claim_seq, required_capability, touched_files, \
                intake_kind, idempotency_key, version, state_entered_at, created_at, \
                updated_at, metadata \
             ) VALUES ( \
                $1, $2, $3, $4, $5, $6, $7, $8, $9, 'queued', $10, \
                $11, $12, $13, $14, $15, $16, 1, $17, $17, $17, $18 \
             ) RETURNING {WORK_ITEM_COLUMNS}"
        );
        let rows = tx
            .query_rows(
                &insert_sql,
                &[
                    &item_id,
                    &owner_id,
                    &project_alias,
                    &boundary_str,
                    &correlation_id,
                    &parent_work_item_id,
                    &work_key,
                    &kind_str,
                    &title,
                    &policy_digest,
                    &base_rank,
                    &enqueued_at_claim_seq,
                    &required_capability,
                    &touched_vec,
                    &intake_str,
                    &idempotency_key,
                    &now_dt,
                    &metadata,
                ],
            )
            .map_err(map_adapter_err)?;
        let Some(row) = rows.first() else {
            return Err(WorkQueueError::Store(
                "INSERT INTO forge_kernel.work_items returned no row".into(),
            ));
        };
        let item = decode_work_item(row)?;

        // Auto-derive 'merged' dependency edges from touched_files overlap against active unmerged items.
        let mut auto_dep_ids = Vec::new();
        if !touched_vec.is_empty() {
            let dep_rows = tx
                .query_rows(
                    "INSERT INTO forge_kernel.work_dependencies ( \
                        owner_id, project_alias, visibility_boundary, \
                        work_item_id, depends_on_work_item_id, required_stage_fact, created_at \
                     ) \
                     SELECT $1, $2, $3, $4, existing.work_item_id, 'merged', $6 \
                       FROM forge_kernel.work_items existing \
                      WHERE existing.owner_id = $1 \
                        AND existing.project_alias = $2 \
                        AND existing.work_item_id <> $4 \
                        AND existing.work_state <> 'done' \
                        AND existing.touched_files && $5 \
                        AND NOT EXISTS ( \
                            SELECT 1 \
                              FROM forge_kernel.stage_facts sf \
                             WHERE sf.owner_id = existing.owner_id \
                               AND sf.project_alias = existing.project_alias \
                               AND sf.candidate_tree_sha = existing.candidate_tree_sha \
                               AND sf.stage_fact = 'merged' \
                        ) \
                      ORDER BY existing.created_at ASC, existing.work_item_id ASC \
                     ON CONFLICT (work_item_id, depends_on_work_item_id) DO NOTHING \
                     RETURNING depends_on_work_item_id",
                    &[
                        &owner_id,
                        &project_alias,
                        &boundary_str,
                        &item.work_item_id,
                        &touched_vec,
                        &now_dt,
                    ],
                )
                .map_err(map_adapter_err)?;
            for dep_row in &dep_rows {
                auto_dep_ids.push(
                    dep_row
                        .try_get("depends_on_work_item_id")
                        .map_err(|e| WorkQueueError::Store(e.to_string()))?,
                );
            }
        }

        // Insert any explicit dependencies declared on intake.
        for explicit in explicit_dependencies {
            let fact_str = explicit.required_stage_fact.as_str();
            tx.execute_count(
                "INSERT INTO forge_kernel.work_dependencies ( \
                    owner_id, project_alias, visibility_boundary, \
                    work_item_id, depends_on_work_item_id, required_stage_fact, created_at \
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7) \
                 ON CONFLICT (work_item_id, depends_on_work_item_id) DO UPDATE \
                    SET required_stage_fact = EXCLUDED.required_stage_fact",
                &[
                    &owner_id,
                    &project_alias,
                    &boundary_str,
                    &item.work_item_id,
                    &explicit.depends_on_work_item_id,
                    &fact_str,
                    &now_dt,
                ],
            )
            .map_err(map_adapter_err)?;
        }

        Ok(EnqueuedWorkItem {
            item,
            auto_dependency_ids: auto_dep_ids,
            replayed: false,
        })
    }

    fn enqueue_backlog(
        &self,
        input: BacklogEnqueueInput,
    ) -> Result<EnqueuedWorkItem, WorkQueueError> {
        let input = input.normalize_and_validate()?;
        let now_dt = ms_to_utc(input.now_unix_ms)?;
        let owner_id = self.owner_id.clone();
        let boundary = self.visibility_boundary;
        self.run_tx(TransactionMode::Default, |tx| {
            let claim_seq =
                Self::ensure_and_read_claim_seq_tx(tx, &owner_id, &input.project_alias, boundary)?;
            Self::insert_work_item_tx(
                tx,
                &owner_id,
                boundary,
                &input.project_alias,
                input.visibility_boundary,
                input.work_item_id,
                input.correlation_id,
                input.parent_work_item_id,
                input.work_key.as_deref(),
                input.work_kind,
                &input.title,
                input.base_rank,
                claim_seq,
                &input.required_capability,
                &input.touched_files,
                &input.explicit_dependencies,
                input.policy_digest.as_deref(),
                IntakeKind::WorkBacklogEnqueue,
                input.idempotency_key.as_deref(),
                &input.metadata,
                now_dt,
            )
        })
    }

    fn intake_settled_packet(
        &self,
        input: PacketSettleIntakeInput,
    ) -> Result<Vec<EnqueuedWorkItem>, WorkQueueError> {
        let input = input.normalize_and_validate()?;
        let now_dt = ms_to_utc(input.now_unix_ms)?;
        let owner_id = self.owner_id.clone();
        let boundary = self.visibility_boundary;
        self.run_tx(TransactionMode::Default, |tx| {
            let claim_seq =
                Self::ensure_and_read_claim_seq_tx(tx, &owner_id, &input.project_alias, boundary)?;
            let mut results = Vec::with_capacity(input.slices.len());
            for slice in &input.slices {
                let enq = Self::insert_work_item_tx(
                    tx,
                    &owner_id,
                    boundary,
                    &input.project_alias,
                    input.visibility_boundary,
                    slice.work_item_id,
                    input.correlation_id,
                    None,
                    slice.work_key.as_deref(),
                    slice.work_kind,
                    &slice.title,
                    slice.base_rank,
                    claim_seq,
                    &slice.required_capability,
                    &slice.touched_files,
                    &slice.explicit_dependencies,
                    input.policy_digest.as_deref(),
                    IntakeKind::DrivePacketSettle,
                    slice.idempotency_key.as_deref(),
                    &slice.metadata,
                    now_dt,
                )?;
                results.push(enq);
            }
            Ok(results)
        })
    }

    fn claim_next(&self, input: ClaimWorkInput) -> Result<Option<ClaimedWorkItem>, WorkQueueError> {
        input.validate()?;
        let now_dt = ms_to_utc(input.now_unix_ms)?;
        let ttl_ms = i64::try_from(input.lease_ttl_secs)
            .map_err(|_| WorkQueueError::Validation("lease_ttl_secs overflow".into()))?
            .saturating_mul(1000);
        let lease_expires_dt = ms_to_utc(input.now_unix_ms.saturating_add(ttl_ms))?;
        let owner_id = self.owner_id.clone();
        let boundary = self.visibility_boundary;
        let boundary_str = boundary.as_str();

        self.run_tx(TransactionMode::Default, |tx| {
            let current_claim_seq =
                Self::ensure_and_read_claim_seq_tx(tx, &owner_id, &input.project_alias, boundary)?;
            let mut selected_sql = None;
            let selected_id;
            let mut assigned_agent = None;
            let candidate_params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[
                &owner_id, &input.project_alias, &current_claim_seq, &input.principal_id,
                &now_dt, &boundary_str,
            ];
            let mut params = candidate_params.to_vec();
            if let Some(binding) = &input.workspace_binding {
                if let Some(correlation_id) = binding.correlation_id {
                    let matches = tx.query_rows(
                        "SELECT work_item_id FROM forge_kernel.work_items
                          WHERE owner_id = $1 AND project_alias = $2 AND correlation_id = $3
                            AND work_state IN ('queued', 'in_progress')
                          ORDER BY work_item_id LIMIT 2",
                        &[&owner_id, &input.project_alias, &correlation_id],
                    ).map_err(map_adapter_err)?;
                    let [matched] = matches.as_slice() else {
                        return Err(WorkQueueError::ClaimSelection {
                            correlation_id,
                            matches: matches.len(),
                        });
                    };
                    selected_id = matched.try_get::<_, Uuid>("work_item_id").map_err(|e| WorkQueueError::Store(e.to_string()))?;
                    assigned_agent = tx.call_text(
                        "SELECT forge_kernel.lock_workspace_claim_order($1,$2,$3,$4)",
                        &[&binding.workspace_order_lease, &owner_id, &input.project_alias, &input.principal_id],
                    ).map_err(map_adapter_err)?;
                    if assigned_agent.is_none() {
                        return Err(WorkQueueError::Conflict("workspace order is outside the claim scope or already bound".into()));
                    }
                    selected_sql = Some(CLAIM_NEXT_WORK_ITEM_SQL.replace(
                        "wi.work_state = 'queued'",
                        "wi.work_item_id = $7 AND (wi.work_state = 'queued' OR
                         (wi.work_state = 'in_progress' AND wi.lease_expires_at <= $5))",
                    ));
                    params.push(&selected_id);
                }
            }
            let candidates = tx
                .query_rows(selected_sql.as_deref().unwrap_or(CLAIM_NEXT_WORK_ITEM_SQL), &params)
                .map_err(map_adapter_err)?;
            let Some(cand) = candidates.first() else {
                return Ok(None);
            };
            let work_item_id: Uuid = cand
                .try_get("work_item_id")
                .map_err(|e| WorkQueueError::Store(e.to_string()))?;
            let version: i64 = cand
                .try_get("version")
                .map_err(|e| WorkQueueError::Store(e.to_string()))?;
            let dynamic_rank: i64 = cand
                .try_get("dynamic_rank")
                .map_err(|e| WorkQueueError::Store(e.to_string()))?;

            let workspace_update = if assigned_agent.is_some() {
                "owner_agent = $7,"
            } else {
                ""
            };
            let claimable_state = if assigned_agent.is_some() {
                "(work_state = 'queued' OR (work_state = 'in_progress' AND lease_expires_at <= $4))
                 AND (owner_agent IS NULL OR owner_agent = $7)"
            } else {
                "work_state = 'queued'"
            };
            let update_sql = format!(
                "UPDATE forge_kernel.work_items \
                    SET work_state = 'in_progress', {workspace_update} \
                        claimed_by = $3, \
                        claimed_at = $4, \
                        lease_token = $5, \
                        lease_expires_at = $6, \
                        state_entered_at = $4, \
                        updated_at = $4, \
                        version = version + 1 \
                  WHERE work_item_id = $1 \
                    AND version = $2 \
                    AND {claimable_state} \
                  RETURNING {WORK_ITEM_COLUMNS}"
            );
            let mut update_params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![
                &work_item_id, &version, &input.principal_id, &now_dt, &input.lease_token,
                &lease_expires_dt,
            ];
            if let Some(agent) = &assigned_agent {
                update_params.push(agent);
            }
            let updated_rows = tx.query_rows(&update_sql, &update_params).map_err(map_adapter_err)?;
            let Some(item_row) = updated_rows.first() else {
                return Err(WorkQueueError::Conflict(format!(
                    "claim update lost CAS race for work_item `{work_item_id}`"
                )));
            };
            let item = decode_work_item(item_row)?;

            let seq_rows = tx
                .query_rows(
                    "UPDATE forge_kernel.project_claim_sequences \
                        SET claim_seq = claim_seq + 1, \
                            updated_at = $3 \
                      WHERE owner_id = $1 \
                        AND project_alias = $2 \
                      RETURNING claim_seq",
                    &[&owner_id, &input.project_alias, &now_dt],
                )
                .map_err(map_adapter_err)?;
            let claim_seq_after: i64 = seq_rows
                .first()
                .ok_or_else(|| {
                    WorkQueueError::Store(
                        "project_claim_sequences increment returned no row".into(),
                    )
                })?
                .try_get("claim_seq")
                .map_err(|e| WorkQueueError::Store(e.to_string()))?;

            let workspace_binding = if let Some(binding_input) = &input.workspace_binding {
                let claim_id = binding_input.resolved_claim_id(input.lease_token);
                let item_boundary_str = item.visibility_boundary.as_str();
                if binding_input.correlation_id.is_some() {
                    supersede_workspace_reservation(tx, binding_input.workspace_order_lease, now_dt)
                        .map_err(map_adapter_err)?;
                }
                let insert_binding_sql = format!(
                    "INSERT INTO forge_kernel.work_claim_workspace_bindings ( \
                        claim_id, owner_id, project_alias, visibility_boundary, \
                        work_item_id, claimed_by, workspace_order_lease, writer_job_uid, claimed_at \
                     ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
                     RETURNING {CLAIM_WORKSPACE_BINDING_COLUMNS}"
                );
                let binding_rows = tx
                    .query_rows(
                        &insert_binding_sql,
                        &[
                            &claim_id,
                            &owner_id,
                            &input.project_alias,
                            &item_boundary_str,
                            &item.work_item_id,
                            &input.principal_id,
                            &binding_input.workspace_order_lease,
                            &binding_input.writer_job_uid,
                            &now_dt,
                        ],
                    )
                    .map_err(map_adapter_err)?;
                let Some(binding_row) = binding_rows.first() else {
                    return Err(WorkQueueError::Store(
                        "INSERT INTO forge_kernel.work_claim_workspace_bindings returned no row"
                            .into(),
                    ));
                };
                Some(decode_claim_workspace_binding(binding_row)?)
            } else {
                None
            };

            Ok(Some(ClaimedWorkItem {
                item,
                dynamic_rank,
                claim_seq_before: current_claim_seq,
                claim_seq_after,
                workspace_binding,
            }))
        })
    }

    fn record_stage_fact(
        &self,
        input: RecordStageFactInput,
    ) -> Result<(StageFactRecord, bool), WorkQueueError> {
        input.validate()?;
        if !self
            .visibility_boundary
            .can_observe(input.visibility_boundary)
        {
            return Err(WorkQueueError::Unauthorized(
                "store boundary cannot insert stage_fact".into(),
            ));
        }
        let now_dt = ms_to_utc(input.now_unix_ms)?;
        let owner_id = self.owner_id.clone();
        let boundary_str = input.visibility_boundary.as_str();
        let fact_str = input.stage_fact.as_str();

        self.run_tx(TransactionMode::Default, |tx| {
            let insert_sql = format!(
                "INSERT INTO forge_kernel.stage_facts ( \
                    owner_id, project_alias, visibility_boundary, candidate_tree_sha, \
                    candidate_commit_oid, work_item_id, stage_fact, actor_id, evidence_ref, \
                    artifact_sha256, correlation_id, metadata, recorded_at \
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
                 ON CONFLICT (owner_id, project_alias, candidate_tree_sha, stage_fact) DO NOTHING \
                 RETURNING {STAGE_FACT_COLUMNS}"
            );
            let inserted = tx
                .query_rows(
                    &insert_sql,
                    &[
                        &owner_id,
                        &input.project_alias,
                        &boundary_str,
                        &input.candidate_tree_sha,
                        &input.candidate_commit_oid,
                        &input.work_item_id,
                        &fact_str,
                        &input.actor_id,
                        &input.evidence_ref,
                        &input.artifact_sha256,
                        &input.correlation_id,
                        &input.metadata,
                        &now_dt,
                    ],
                )
                .map_err(map_adapter_err)?;
            if let Some(row) = inserted.first() {
                return Ok((decode_stage_fact(row)?, false));
            }
            let existing_sql = format!(
                "SELECT {STAGE_FACT_COLUMNS} FROM forge_kernel.stage_facts \
                  WHERE owner_id = $1 \
                    AND project_alias = $2 \
                    AND candidate_tree_sha = $3 \
                    AND stage_fact = $4"
            );
            let existing = tx
                .query_rows(
                    &existing_sql,
                    &[
                        &owner_id,
                        &input.project_alias,
                        &input.candidate_tree_sha,
                        &fact_str,
                    ],
                )
                .map_err(map_adapter_err)?;
            let Some(row) = existing.first() else {
                return Err(WorkQueueError::Store(
                    "stage_facts conflict lookup returned no row".into(),
                ));
            };
            Ok((decode_stage_fact(row)?, true))
        })
    }

    fn advance_stage(&self, input: AdvanceStageInput) -> Result<WorkItemRecord, WorkQueueError> {
        input.validate()?;
        let now_dt = ms_to_utc(input.now_unix_ms)?;
        self.run_tx(TransactionMode::Default, |tx| {
            let current =
                Self::load_work_item_tx(tx, input.work_item_id, true)?.ok_or_else(|| {
                    WorkQueueError::NotFound(format!(
                        "work_item `{}` not found",
                        input.work_item_id
                    ))
                })?;
            if current.version != input.expected_version {
                return Err(WorkQueueError::Conflict(format!(
                    "stale version on `{}`: expected {}, actual {}",
                    current.work_item_id, input.expected_version, current.version
                )));
            }
            let required_facts = required_stage_facts_for_advance(
                current.work_item_id,
                current.work_state,
                input.target_state,
            )?;
            if let Some((decision_id, block_kind, rule_id)) = Self::find_open_block_tx(
                tx,
                &current.owner_id,
                &current.project_alias,
                current.work_item_id,
            )? {
                return Err(WorkQueueError::Blocked {
                    work_item_id: current.work_item_id,
                    decision_id,
                    block_kind,
                    rule_id,
                });
            }

            let next_tree = input
                .candidate_tree_sha
                .clone()
                .or_else(|| current.candidate_tree_sha.clone());
            let next_oid = input
                .candidate_commit_oid
                .clone()
                .or_else(|| current.candidate_commit_oid.clone());

            if input.target_state == WorkState::Stage1Verify && next_tree.is_none() {
                return Err(WorkQueueError::Validation(
                    "candidate_tree_sha is required when advancing to stage1_verify".into(),
                ));
            }
            if !required_facts.is_empty() {
                let tree = next_tree
                    .as_deref()
                    .ok_or(WorkQueueError::MissingStageFact {
                        work_item_id: current.work_item_id,
                        target_state: input.target_state,
                        missing_fact: required_facts[0],
                    })?;
                Self::verify_stage_facts_tx(
                    tx,
                    &current.owner_id,
                    &current.project_alias,
                    current.work_item_id,
                    input.target_state,
                    tree,
                    required_facts,
                )?;
            }

            let (outcome_str, settled_at): (Option<&str>, Option<DateTime<Utc>>) =
                if input.target_state == WorkState::Done {
                    (Some(TerminalOutcome::Completed.as_str()), Some(now_dt))
                } else {
                    (None, None)
                };
            validate_terminal_closure(
                input.target_state,
                outcome_str.map(TerminalOutcome::parse).transpose()?,
                settled_at.map(|dt| dt.timestamp_millis()),
            )?;

            let target_str = input.target_state.as_str();
            let update_sql = format!(
                "UPDATE forge_kernel.work_items \
                    SET work_state = $3, \
                        candidate_tree_sha = $4, \
                        candidate_commit_oid = $5, \
                        terminal_outcome = $6, \
                        settled_at = $7, \
                        lease_token = NULL, \
                        lease_expires_at = NULL, \
                        state_entered_at = $8, \
                        updated_at = $8, \
                        version = version + 1 \
                  WHERE work_item_id = $1 \
                    AND version = $2 \
                  RETURNING {WORK_ITEM_COLUMNS}"
            );
            let rows = tx
                .query_rows(
                    &update_sql,
                    &[
                        &current.work_item_id,
                        &input.expected_version,
                        &target_str,
                        &next_tree,
                        &next_oid,
                        &outcome_str,
                        &settled_at,
                        &now_dt,
                    ],
                )
                .map_err(map_adapter_err)?;
            let Some(row) = rows.first() else {
                return Err(WorkQueueError::Conflict(format!(
                    "stage advance CAS conflict on `{}`",
                    current.work_item_id
                )));
            };
            decode_work_item(row)
        })
    }

    fn settle_terminal(
        &self,
        input: TerminalSettleInput,
    ) -> Result<WorkItemRecord, WorkQueueError> {
        input.validate()?;
        let now_dt = ms_to_utc(input.now_unix_ms)?;
        validate_terminal_closure(
            WorkState::Done,
            Some(input.outcome),
            Some(input.now_unix_ms),
        )?;

        self.run_tx(TransactionMode::Default, |tx| {
            let current = Self::load_work_item_tx(tx, input.work_item_id, true)?.ok_or_else(
                || WorkQueueError::NotFound(format!("work_item `{}` not found", input.work_item_id)),
            )?;
            if current.version != input.expected_version {
                return Err(WorkQueueError::Conflict(format!(
                    "stale version on `{}`: expected {}, actual {}",
                    current.work_item_id, input.expected_version, current.version
                )));
            }
            if current.work_state.is_terminal() {
                return Err(WorkQueueError::InvalidTransition {
                    work_item_id: current.work_item_id,
                    from: current.work_state,
                    to: WorkState::Done,
                    reason: "work_item is already in terminal state `done`".into(),
                });
            }
            if input.outcome == TerminalOutcome::Completed {
                if current.work_state != WorkState::Stage4Qa {
                    return Err(WorkQueueError::InvalidTransition {
                        work_item_id: current.work_item_id,
                        from: current.work_state,
                        to: WorkState::Done,
                        reason: "terminal `completed` requires work_state='stage4_qa' with deployed + qa_passed stage facts".into(),
                    });
                }
                if let Some((decision_id, block_kind, rule_id)) = Self::find_open_block_tx(
                    tx,
                    &current.owner_id,
                    &current.project_alias,
                    current.work_item_id,
                )? {
                    return Err(WorkQueueError::Blocked {
                        work_item_id: current.work_item_id,
                        decision_id,
                        block_kind,
                        rule_id,
                    });
                }
                let tree = current
                    .candidate_tree_sha
                    .as_deref()
                    .ok_or(WorkQueueError::MissingStageFact {
                        work_item_id: current.work_item_id,
                        target_state: WorkState::Done,
                        missing_fact: StageFact::Deployed,
                    })?;
                Self::verify_stage_facts_tx(
                    tx,
                    &current.owner_id,
                    &current.project_alias,
                    current.work_item_id,
                    WorkState::Done,
                    tree,
                    &[StageFact::Deployed, StageFact::QaPassed],
                )?;
            }

            let outcome_str = input.outcome.as_str();
            let update_sql = format!(
                "UPDATE forge_kernel.work_items \
                    SET work_state = 'done', \
                        terminal_outcome = $3, \
                        settled_at = $4, \
                        lease_token = NULL, \
                        lease_expires_at = NULL, \
                        state_entered_at = $4, \
                        updated_at = $4, \
                        version = version + 1 \
                  WHERE work_item_id = $1 \
                    AND version = $2 \
                    AND work_state <> 'done' \
                  RETURNING {WORK_ITEM_COLUMNS}"
            );
            let rows = tx
                .query_rows(
                    &update_sql,
                    &[
                        &current.work_item_id,
                        &input.expected_version,
                        &outcome_str,
                        &now_dt,
                    ],
                )
                .map_err(map_adapter_err)?;
            let Some(row) = rows.first() else {
                return Err(WorkQueueError::Conflict(format!(
                    "terminal settle CAS conflict on `{}`",
                    current.work_item_id
                )));
            };
            decode_work_item(row)
        })
    }

    fn open_block_decision(
        &self,
        input: OpenBlockDecisionInput,
    ) -> Result<TransitionBlockDecision, WorkQueueError> {
        input.validate()?;
        let now_dt = ms_to_utc(input.now_unix_ms)?;

        self.run_tx(TransactionMode::Default, |tx| {
            let item = Self::load_work_item_tx(tx, input.work_item_id, false)?.ok_or_else(
                || WorkQueueError::NotFound(format!("work_item `{}` not found", input.work_item_id)),
            )?;
            if item.work_state.is_terminal() {
                return Err(WorkQueueError::InvalidTransition {
                    work_item_id: item.work_item_id,
                    from: item.work_state,
                    to: item.work_state,
                    reason: "cannot open block decision on terminal work_item".into(),
                });
            }
            let decision_id = input.decision_id.unwrap_or_else(Uuid::new_v4);
            let boundary_str = item.visibility_boundary.as_str();
            let correlation_id = input.correlation_id.or(item.correlation_id);
            let from_state_str = item.work_state.as_str();
            let to_state_str = input.to_state.map(WorkState::as_str);
            let block_kind_str = input.block_kind.as_str();

            // Notice: work_items is NEVER updated; item keeps its pipeline position while blocked.
            let insert_sql = format!(
                "INSERT INTO forge_kernel.transition_block_decisions ( \
                    decision_id, owner_id, project_alias, visibility_boundary, work_item_id, \
                    correlation_id, transition, from_state, to_state, block_kind, rule_id, \
                    policy_version, evidence_ref, resolution, blocked_at, resolved_at, \
                    resolved_by, metadata \
                 ) VALUES ( \
                    $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, NULL, NULL, $16 \
                 ) RETURNING {BLOCK_DECISION_COLUMNS}"
            );
            let rows = tx
                .query_rows(
                    &insert_sql,
                    &[
                        &decision_id,
                        &item.owner_id,
                        &item.project_alias,
                        &boundary_str,
                        &item.work_item_id,
                        &correlation_id,
                        &input.transition,
                        &from_state_str,
                        &to_state_str,
                        &block_kind_str,
                        &input.rule_id,
                        &input.policy_version,
                        &input.evidence_ref,
                        &input.resolution,
                        &now_dt,
                        &input.metadata,
                    ],
                )
                .map_err(map_adapter_err)?;
            let Some(row) = rows.first() else {
                return Err(WorkQueueError::Store(
                    "INSERT INTO transition_block_decisions returned no row".into(),
                ));
            };
            decode_block_decision(row)
        })
    }

    fn resolve_block_decision(
        &self,
        input: ResolveBlockDecisionInput,
    ) -> Result<TransitionBlockDecision, WorkQueueError> {
        input.validate()?;
        let now_dt = ms_to_utc(input.now_unix_ms)?;

        self.run_tx(TransactionMode::Default, |tx| {
            let update_sql = format!(
                "UPDATE forge_kernel.transition_block_decisions \
                    SET resolved_at = $2, \
                        resolved_by = $3, \
                        resolution = COALESCE($4, resolution) \
                  WHERE decision_id = $1 \
                    AND resolved_at IS NULL \
                  RETURNING {BLOCK_DECISION_COLUMNS}"
            );
            let rows = tx
                .query_rows(
                    &update_sql,
                    &[
                        &input.decision_id,
                        &now_dt,
                        &input.resolved_by,
                        &input.resolution,
                    ],
                )
                .map_err(map_adapter_err)?;
            let Some(row) = rows.first() else {
                return Err(WorkQueueError::Conflict(format!(
                    "block decision `{}` not found or already resolved",
                    input.decision_id
                )));
            };
            decode_block_decision(row)
        })
    }

    fn read_dora_metrics(
        &self,
        query: DoraMetricsQuery,
    ) -> Result<DoraMetricsView, WorkQueueError> {
        query.validate()?;
        let owner_id = self.owner_id.clone();
        let project_alias = query.project_alias;
        self.run_tx(TransactionMode::RepeatableRead, |tx| {
            let rows = tx
                .query_rows(
                    "SELECT owner_id, project_alias, deployment_count, active_span_days, \
                            deployment_frequency_per_day, lead_time_seconds_avg, \
                            lead_time_seconds_p50, failed_deployment_count, \
                            change_fail_percentage, recovered_failure_count, \
                            failed_deployment_recovery_seconds_avg, \
                            failed_deployment_recovery_seconds_p50, \
                            rework_deployment_count, deployment_rework_rate_percentage \
                       FROM forge_kernel.dora_metrics_v \
                      WHERE owner_id = $1 AND project_alias = $2",
                    &[&owner_id, &project_alias],
                )
                .map_err(map_adapter_err)?;
            match rows.first() {
                Some(row) => decode_dora_metrics(row),
                None => Ok(DoraMetricsView::empty(&owner_id, &project_alias)),
            }
        })
    }

    fn read_toc_telemetry(
        &self,
        query: TocTelemetryQuery,
    ) -> Result<TocTelemetryView, WorkQueueError> {
        query.validate()?;
        let owner_id = self.owner_id.clone();
        let project_alias = query.project_alias;
        let include_resolved = query.include_resolved_gates;
        self.run_tx(TransactionMode::RepeatableRead, |tx| {
            let wip_rows = tx
                .query_rows(
                    "SELECT owner_id, project_alias, work_state, wip_count, \
                            min_dwell_seconds, avg_dwell_seconds, max_dwell_seconds, \
                            p95_dwell_seconds, oldest_entered_at \
                       FROM forge_kernel.toc_wip_aging_v \
                      WHERE owner_id = $1 AND project_alias = $2 \
                      ORDER BY work_state ASC",
                    &[&owner_id, &project_alias],
                )
                .map_err(map_adapter_err)?;
            let wip_aging = wip_rows
                .iter()
                .map(decode_toc_wip_aging)
                .collect::<Result<Vec<_>, _>>()?;

            let summary_rows = tx
                .query_rows(
                    "SELECT owner_id, project_alias, total_gate_decisions, open_gate_decisions, \
                            resolved_gate_decisions, \
                            COALESCE(EXTRACT(EPOCH FROM total_wait_dwell)::double precision, 0.0::double precision) AS total_wait_dwell_seconds, \
                            avg_wait_dwell_seconds, max_wait_dwell_seconds, p95_wait_dwell_seconds \
                       FROM forge_kernel.toc_authorization_gate_summary_v \
                      WHERE owner_id = $1 AND project_alias = $2",
                    &[&owner_id, &project_alias],
                )
                .map_err(map_adapter_err)?;
            let authorization_gate_summary = match summary_rows.first() {
                Some(row) => decode_toc_gate_summary(row)?,
                None => TocAuthorizationGateSummaryView::empty(&owner_id, &project_alias),
            };

            let dwell_rows = tx
                .query_rows(
                    "SELECT decision_id, owner_id, project_alias, work_item_id, transition, \
                            rule_id, policy_version, blocked_at, resolved_at, is_open, \
                            wait_dwell_seconds \
                       FROM forge_kernel.toc_authorization_gate_dwell_v \
                      WHERE owner_id = $1 AND project_alias = $2 \
                        AND ($3::boolean OR is_open) \
                      ORDER BY blocked_at ASC, decision_id ASC",
                    &[&owner_id, &project_alias, &include_resolved],
                )
                .map_err(map_adapter_err)?;
            let authorization_gate_dwell = dwell_rows
                .iter()
                .map(decode_toc_gate_dwell)
                .collect::<Result<Vec<_>, _>>()?;

            let escape_rows = tx
                .query_rows(
                    "SELECT owner_id, project_alias, expected_catch_stage, caught_at_stage, \
                            defect_code, defect_category, defect_count, escaped_count \
                       FROM forge_kernel.defect_escape_distribution_v \
                      WHERE owner_id = $1 AND project_alias = $2 \
                      ORDER BY expected_catch_stage ASC, caught_at_stage ASC, defect_code ASC",
                    &[&owner_id, &project_alias],
                )
                .map_err(map_adapter_err)?;
            let defect_escapes = escape_rows
                .iter()
                .map(decode_defect_escape)
                .collect::<Result<Vec<_>, _>>()?;

            Ok(TocTelemetryView {
                owner_id: owner_id.clone(),
                project_alias: project_alias.clone(),
                wip_aging,
                authorization_gate_summary,
                authorization_gate_dwell,
                defect_escapes,
            })
        })
    }
}

impl IoClient for PgWorkQueueStore {
    type Request = WorkQueueRequest;
    type Response = WorkQueueResponse;
    type Error = WorkQueueError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            WorkQueueRequest::EnqueueBacklog(input) => {
                self.enqueue_backlog(input).map(WorkQueueResponse::Enqueued)
            }
            WorkQueueRequest::IntakeSettledPacket(input) => self
                .intake_settled_packet(input)
                .map(WorkQueueResponse::PacketEnqueued),
            WorkQueueRequest::ClaimNext(input) => {
                self.claim_next(input).map(WorkQueueResponse::Claimed)
            }
            WorkQueueRequest::RecordStageFact(input) => {
                let (fact, already_recorded) = self.record_stage_fact(input)?;
                Ok(WorkQueueResponse::StageFactRecorded {
                    fact,
                    already_recorded,
                })
            }
            WorkQueueRequest::AdvanceStage(input) => {
                self.advance_stage(input).map(WorkQueueResponse::Advanced)
            }
            WorkQueueRequest::SettleTerminal(input) => {
                self.settle_terminal(input).map(WorkQueueResponse::Settled)
            }
            WorkQueueRequest::OpenBlockDecision(input) => self
                .open_block_decision(input)
                .map(WorkQueueResponse::BlockOpened),
            WorkQueueRequest::ResolveBlockDecision(input) => self
                .resolve_block_decision(input)
                .map(WorkQueueResponse::BlockResolved),
            WorkQueueRequest::GetWorkItem { work_item_id } => self
                .run_tx(TransactionMode::Default, |tx| {
                    Self::load_work_item_tx(tx, work_item_id, false)
                })
                .map(WorkQueueResponse::WorkItem),
            WorkQueueRequest::ListDependencies { work_item_id } => self
                .run_tx(TransactionMode::Default, |tx| {
                    let rows = tx
                        .query_rows(
                            "SELECT owner_id, project_alias, work_item_id, \
                                    depends_on_work_item_id, required_stage_fact, created_at \
                               FROM forge_kernel.work_dependencies \
                              WHERE work_item_id = $1 \
                              ORDER BY created_at ASC, depends_on_work_item_id ASC",
                            &[&work_item_id],
                        )
                        .map_err(map_adapter_err)?;
                    rows.iter().map(decode_dependency).collect()
                })
                .map(WorkQueueResponse::Dependencies),
            WorkQueueRequest::ListOpenBlocks { work_item_id } => self
                .run_tx(TransactionMode::Default, |tx| {
                    let sql = format!(
                        "SELECT {BLOCK_DECISION_COLUMNS} \
                           FROM forge_kernel.transition_block_decisions \
                          WHERE work_item_id = $1 AND resolved_at IS NULL \
                          ORDER BY blocked_at ASC, decision_id ASC"
                    );
                    let rows = tx
                        .query_rows(&sql, &[&work_item_id])
                        .map_err(map_adapter_err)?;
                    rows.iter().map(decode_block_decision).collect()
                })
                .map(WorkQueueResponse::OpenBlocks),
            WorkQueueRequest::CurrentClaimSeq { project_alias } => {
                let owner_id = self.owner_id.clone();
                self.run_tx(TransactionMode::Default, |tx| {
                    let rows = tx
                        .query_rows(
                            "SELECT claim_seq \
                               FROM forge_kernel.project_claim_sequences \
                              WHERE owner_id = $1 AND project_alias = $2",
                            &[&owner_id, &project_alias],
                        )
                        .map_err(map_adapter_err)?;
                    let seq = match rows.first() {
                        Some(row) => row
                            .try_get("claim_seq")
                            .map_err(|e| WorkQueueError::Store(e.to_string()))?,
                        None => 0,
                    };
                    Ok(seq)
                })
                .map(WorkQueueResponse::ClaimSeq)
            }
            WorkQueueRequest::GetClaimWorkspaceBinding { claim_id } => self
                .run_tx(TransactionMode::Default, |tx| {
                    let sql = format!(
                        "SELECT {CLAIM_WORKSPACE_BINDING_COLUMNS} \
                           FROM forge_kernel.work_claim_workspace_bindings \
                          WHERE claim_id = $1"
                    );
                    let rows = tx.query_rows(&sql, &[&claim_id]).map_err(map_adapter_err)?;
                    rows.first().map(decode_claim_workspace_binding).transpose()
                })
                .map(WorkQueueResponse::ClaimWorkspaceBinding),
            WorkQueueRequest::FindClaimBindingByWorkspaceOrder {
                workspace_order_lease,
            } => self
                .run_tx(TransactionMode::Default, |tx| {
                    let sql = format!(
                        "SELECT {CLAIM_WORKSPACE_BINDING_COLUMNS} \
                           FROM forge_kernel.work_claim_workspace_bindings \
                          WHERE workspace_order_lease = $1 AND writer_job_uid IS NOT NULL"
                    );
                    let rows = tx
                        .query_rows(&sql, &[&workspace_order_lease])
                        .map_err(map_adapter_err)?;
                    rows.first().map(decode_claim_workspace_binding).transpose()
                })
                .map(WorkQueueResponse::ClaimWorkspaceBinding),
            WorkQueueRequest::FindClaimBindingByWriterJobUid { writer_job_uid } => self
                .run_tx(TransactionMode::Default, |tx| {
                    let sql = format!(
                        "SELECT {CLAIM_WORKSPACE_BINDING_COLUMNS} \
                           FROM forge_kernel.work_claim_workspace_bindings \
                          WHERE writer_job_uid = $1"
                    );
                    let rows = tx
                        .query_rows(&sql, &[&writer_job_uid])
                        .map_err(map_adapter_err)?;
                    rows.first().map(decode_claim_workspace_binding).transpose()
                })
                .map(WorkQueueResponse::ClaimWorkspaceBinding),
            WorkQueueRequest::ListClaimWorkspaceBindings { work_item_id } => self
                .run_tx(TransactionMode::Default, |tx| {
                    let sql = format!(
                        "SELECT {CLAIM_WORKSPACE_BINDING_COLUMNS} \
                           FROM forge_kernel.work_claim_workspace_bindings \
                          WHERE work_item_id = $1 \
                          ORDER BY claimed_at DESC, claim_id ASC"
                    );
                    let rows = tx
                        .query_rows(&sql, &[&work_item_id])
                        .map_err(map_adapter_err)?;
                    rows.iter().map(decode_claim_workspace_binding).collect()
                })
                .map(WorkQueueResponse::ClaimWorkspaceBindings),
            WorkQueueRequest::ReadDoraMetrics(query) => self
                .read_dora_metrics(query)
                .map(WorkQueueResponse::DoraMetrics),
            WorkQueueRequest::ReadTocTelemetry(query) => self
                .read_toc_telemetry(query)
                .map(WorkQueueResponse::TocTelemetry),
        }
    }
}
