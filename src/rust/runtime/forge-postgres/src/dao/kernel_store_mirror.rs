//! Mirror-path `PgKernelStore` helpers for monotonic visibility repair and exact SQL lease authority.

use super::kernel_store::{PgKernelStore, HEAD_COLUMNS};
use super::kernel_store_rows::{decode_head, map_adapter_err, ms_to_utc};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_work::kernel::{
    evaluate_transition, ClaimSpec, CommittedEvent, KernelError, OrchestrationHead,
    TransitionAction, TransitionCommand, VisibilityBoundary,
};
use uuid::Uuid;

impl PgKernelStore {
    /// Monotonically reclassify an orchestration head (and any direct child orchestrations)
    /// from `internal` to `external` when authoritative evidence confirms external visibility.
    /// Never downgrades an `external` row to `internal`.
    pub(crate) fn promote_boundary_to_external_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        correlation_id: Uuid,
    ) -> Result<(), KernelError> {
        Self::bind_rls_scope_tx(tx, owner_id, VisibilityBoundary::Internal)?;
        tx.execute_count(
            "UPDATE forge_kernel.orchestrations \
                SET visibility_boundary = 'external' \
              WHERE owner_id = $1 \
                AND visibility_boundary = 'internal' \
                AND (correlation_id = $2 OR parent_correlation_id = $2)",
            &[&owner_id, &correlation_id],
        )
        .map_err(map_adapter_err)?;
        Ok(())
    }

    pub(super) fn update_head_cas_with_exact_expiry_tx(
        tx: &mut Tx<'_, '_>,
        expected_version: i64,
        expected_last_seq: i64,
        next: &OrchestrationHead,
        lease_exp: Option<DateTime<Utc>>,
    ) -> Result<(), KernelError> {
        let status = next.status.as_str();
        let updated_at = ms_to_utc(next.updated_at_ms)?;
        let completed_at = next.completed_at_ms.map(ms_to_utc).transpose()?;
        let affected = tx
            .execute_count(
                "UPDATE forge_kernel.orchestrations \
                    SET current_stage = $1, status = $2, assigned_queue = $3, \
                        lease_holder = $4, lease_token = $5, lease_expires_at = $6, \
                        version = $7, last_seq = $8, overview = $9, \
                        updated_at = $10, completed_at = $11 \
                  WHERE correlation_id = $12 AND version = $13 AND last_seq = $14",
                &[
                    &next.current_stage,
                    &status,
                    &next.assigned_queue,
                    &next.lease_holder,
                    &next.lease_token,
                    &lease_exp,
                    &next.version,
                    &next.last_seq,
                    &next.overview,
                    &updated_at,
                    &completed_at,
                    &next.correlation_id,
                    &expected_version,
                    &expected_last_seq,
                ],
            )
            .map_err(map_adapter_err)?;
        if affected != 1 {
            return Err(KernelError::Conflict(format!(
                "CAS rejected for `{}` at v{expected_version}/s{expected_last_seq}",
                next.correlation_id
            )));
        }
        Ok(())
    }

    pub(super) fn update_head_cas_preserving_lease_expiry_tx(
        tx: &mut Tx<'_, '_>,
        expected_version: i64,
        expected_last_seq: i64,
        next: &OrchestrationHead,
    ) -> Result<(), KernelError> {
        let status = next.status.as_str();
        let updated_at = ms_to_utc(next.updated_at_ms)?;
        let completed_at = next.completed_at_ms.map(ms_to_utc).transpose()?;
        let affected = tx
            .execute_count(
                "UPDATE forge_kernel.orchestrations \
                    SET current_stage = $1, status = $2, assigned_queue = $3, \
                        lease_holder = $4, lease_token = $5, \
                        version = $6, last_seq = $7, overview = $8, \
                        updated_at = $9, completed_at = $10 \
                  WHERE correlation_id = $11 AND version = $12 AND last_seq = $13",
                &[
                    &next.current_stage,
                    &status,
                    &next.assigned_queue,
                    &next.lease_holder,
                    &next.lease_token,
                    &next.version,
                    &next.last_seq,
                    &next.overview,
                    &updated_at,
                    &completed_at,
                    &next.correlation_id,
                    &expected_version,
                    &expected_last_seq,
                ],
            )
            .map_err(map_adapter_err)?;
        if affected != 1 {
            return Err(KernelError::Conflict(format!(
                "CAS rejected for `{}` at v{expected_version}/s{expected_last_seq}",
                next.correlation_id
            )));
        }
        Ok(())
    }

    fn commit_exact_expiry_claim_tx(
        tx: &mut Tx<'_, '_>,
        current: OrchestrationHead,
        spec: ClaimSpec,
        causation_ids: Vec<Uuid>,
        authoritative_lease_expires_at: DateTime<Utc>,
    ) -> Result<Option<CommittedEvent>, KernelError> {
        let cmd = TransitionCommand {
            sub_event_id: spec.sub_event_id,
            node_name: spec.node_name,
            actor_id: spec.holder.clone(),
            idempotency_key: spec.idempotency_key,
            causation_ids,
            artifact_sha256: None,
            action: TransitionAction::AcquireLease {
                stage: current.current_stage.clone(),
                queue: spec.queue,
                holder: spec.holder,
                lease_token: spec.lease_token,
                lease_ttl_secs: spec.lease_ttl_secs,
            },
        };
        let (mut next_head, event) = evaluate_transition(&current, &cmd, spec.now_unix_ms)?;
        next_head.lease_expires_at_ms = Some(authoritative_lease_expires_at.timestamp_millis());
        Self::update_head_cas_with_exact_expiry_tx(
            tx,
            current.version,
            current.last_seq,
            &next_head,
            Some(authoritative_lease_expires_at),
        )?;
        Self::insert_sub_event_tx(tx, &event)?;
        Ok(Some(CommittedEvent {
            head: next_head,
            event,
            replayed: false,
        }))
    }

    /// Claim `correlation_id` inside an active transaction, persisting the exact SQL-returned
    /// `authoritative_lease_expires_at` timestamp instead of deriving expiry from a local TTL.
    pub(crate) fn claim_by_id_at_expiry_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        correlation_id: Uuid,
        spec: ClaimSpec,
        authoritative_lease_expires_at: DateTime<Utc>,
    ) -> Result<Option<CommittedEvent>, KernelError> {
        Self::bind_rls_scope_tx(tx, owner_id, visibility_boundary)?;
        let current = Self::load_head_tx(tx, correlation_id, true)?.ok_or_else(|| {
            KernelError::NotFound(format!("orchestration `{correlation_id}` not found"))
        })?;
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
            let head = Self::renew_lease_until_in_tx(
                tx,
                owner_id,
                visibility_boundary,
                current.correlation_id,
                spec.lease_token,
                authoritative_lease_expires_at,
            )?
            .unwrap_or(current);
            return Ok(Some(CommittedEvent {
                head,
                event: existing,
                replayed: true,
            }));
        }

        Self::commit_exact_expiry_claim_tx(
            tx,
            current,
            spec,
            Vec::new(),
            authoritative_lease_expires_at,
        )
    }

    /// Recover a mirror lease for `correlation_id` inside an active transaction after SQL has
    /// authoritatively verified/committed the live lease for `(spec.holder, spec.lease_token)`.
    ///
    /// Unlike `claim_by_id_at_expiry_in_tx` (which remains strict for normal claims), if the
    /// original claim event is retained in `forge_kernel.sub_events` while the head was requeued:
    /// - Foreign claims (mismatching queue, holder, lease_token, or event kind) are still rejected.
    /// - Matching retained claims rotate the recovery event's `idempotency_key` and `sub_event_id`
    ///   from `current.last_seq` with `causation_ids = [existing.sub_event_id]`, preserving history.
    pub(crate) fn recover_claim_by_id_at_expiry_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        correlation_id: Uuid,
        mut spec: ClaimSpec,
        authoritative_lease_expires_at: DateTime<Utc>,
    ) -> Result<Option<CommittedEvent>, KernelError> {
        Self::bind_rls_scope_tx(tx, owner_id, visibility_boundary)?;
        let current = Self::load_head_tx(tx, correlation_id, true)?.ok_or_else(|| {
            KernelError::NotFound(format!("orchestration `{correlation_id}` not found"))
        })?;
        let mut causation_ids = Vec::new();
        if let Some(existing) =
            Self::find_event_by_idempotency_tx(tx, current.correlation_id, &spec.idempotency_key)?
        {
            if !Self::claim_matches_event(&spec, &existing) {
                return Err(KernelError::Conflict(format!(
                    "claim idempotency_key `{}` already committed for a different event",
                    spec.idempotency_key
                )));
            }
            if Self::claim_lease_still_active(&current, &spec) {
                let head = Self::renew_lease_until_in_tx(
                    tx,
                    owner_id,
                    visibility_boundary,
                    current.correlation_id,
                    spec.lease_token,
                    authoritative_lease_expires_at,
                )?
                .unwrap_or(current);
                return Ok(Some(CommittedEvent {
                    head,
                    event: existing,
                    replayed: true,
                }));
            }
            let suffix = format!(":recover:{}", current.last_seq);
            let rotated_key = if spec.idempotency_key.len() + suffix.len() <= 128 {
                format!("{}{}", spec.idempotency_key, suffix)
            } else {
                let keep = 128usize.saturating_sub(suffix.len());
                format!("{}{}", &spec.idempotency_key[..keep], suffix)
            };
            spec.sub_event_id = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!(
                    "recover:{}:{}:{}",
                    current.correlation_id, spec.idempotency_key, current.last_seq
                )
                .as_bytes(),
            );
            spec.idempotency_key = rotated_key;
            causation_ids.push(existing.sub_event_id);
        }

        Self::commit_exact_expiry_claim_tx(
            tx,
            current,
            spec,
            causation_ids,
            authoritative_lease_expires_at,
        )
    }

    /// Reconcile an active leased head inside `tx` to the exact SQL-returned
    /// `authoritative_lease_expires_at` (extending up OR reconciling an overlong
    /// pre-fix mirror down), fenced against `pg_catalog.clock_timestamp()`.
    pub(crate) fn renew_lease_until_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        visibility_boundary: VisibilityBoundary,
        correlation_id: Uuid,
        lease_token: Uuid,
        authoritative_lease_expires_at: DateTime<Utc>,
    ) -> Result<Option<OrchestrationHead>, KernelError> {
        Self::bind_rls_scope_tx(tx, owner_id, visibility_boundary)?;
        let sql = format!(
            "UPDATE forge_kernel.orchestrations \
                SET lease_expires_at = $1, \
                    updated_at = GREATEST(updated_at, pg_catalog.clock_timestamp()) \
              WHERE correlation_id = $2 \
                AND status = 'leased' \
                AND lease_token = $3 \
                AND lease_expires_at > pg_catalog.clock_timestamp() \
              RETURNING {HEAD_COLUMNS}"
        );
        let rows = tx
            .query_rows(
                &sql,
                &[
                    &authoritative_lease_expires_at,
                    &correlation_id,
                    &lease_token,
                ],
            )
            .map_err(map_adapter_err)?;
        rows.first().map(decode_head).transpose()
    }
}
