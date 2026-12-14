//! Production PostgreSQL `IoClient` adapter (`PgKernelStore`) for `forge_kernel`.

use super::kernel_store_rows::{
    decode_head, decode_outbox, decode_sub_event, map_adapter_err, ms_to_utc,
    required_start_capability, required_transition_capability, validate_artifact_binding,
    verify_artifact_entitlement_tx, verify_principal_enrolled_tx,
};
use super::stage1_evidence::execute_stage1_evidence_transition_tx;
use crate::boot::native_transactions;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{execute_transaction, TransactionClient, TransactionMode};
use crate::tx::Tx;
use forge_core::io_client::IoClient;
use forge_work::kernel::OrchestrationStatus;
use forge_work::kernel::{
    evaluate_start, evaluate_transition, ArtifactBlob, ClaimSpec, CommittedEvent, KernelError,
    KernelStoreRequest, KernelStoreResponse, OrchestrationHead, OutboxWakeup, SubEventPayload,
    SubEventRecord, TransitionAction, TransitionCommand, VisibilityBoundary,
};
use forge_work::release_staging::{
    RestartClaim, RestartRecord, RestartRecoveryOutcome, RestartRecoveryRequest,
    RestartRecoveryResponse,
};
use std::sync::Arc;
use uuid::Uuid;

const MAX_OUTBOX_BATCH: usize = 256;

pub(super) const HEAD_COLUMNS: &str =
    "correlation_id, parent_correlation_id, owner_id, project_alias, \
    lifecycle_kind, visibility_boundary, current_stage, status, assigned_queue, lease_holder, \
    lease_token, lease_expires_at, version, last_seq, policy_digest, overview, created_at, \
    updated_at, completed_at";

const SUB_EVENT_COLUMNS: &str = "correlation_id, seq, sub_event_id, node_role, node_kind, \
    node_name, actor_id, idempotency_key, causation_ids, artifact_sha256, payload, created_at";

/// ACID PostgreSQL `IoClient` backing `forge_work::kernel` over `forge_kernel.*`.
#[derive(Clone)]
pub struct PgKernelStore {
    owner_id: String,
    visibility_boundary: VisibilityBoundary,
    transactions: Arc<dyn TransactionClient>,
    enforce_principals: bool,
}

impl PgKernelStore {
    pub fn new(config: PgConfig, visibility_boundary: VisibilityBoundary) -> Self {
        let owner_id = config.owner.clone();
        Self {
            owner_id,
            visibility_boundary,
            transactions: native_transactions(config),
            enforce_principals: false,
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
            enforce_principals: false,
        }
    }

    /// Require `Start` actors to be enrolled in `forge_kernel.principals` with an
    /// active non-revoked `forge_kernel.capability_grants` row for the target project.
    pub fn with_principal_enforcement(mut self, enforce: bool) -> Self {
        self.enforce_principals = enforce;
        self
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub const fn visibility_boundary(&self) -> VisibilityBoundary {
        self.visibility_boundary
    }

    /// Bind transaction-local `forge.kernel_owner` and `forge.kernel_boundary` RLS GUCs on `tx`.
    pub fn bind_rls_scope_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
    ) -> Result<(), KernelError> {
        let boundary = visibility_boundary.as_str();
        tx.call_void(
            "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                    pg_catalog.set_config('forge.kernel_boundary', $2, true)",
            &[&owner_id, &boundary],
        )
        .map_err(map_adapter_err)
    }

    /// Load an `OrchestrationHead` inside an existing `Tx` after binding transaction-local RLS.
    pub fn load_head_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        correlation_id: Uuid,
        for_update: bool,
    ) -> Result<Option<OrchestrationHead>, KernelError> {
        Self::bind_rls_scope_tx(tx, owner_id, visibility_boundary)?;
        Self::load_head_tx(tx, correlation_id, for_update)
    }

    /// Check whether a sub-event with `idempotency_key` already committed for `correlation_id`.
    pub fn has_event_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        correlation_id: Uuid,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        Self::bind_rls_scope_tx(tx, owner_id, visibility_boundary)?;
        Ok(Self::find_event_by_idempotency_tx(tx, correlation_id, idempotency_key)?.is_some())
    }

    /// Execute one `KernelStoreRequest` inside a caller's active PostgreSQL transaction `tx`.
    pub fn execute_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        request: KernelStoreRequest,
    ) -> Result<KernelStoreResponse, KernelError> {
        Self::prevalidate_request(owner_id, visibility_boundary, &request)?;
        Self::bind_rls_scope_tx(tx, owner_id, visibility_boundary)?;
        Self::execute_bound_tx(tx, owner_id, visibility_boundary, false, request)
    }

    fn prevalidate_request(
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        request: &KernelStoreRequest,
    ) -> Result<(), KernelError> {
        match request {
            KernelStoreRequest::Start {
                command,
                artifact,
                wakeup,
                ..
            } => {
                if command.owner_id != owner_id
                    || !visibility_boundary.can_observe(command.visibility_boundary)
                {
                    return Err(KernelError::Unauthorized(format!(
                        "store ({owner_id}, {}) cannot start ({}, {})",
                        visibility_boundary.as_str(),
                        command.owner_id,
                        command.visibility_boundary.as_str()
                    )));
                }
                validate_artifact_binding(command.artifact_sha256.as_deref(), artifact.as_ref())?;
                if let Some(w) = wakeup {
                    forge_work::kernel::validate_outbox_delivery(command.sub_event_id, w)?;
                }
            }
            KernelStoreRequest::Transition {
                command,
                artifact,
                wakeup,
                ..
            } => {
                validate_artifact_binding(command.artifact_sha256.as_deref(), artifact.as_ref())?;
                if matches!(
                    command.action,
                    TransitionAction::RecordStageOneEvidence { .. }
                ) && artifact.is_none()
                {
                    return Err(KernelError::Validation(
                        "Stage-1 evidence transition requires matching artifact bytes".into(),
                    ));
                }
                if let Some(w) = wakeup {
                    forge_work::kernel::validate_outbox_delivery(command.sub_event_id, w)?;
                }
            }
            KernelStoreRequest::RenewLease { lease_ttl_secs, .. }
                if !(1..=86_400).contains(lease_ttl_secs) =>
            {
                return Err(KernelError::Validation(
                    "lease_ttl_secs must be between 1 and 86400 seconds".into(),
                ));
            }
            KernelStoreRequest::ReserveOutbox {
                limit, now_unix_ms, ..
            } => {
                if !(1..=MAX_OUTBOX_BATCH).contains(limit) {
                    return Err(KernelError::Validation(format!(
                        "outbox batch limit must be 1..={MAX_OUTBOX_BATCH}"
                    )));
                }
                ms_to_utc(*now_unix_ms)?;
            }
            KernelStoreRequest::ConfirmOutbox { now_unix_ms, .. } => {
                ms_to_utc(*now_unix_ms)?;
            }
            KernelStoreRequest::PruneOutbox { limit }
                if !(1..=MAX_OUTBOX_BATCH).contains(limit) =>
            {
                return Err(KernelError::Validation(format!(
                    "outbox prune limit must be 1..={MAX_OUTBOX_BATCH}"
                )));
            }
            _ => {}
        }
        Ok(())
    }

    /// Execute one ACID SQL transaction under an explicit isolation `mode`,
    /// rolling back on any `KernelError` or `AdapterError`.
    fn run_tx_with_mode<T>(
        &self,
        mode: TransactionMode,
        body: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, KernelError>,
    ) -> Result<T, KernelError> {
        let owner = self.owner_id.clone();
        let boundary = self.visibility_boundary;
        let mut domain_error: Option<KernelError> = None;
        let outcome = execute_transaction(self.transactions.as_ref(), mode, |tx| {
            if let Err(kerr) = Self::bind_rls_scope_tx(tx, &owner, boundary) {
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

    fn insert_artifact_tx(tx: &mut Tx<'_, '_>, art: &ArtifactBlob) -> Result<(), KernelError> {
        art.validate()?;
        let byte_len = i32::try_from(art.body.len())
            .map_err(|_| KernelError::Validation("artifact size overflow".into()))?;
        tx.execute_count(
            "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (sha256) DO NOTHING",
            &[&art.sha256, &art.media_type, &byte_len, &art.body],
        )
        .map_err(map_adapter_err)?;
        Ok(())
    }

    pub(super) fn insert_sub_event_tx(
        tx: &mut Tx<'_, '_>,
        ev: &SubEventRecord,
    ) -> Result<(), KernelError> {
        ev.payload.validate()?;
        let created_at = ms_to_utc(ev.created_at_ms)?;
        let role = ev.node_role.as_str();
        let payload_json = ev.payload.to_json_value();
        tx.execute_count(
            "INSERT INTO forge_kernel.sub_events ( \
                correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                idempotency_key, causation_ids, artifact_sha256, payload, created_at \
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            &[
                &ev.correlation_id,
                &ev.seq,
                &ev.sub_event_id,
                &role,
                &ev.node_kind,
                &ev.node_name,
                &ev.actor_id,
                &ev.idempotency_key,
                &ev.causation_ids,
                &ev.artifact_sha256,
                &payload_json,
                &created_at,
            ],
        )
        .map_err(map_adapter_err)?;
        Ok(())
    }

    pub(super) fn insert_outbox_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        correlation_id: Uuid,
        sub_event_id: Uuid,
        wakeup: &OutboxWakeup,
        now_unix_ms: i64,
    ) -> Result<(), KernelError> {
        forge_work::kernel::validate_outbox_delivery(sub_event_id, wakeup)?;
        let created_at = ms_to_utc(now_unix_ms)?;
        tx.execute_count(
            "INSERT INTO forge_kernel.outbox ( \
                owner_id, correlation_id, sub_event_id, stream_name, subject, payload, created_at \
             ) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &owner_id,
                &correlation_id,
                &sub_event_id,
                &wakeup.stream_name,
                &wakeup.subject,
                &wakeup.payload,
                &created_at,
            ],
        )
        .map_err(map_adapter_err)?;
        Ok(())
    }

    pub(crate) fn load_head_tx(
        tx: &mut Tx<'_, '_>,
        correlation_id: Uuid,
        for_update: bool,
    ) -> Result<Option<OrchestrationHead>, KernelError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT {HEAD_COLUMNS} FROM forge_kernel.orchestrations WHERE correlation_id = $1{lock}"
        );
        let rows = tx
            .query_rows(&sql, &[&correlation_id])
            .map_err(map_adapter_err)?;
        rows.first().map(decode_head).transpose()
    }

    pub(super) fn find_event_by_idempotency_tx(
        tx: &mut Tx<'_, '_>,
        correlation_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Option<SubEventRecord>, KernelError> {
        let sql = format!(
            "SELECT {SUB_EVENT_COLUMNS} FROM forge_kernel.sub_events \
             WHERE correlation_id = $1 AND idempotency_key = $2"
        );
        let rows = tx
            .query_rows(&sql, &[&correlation_id, &idempotency_key])
            .map_err(map_adapter_err)?;
        rows.first().map(decode_sub_event).transpose()
    }

    fn find_event_by_sub_event_id_tx(
        tx: &mut Tx<'_, '_>,
        sub_event_id: Uuid,
    ) -> Result<Option<SubEventRecord>, KernelError> {
        let sql = format!(
            "SELECT {SUB_EVENT_COLUMNS} FROM forge_kernel.sub_events \
             WHERE sub_event_id = $1"
        );
        let rows = tx
            .query_rows(&sql, &[&sub_event_id])
            .map_err(map_adapter_err)?;
        rows.first().map(decode_sub_event).transpose()
    }

    pub(super) fn claim_matches_event(spec: &ClaimSpec, existing: &SubEventRecord) -> bool {
        existing.idempotency_key == spec.idempotency_key
            && matches!(
                &existing.payload,
                SubEventPayload::StageLeased {
                    queue,
                    holder,
                    lease_token,
                    ..
                } if queue == &spec.queue
                    && holder == &spec.holder
                    && *lease_token == spec.lease_token
            )
    }

    fn update_head_cas_tx(
        tx: &mut Tx<'_, '_>,
        expected_version: i64,
        expected_last_seq: i64,
        next: &OrchestrationHead,
    ) -> Result<(), KernelError> {
        let lease_exp = next.lease_expires_at_ms.map(ms_to_utc).transpose()?;
        Self::update_head_cas_with_exact_expiry_tx(
            tx,
            expected_version,
            expected_last_seq,
            next,
            lease_exp,
        )
    }

    pub(super) fn claim_lease_still_active(head: &OrchestrationHead, spec: &ClaimSpec) -> bool {
        head.status == forge_work::kernel::OrchestrationStatus::Leased
            && head.assigned_queue.as_deref() == Some(spec.queue.as_str())
            && head.lease_holder.as_deref() == Some(spec.holder.as_str())
            && head.lease_token == Some(spec.lease_token)
            && head
                .lease_expires_at_ms
                .is_some_and(|exp| exp > spec.now_unix_ms)
    }

    fn commit_claim_on_head_tx(
        tx: &mut Tx<'_, '_>,
        current: OrchestrationHead,
        spec: ClaimSpec,
    ) -> Result<Option<CommittedEvent>, KernelError> {
        if let Some(existing) =
            Self::find_event_by_idempotency_tx(tx, current.correlation_id, &spec.idempotency_key)?
        {
            if !Self::claim_matches_event(&spec, &existing) {
                return Err(KernelError::Conflict(format!(
                    "claim idempotency_key `{}` already committed for a different event",
                    spec.idempotency_key
                )));
            }
            if !Self::claim_lease_still_active(&current, &spec) {
                return Err(KernelError::Conflict(format!(
                    "claim `{}` for orchestration `{}` is expired or superseded",
                    spec.idempotency_key, current.correlation_id
                )));
            }
            return Ok(Some(CommittedEvent {
                head: current,
                event: existing,
                replayed: true,
            }));
        }

        let cmd = TransitionCommand {
            sub_event_id: spec.sub_event_id,
            node_name: spec.node_name,
            actor_id: spec.holder.clone(),
            idempotency_key: spec.idempotency_key,
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::AcquireLease {
                stage: current.current_stage.clone(),
                queue: spec.queue,
                holder: spec.holder,
                lease_token: spec.lease_token,
                lease_ttl_secs: spec.lease_ttl_secs,
            },
        };
        let (next_head, event) = evaluate_transition(&current, &cmd, spec.now_unix_ms)?;
        Self::update_head_cas_tx(tx, current.version, current.last_seq, &next_head)?;
        Self::insert_sub_event_tx(tx, &event)?;
        Ok(Some(CommittedEvent {
            head: next_head,
            event,
            replayed: false,
        }))
    }

    fn claim_next_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        spec: ClaimSpec,
    ) -> Result<Option<CommittedEvent>, KernelError> {
        // Recover lost-claim retries before candidate selection so an already-leased row
        // replays idempotently instead of returning None or colliding on sub_event_id.
        if let Some(existing) = Self::find_event_by_sub_event_id_tx(tx, spec.sub_event_id)? {
            if !Self::claim_matches_event(&spec, &existing) {
                return Err(KernelError::Conflict(format!(
                    "sub_event_id `{}` already committed for a different event",
                    spec.sub_event_id
                )));
            }
            let head =
                Self::load_head_tx(tx, existing.correlation_id, false)?.ok_or_else(|| {
                    KernelError::NotFound(format!(
                        "orchestration `{}` not found for replayed claim",
                        existing.correlation_id
                    ))
                })?;
            if !Self::claim_lease_still_active(&head, &spec) {
                return Err(KernelError::Conflict(format!(
                    "claim `{}` for orchestration `{}` is expired or superseded",
                    spec.idempotency_key, head.correlation_id
                )));
            }
            return Ok(Some(CommittedEvent {
                head,
                event: existing,
                replayed: true,
            }));
        }

        let now_dt = ms_to_utc(spec.now_unix_ms)?;
        let sql = format!(
            "SELECT {HEAD_COLUMNS} FROM forge_kernel.orchestrations \
              WHERE owner_id = $1 \
                AND assigned_queue = $2 \
                AND ( \
                    (status = 'leased' AND lease_holder = $4 AND lease_token = $5) \
                    OR status = 'queued' \
                    OR (status = 'leased' AND lease_expires_at <= $3) \
                ) \
              ORDER BY (status = 'leased' AND lease_holder = $4 AND lease_token = $5) DESC, \
                       updated_at ASC, correlation_id ASC \
              LIMIT 1 \
              FOR UPDATE SKIP LOCKED"
        );
        let rows = tx
            .query_rows(
                &sql,
                &[
                    &owner_id,
                    &spec.queue,
                    &now_dt,
                    &spec.holder,
                    &spec.lease_token,
                ],
            )
            .map_err(map_adapter_err)?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let current = decode_head(row)?;
        Self::commit_claim_on_head_tx(tx, current, spec)
    }

    fn claim_by_id_tx(
        tx: &mut Tx<'_, '_>,
        correlation_id: Uuid,
        spec: ClaimSpec,
    ) -> Result<Option<CommittedEvent>, KernelError> {
        let current = Self::load_head_tx(tx, correlation_id, true)?.ok_or_else(|| {
            KernelError::NotFound(format!("orchestration `{correlation_id}` not found"))
        })?;
        Self::commit_claim_on_head_tx(tx, current, spec)
    }

    fn renew_lease_tx(
        tx: &mut Tx<'_, '_>,
        correlation_id: Uuid,
        lease_token: Uuid,
        lease_ttl_secs: u64,
        now_unix_ms: i64,
    ) -> Result<Option<OrchestrationHead>, KernelError> {
        let now_dt = ms_to_utc(now_unix_ms)?;
        let ttl_ms = i64::try_from(lease_ttl_secs)
            .map_err(|_| KernelError::Validation("lease ttl overflow".into()))?
            .saturating_mul(1000);
        let next_exp = ms_to_utc(now_unix_ms.saturating_add(ttl_ms))?;
        let sql = format!(
            "UPDATE forge_kernel.orchestrations \
                SET lease_expires_at = GREATEST(lease_expires_at, $1), \
                    updated_at = GREATEST(updated_at, $2, pg_catalog.clock_timestamp()) \
              WHERE correlation_id = $3 \
                AND status = 'leased' \
                AND lease_token = $4 \
                AND lease_expires_at > GREATEST($2, pg_catalog.clock_timestamp()) \
              RETURNING {HEAD_COLUMNS}"
        );
        let rows = tx
            .query_rows(&sql, &[&next_exp, &now_dt, &correlation_id, &lease_token])
            .map_err(map_adapter_err)?;
        rows.first().map(decode_head).transpose()
    }

    fn execute_bound_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        enforce_principals: bool,
        request: KernelStoreRequest,
    ) -> Result<KernelStoreResponse, KernelError> {
        let boundary = visibility_boundary.as_str();
        match request {
            KernelStoreRequest::Start {
                command,
                artifact,
                wakeup,
                now_unix_ms,
            } => {
                if enforce_principals {
                    let cap = required_start_capability(&command.actor_id, &command.node_name);
                    verify_principal_enrolled_tx(
                        tx,
                        owner_id,
                        visibility_boundary,
                        &command.project_alias,
                        &command.actor_id,
                        cap,
                    )?;
                }
                if let Some(existing_head) = Self::load_head_tx(tx, command.correlation_id, true)? {
                    if let Some(existing_ev) = Self::find_event_by_idempotency_tx(
                        tx,
                        command.correlation_id,
                        &command.idempotency_key,
                    )? {
                        if existing_ev.seq == 1 {
                            return Ok(KernelStoreResponse::Committed(CommittedEvent {
                                head: existing_head,
                                event: existing_ev,
                                replayed: true,
                            }));
                        }
                    }
                    return Err(KernelError::Conflict(format!(
                        "orchestration `{}` already exists",
                        command.correlation_id
                    )));
                }
                if let Some(parent_id) = command.parent_correlation_id {
                    if Self::load_head_tx(tx, parent_id, false)?.is_none() {
                        return Err(KernelError::NotFound(format!(
                            "parent orchestration `{parent_id}` not visible"
                        )));
                    }
                }

                let (head, event) = evaluate_start(&command, now_unix_ms)?;
                verify_artifact_entitlement_tx(
                    tx,
                    owner_id,
                    visibility_boundary,
                    event.artifact_sha256.as_deref(),
                    artifact.as_ref(),
                )?;
                if let Some(art) = &artifact {
                    Self::insert_artifact_tx(tx, art)?;
                }
                let created_at = ms_to_utc(head.created_at_ms)?;
                let kind = head.lifecycle_kind.as_str();
                let boundary = head.visibility_boundary.as_str();
                let status = head.status.as_str();
                tx.execute_count(
                    "INSERT INTO forge_kernel.orchestrations ( \
                        correlation_id, parent_correlation_id, owner_id, project_alias, \
                        lifecycle_kind, visibility_boundary, current_stage, status, \
                        assigned_queue, version, last_seq, policy_digest, overview, \
                        created_at, updated_at \
                     ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 1, 1, $10, $11, $12, $12)",
                    &[
                        &head.correlation_id,
                        &head.parent_correlation_id,
                        &head.owner_id,
                        &head.project_alias,
                        &kind,
                        &boundary,
                        &head.current_stage,
                        &status,
                        &head.assigned_queue,
                        &head.policy_digest,
                        &head.overview,
                        &created_at,
                    ],
                )
                .map_err(map_adapter_err)?;
                Self::insert_sub_event_tx(tx, &event)?;
                if let Some(w) = &wakeup {
                    Self::insert_outbox_tx(
                        tx,
                        &head.owner_id,
                        head.correlation_id,
                        event.sub_event_id,
                        w,
                        now_unix_ms,
                    )?;
                }
                Ok(KernelStoreResponse::Committed(CommittedEvent {
                    head,
                    event,
                    replayed: false,
                }))
            }
            KernelStoreRequest::ClaimNext(spec) => {
                Self::claim_next_tx(tx, owner_id, spec).map(KernelStoreResponse::Claimed)
            }
            KernelStoreRequest::ClaimById {
                correlation_id,
                spec,
            } => Self::claim_by_id_tx(tx, correlation_id, spec).map(KernelStoreResponse::Claimed),
            KernelStoreRequest::RenewLease {
                correlation_id,
                lease_token,
                lease_ttl_secs,
                now_unix_ms,
            } => Self::renew_lease_tx(tx, correlation_id, lease_token, lease_ttl_secs, now_unix_ms)
                .map(KernelStoreResponse::LeaseRenewed),
            KernelStoreRequest::Transition {
                correlation_id,
                expected_version,
                expected_last_seq,
                command,
                artifact,
                wakeup,
                now_unix_ms,
            } => {
                let current = Self::load_head_tx(tx, correlation_id, true)?.ok_or_else(|| {
                    KernelError::NotFound(format!("orchestration `{correlation_id}` not found"))
                })?;

                // Stage-1 evidence transitions MUST unconditionally traverse the DB-authenticated
                // `forge_kernel.append_stage1_evidence(...)` path (never raw `sub_events` INSERT,
                // never silent idempotency replay).
                if matches!(
                    command.action,
                    TransitionAction::RecordStageOneEvidence { .. }
                ) {
                    return execute_stage1_evidence_transition_tx(
                        tx,
                        &current,
                        correlation_id,
                        expected_version,
                        expected_last_seq,
                        command,
                        artifact,
                        wakeup,
                        now_unix_ms,
                    )
                    .map(KernelStoreResponse::Committed);
                }

                if enforce_principals {
                    if let Some(cap) =
                        required_transition_capability(&command.actor_id, &command.node_name)
                    {
                        verify_principal_enrolled_tx(
                            tx,
                            owner_id,
                            visibility_boundary,
                            &current.project_alias,
                            &command.actor_id,
                            Some(cap),
                        )?;
                    }
                }
                if let Some(existing_ev) = Self::find_event_by_idempotency_tx(
                    tx,
                    correlation_id,
                    &command.idempotency_key,
                )? {
                    return Ok(KernelStoreResponse::Committed(CommittedEvent {
                        head: current,
                        event: existing_ev,
                        replayed: true,
                    }));
                }
                if current.version != expected_version || current.last_seq != expected_last_seq {
                    return Err(KernelError::Conflict(format!(
                        "stale CAS version on `{correlation_id}` (v{expected_version})",
                    )));
                }
                let (next_head, event) = evaluate_transition(&current, &command, now_unix_ms)?;
                verify_artifact_entitlement_tx(
                    tx,
                    owner_id,
                    visibility_boundary,
                    event.artifact_sha256.as_deref(),
                    artifact.as_ref(),
                )?;
                if let Some(art) = &artifact {
                    Self::insert_artifact_tx(tx, art)?;
                }
                let preserve_lease_expiry = current.status
                    == forge_work::kernel::OrchestrationStatus::Leased
                    && next_head.status == forge_work::kernel::OrchestrationStatus::Leased
                    && current.lease_token == next_head.lease_token
                    && current.lease_expires_at_ms == next_head.lease_expires_at_ms;
                if preserve_lease_expiry {
                    Self::update_head_cas_preserving_lease_expiry_tx(
                        tx,
                        expected_version,
                        expected_last_seq,
                        &next_head,
                    )?;
                } else {
                    Self::update_head_cas_tx(tx, expected_version, expected_last_seq, &next_head)?;
                }
                Self::insert_sub_event_tx(tx, &event)?;
                if let Some(w) = &wakeup {
                    Self::insert_outbox_tx(
                        tx,
                        &next_head.owner_id,
                        correlation_id,
                        event.sub_event_id,
                        w,
                        now_unix_ms,
                    )?;
                }
                Ok(KernelStoreResponse::Committed(CommittedEvent {
                    head: next_head,
                    event,
                    replayed: false,
                }))
            }
            KernelStoreRequest::LoadTimeline {
                correlation_id,
                after_seq,
            } => {
                let head = Self::load_head_tx(tx, correlation_id, false)?.ok_or_else(|| {
                    KernelError::NotFound(format!("orchestration `{correlation_id}` not found"))
                })?;
                let sql = format!(
                    "SELECT {SUB_EVENT_COLUMNS} FROM forge_kernel.sub_events \
                      WHERE correlation_id = $1 AND seq > $2 \
                      ORDER BY seq ASC"
                );
                let rows = tx
                    .query_rows(&sql, &[&correlation_id, &after_seq])
                    .map_err(map_adapter_err)?;
                let mut events = Vec::with_capacity(rows.len());
                for row in &rows {
                    events.push(decode_sub_event(row)?);
                }
                Ok(KernelStoreResponse::Timeline { head, events })
            }
            KernelStoreRequest::ListChildren {
                parent_correlation_id,
            } => {
                let sql = format!(
                    "SELECT {HEAD_COLUMNS} FROM forge_kernel.orchestrations \
                      WHERE parent_correlation_id = $1 \
                      ORDER BY created_at ASC, correlation_id ASC"
                );
                let rows = tx
                    .query_rows(&sql, &[&parent_correlation_id])
                    .map_err(map_adapter_err)?;
                let mut children = Vec::with_capacity(rows.len());
                for row in &rows {
                    children.push(decode_head(row)?);
                }
                Ok(KernelStoreResponse::Children(children))
            }
            KernelStoreRequest::StoreArtifact(art) => {
                Self::insert_artifact_tx(tx, &art)?;
                Ok(KernelStoreResponse::ArtifactStored { sha256: art.sha256 })
            }
            KernelStoreRequest::LoadArtifact { sha256 } => {
                let rows = tx
                    .query_rows(
                        "SELECT a.sha256, a.media_type, a.body \
                           FROM forge_kernel.artifacts a \
                          WHERE a.sha256 = $1 \
                            AND EXISTS ( \
                                SELECT 1 \
                                  FROM forge_kernel.sub_events se \
                                  JOIN forge_kernel.orchestrations o \
                                    ON o.correlation_id = se.correlation_id \
                                 WHERE se.artifact_sha256 = a.sha256 \
                                   AND o.owner_id = $2 \
                                   AND ($3 = 'internal' OR o.visibility_boundary = 'external') \
                            )",
                        &[&sha256, &owner_id, &boundary],
                    )
                    .map_err(map_adapter_err)?;
                let Some(row) = rows.first() else {
                    return Ok(KernelStoreResponse::ArtifactLoaded(None));
                };
                let col = |e: crate::io_client::ColumnError| KernelError::Store(e.to_string());
                let blob = ArtifactBlob {
                    sha256: row.try_get("sha256").map_err(col)?,
                    media_type: row.try_get("media_type").map_err(col)?,
                    body: row.try_get("body").map_err(col)?,
                };
                blob.validate()?;
                Ok(KernelStoreResponse::ArtifactLoaded(Some(blob)))
            }
            KernelStoreRequest::ReserveOutbox {
                relay_session,
                limit,
                lease_ttl_secs,
                now_unix_ms,
            } => {
                let now_dt = ms_to_utc(now_unix_ms)?;
                let ttl_ms = i64::try_from(lease_ttl_secs)
                    .unwrap_or(30)
                    .saturating_mul(1000);
                let reserved_until = ms_to_utc(now_unix_ms.saturating_add(ttl_ms))?;
                let lim = i64::try_from(limit).unwrap_or(32);
                let rows = tx
                    .query_rows(
                        "UPDATE forge_kernel.outbox \
                            SET relay_session = $2, reserved_until = $3 \
                          WHERE outbox_seq IN ( \
                              SELECT ob.outbox_seq FROM forge_kernel.outbox ob \
                               WHERE ob.owner_id = $1 \
                                 AND ob.confirmed_at IS NULL \
                                 AND (ob.reserved_until IS NULL \
                                      OR ob.reserved_until <= $4 \
                                      OR ob.relay_session = $2) \
                                 AND EXISTS ( \
                                     SELECT 1 FROM forge_kernel.orchestrations o \
                                      WHERE o.correlation_id = ob.correlation_id \
                                        AND o.owner_id = $1 \
                                        AND ($6 = 'internal' OR o.visibility_boundary = 'external') \
                                 ) \
                               ORDER BY ob.outbox_seq ASC \
                               LIMIT $5 \
                               FOR UPDATE SKIP LOCKED \
                          ) \
                          RETURNING outbox_seq, owner_id, correlation_id, sub_event_id, \
                                    stream_name, subject, payload, relay_session, \
                                    reserved_until, confirmed_at, created_at",
                        &[
                            &owner_id,
                            &relay_session,
                            &reserved_until,
                            &now_dt,
                            &lim,
                            &boundary,
                        ],
                    )
                    .map_err(map_adapter_err)?;
                let mut out = Vec::with_capacity(rows.len());
                for r in &rows {
                    out.push(decode_outbox(r)?);
                }
                out.sort_by_key(|r| r.outbox_seq);
                Ok(KernelStoreResponse::OutboxReserved(out))
            }
            KernelStoreRequest::ConfirmOutbox {
                relay_session,
                outbox_seqs,
                now_unix_ms,
            } => {
                let confirmed_dt = ms_to_utc(now_unix_ms)?;
                let count = tx
                    .execute_count(
                        "UPDATE forge_kernel.outbox ob \
                            SET confirmed_at = $3 \
                          WHERE ob.owner_id = $1 \
                            AND ob.relay_session = $2 \
                            AND ob.confirmed_at IS NULL \
                            AND ob.outbox_seq = ANY($4) \
                            AND EXISTS ( \
                                SELECT 1 FROM forge_kernel.orchestrations o \
                                 WHERE o.correlation_id = ob.correlation_id \
                                   AND o.owner_id = $1 \
                                   AND ($5 = 'internal' OR o.visibility_boundary = 'external') \
                            )",
                        &[
                            &owner_id,
                            &relay_session,
                            &confirmed_dt,
                            &outbox_seqs,
                            &boundary,
                        ],
                    )
                    .map_err(map_adapter_err)?;
                Ok(KernelStoreResponse::OutboxConfirmed {
                    confirmed_count: usize::try_from(count).unwrap_or(0),
                })
            }
            KernelStoreRequest::PruneOutbox { limit } => {
                let lim = i64::try_from(limit).unwrap_or(32);
                let count = tx
                    .execute_count(
                        "DELETE FROM forge_kernel.outbox \
                          WHERE outbox_seq IN ( \
                              SELECT ob.outbox_seq FROM forge_kernel.outbox ob \
                               WHERE ob.owner_id = $1 \
                                 AND ob.confirmed_at IS NOT NULL \
                                 AND EXISTS ( \
                                     SELECT 1 FROM forge_kernel.orchestrations o \
                                      WHERE o.correlation_id = ob.correlation_id \
                                        AND o.owner_id = $1 \
                                        AND ($3 = 'internal' OR o.visibility_boundary = 'external') \
                                 ) \
                               ORDER BY ob.outbox_seq ASC \
                               LIMIT $2 \
                          )",
                        &[&owner_id, &lim, &boundary],
                    )
                    .map_err(map_adapter_err)?;
                Ok(KernelStoreResponse::OutboxPruned {
                    pruned_count: usize::try_from(count).unwrap_or(0),
                })
            }
        }
    }
}

const RESTART_STAGE: &str = "restart_requested";
const RESTART_ACTOR: &str = "forge-release-orchestrator";
const RESTART_LEASE_SECS: u64 = 900;
const RESTART_ROWS: &str = "FROM forge_kernel.orchestrations o
    JOIN forge_kernel.sub_events e ON e.correlation_id = o.correlation_id AND e.seq = 1
    WHERE o.owner_id = $1 AND o.lifecycle_kind = 'release_promotion'
      AND o.visibility_boundary = 'internal' AND o.project_alias = 'homelab'
      AND e.node_name = 'release.service.restart_requested'
      AND e.actor_id = 'forge_service_stager'";

impl PgKernelStore {
    /// Runs the restart-only RPC against the same owner and FSM as staging.
    pub fn recover_restart(
        &self,
        request: RestartRecoveryRequest,
        now_unix_ms: i64,
    ) -> Result<RestartRecoveryResponse, KernelError> {
        use RestartRecoveryResponse as Response;
        ms_to_utc(now_unix_ms)?;
        self.run_tx_with_mode(TransactionMode::Default, |tx| {
            let (event_id, epoch, settlement) = match request {
                RestartRecoveryRequest::Enumerate { after } => {
                    let sql = format!(
                        "SELECT e.sub_event_id, o.version, o.overview {RESTART_ROWS}
                         AND o.current_stage = 'restart_requested'
                         AND o.status IN ('queued', 'leased')
                         AND ($2::uuid IS NULL OR e.sub_event_id > $2)
                         ORDER BY e.sub_event_id LIMIT 3"
                    );
                    let rows = tx
                        .query_rows(&sql, &[&self.owner_id, &after])
                        .map_err(map_adapter_err)?;
                    let column =
                        |err: crate::io_client::ColumnError| KernelError::Store(err.to_string());
                    let records = rows
                        .iter()
                        .map(|row| {
                            let input = row.try_get("overview").map_err(column)?;
                            Ok(RestartRecord {
                                event_id: row.try_get("sub_event_id").map_err(column)?,
                                epoch: row.try_get("version").map_err(column)?,
                                input: serde_json::from_value(input)
                                    .map_err(|err| KernelError::Store(err.to_string()))?,
                            })
                        })
                        .collect::<Result<_, KernelError>>()?;
                    return Ok(Response::Records { records });
                }
                RestartRecoveryRequest::Claim { event_id, epoch } => (event_id, epoch, None),
                RestartRecoveryRequest::Transition { claim, outcome } => (
                    claim.event_id,
                    Some(claim.epoch),
                    Some((claim.token, outcome)),
                ),
            };
            let sql = format!(
                "SELECT o.correlation_id {RESTART_ROWS} AND e.sub_event_id = $2 FOR UPDATE OF o"
            );
            let rows = tx
                .query_rows(&sql, &[&self.owner_id, &event_id])
                .map_err(map_adapter_err)?;
            let Some(row) = rows.first() else {
                return Ok(Response::Rejected);
            };
            let correlation_id =
                row.try_get("correlation_id")
                    .map_err(|err: crate::io_client::ColumnError| {
                        KernelError::Store(err.to_string())
                    })?;
            let head = Self::load_head_tx(tx, correlation_id, false)?
                .ok_or_else(|| KernelError::Store("locked restart row disappeared".into()))?;
            if head.current_stage != RESTART_STAGE {
                return Ok(if settlement.is_none() && epoch.is_none() {
                    Response::Terminal
                } else {
                    Response::Rejected
                });
            }
            if epoch.is_some_and(|value| head.version != value) {
                return Ok(Response::Rejected);
            }
            let queue = head
                .assigned_queue
                .clone()
                .filter(|queue| queue.starts_with("orchestrator.restart."))
                .ok_or_else(|| KernelError::Store("missing restart queue".into()))?;
            let token = Uuid::new_v4();
            let action = match settlement {
                None => {
                    if head.status != OrchestrationStatus::Queued
                        && !(head.status == OrchestrationStatus::Leased
                            && head
                                .lease_expires_at_ms
                                .is_some_and(|expires| expires <= now_unix_ms))
                    {
                        return Ok(Response::Unavailable);
                    }
                    TransitionAction::AcquireLease {
                        stage: RESTART_STAGE.into(),
                        queue,
                        holder: RESTART_ACTOR.into(),
                        lease_token: token,
                        lease_ttl_secs: RESTART_LEASE_SECS,
                    }
                }
                Some((prior, outcome)) => {
                    if head.status != OrchestrationStatus::Leased
                        || head.lease_token != Some(prior)
                        || !head
                            .lease_expires_at_ms
                            .is_some_and(|expires| expires > now_unix_ms)
                    {
                        return Ok(Response::Rejected);
                    }
                    match outcome {
                        RestartRecoveryOutcome::Completed => TransitionAction::CompleteSucceeded {
                            lease_token: Some(prior),
                            final_stage: "restart_completed".into(),
                            result_revision: None,
                            summary: "release restart completed".into(),
                            usage: None,
                        },
                        RestartRecoveryOutcome::Failed => TransitionAction::CompleteFailed {
                            lease_token: Some(prior),
                            final_stage: "restart_failed".into(),
                            error_code: "release_restart_failed".into(),
                            detail: "release restart failed".into(),
                            usage: None,
                        },
                        RestartRecoveryOutcome::Retry => TransitionAction::EnqueueStage {
                            stage: RESTART_STAGE.into(),
                            queue,
                            reason: Some("release restart retry".into()),
                        },
                    }
                }
            };
            let input = if matches!(action, TransitionAction::AcquireLease { .. }) {
                Some(
                    serde_json::from_value(head.overview.clone())
                        .map_err(|err| KernelError::Store(err.to_string()))?,
                )
            } else {
                None
            };
            let response = Self::execute_bound_tx(
                tx,
                &self.owner_id,
                self.visibility_boundary,
                self.enforce_principals,
                KernelStoreRequest::Transition {
                    correlation_id,
                    expected_version: head.version,
                    expected_last_seq: head.last_seq,
                    command: TransitionCommand {
                        sub_event_id: token,
                        node_name: "release.service.restart_recovery".into(),
                        actor_id: RESTART_ACTOR.into(),
                        idempotency_key: token.to_string(),
                        causation_ids: vec![event_id],
                        artifact_sha256: None,
                        action,
                    },
                    artifact: None,
                    wakeup: None,
                    now_unix_ms,
                },
            )?;
            let KernelStoreResponse::Committed(committed) = response else {
                return Err(KernelError::Store(
                    "missing restart transition receipt".into(),
                ));
            };
            Ok(if let Some(input) = input {
                Response::Claimed {
                    claim: RestartClaim {
                        event_id,
                        epoch: committed.head.version,
                        token,
                    },
                    input,
                }
            } else {
                Response::Transitioned
            })
        })
    }
}

impl IoClient for PgKernelStore {
    type Request = KernelStoreRequest;
    type Response = KernelStoreResponse;
    type Error = KernelError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        Self::prevalidate_request(&self.owner_id, self.visibility_boundary, &request)?;
        let owner = self.owner_id.clone();
        let boundary = self.visibility_boundary;
        let enforce_principals = self.enforce_principals;
        let mode = match request {
            KernelStoreRequest::LoadTimeline { .. } => TransactionMode::RepeatableRead,
            _ => TransactionMode::Default,
        };
        self.run_tx_with_mode(mode, |tx| {
            Self::execute_bound_tx(tx, &owner, boundary, enforce_principals, request)
        })
    }
}
