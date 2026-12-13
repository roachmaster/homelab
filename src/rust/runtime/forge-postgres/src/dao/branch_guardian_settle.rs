//! Settlement transaction and `IoClient` implementation for `PgGuardianStore`.

use super::{bind_internal_rls, refusal_reason_str, PgGuardianStore};
use crate::dao::defect_dlq::PgDefectDlqStore;
use crate::io_client::{execute_transaction, DatabaseRow, TransactionMode};
use crate::tx::Tx;
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::dlq::{DefectRecord, DefectStatus, DefectTier};
use forge_work::branch_guardian::routes::GUARDIAN_PRINCIPAL;
use forge_work::branch_guardian::{
    BranchPublished, Decision, GuardianError, Notification, Revision, StoreRequest, StoreResponse,
    Turn, VerificationOrder,
};
use forge_work::event_delivery::{DeliveryEvent, DeliveryKind};
use serde_json::{json, Value};
use uuid::Uuid;

impl PgGuardianStore {
    pub(super) fn settle_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        turn: &Turn,
        event: &BranchPublished,
        decision: &Decision,
        notifications: &[Notification],
    ) -> Result<(), GuardianError> {
        bind_internal_rls(tx, owner_id)?;
        let orch_rows = tx
            .query_rows(
                "SELECT last_seq, overview->>'tier' \
                   FROM forge_kernel.orchestrations \
                  WHERE owner_id = $1 AND correlation_id = $2 \
                    FOR UPDATE",
                &[&owner_id, &turn.id],
            )
            .map_err(|_| GuardianError::Port)?;
        let Some(orch_row) = orch_rows.first() else {
            return Err(GuardianError::Contract);
        };
        let last_seq: i64 = orch_row.get(0);
        let tier: Option<String> = orch_row.get(1);
        let tier = tier.ok_or(GuardianError::Contract)?;
        let tier_str = tier.as_str();

        let mut precheck_receipt = None;
        let (stage_name, status_name, next_overview) = match decision {
            Decision::Echo => {
                Self::clear_active_turn_tx(tx, owner_id, project_alias, tier_str, turn.id)?;
                (
                    "echo",
                    "succeeded",
                    json!({
                        "tier": tier_str,
                        "decision": "echo",
                        "ref_name": event.ref_name,
                        "after_oid": event.after_oid,
                        "healthy_oid": turn.healthy.oid,
                        "healthy_tree_sha": turn.healthy.tree,
                    }),
                )
            }
            Decision::Promoted(rev) => {
                Self::advance_anchor_tx(
                    tx,
                    owner_id,
                    project_alias,
                    tier_str,
                    turn.id,
                    rev,
                    "promoted",
                )?;
                if tier_str == "main" {
                    if let Some(open) = &turn.open_defect {
                        tx.execute_count(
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
                            &[&rev.oid, &owner_id, &open.defect_id],
                        )
                        .map_err(|_| GuardianError::Port)?;
                    }
                }
                (
                    "promoted",
                    "succeeded",
                    json!({
                        "tier": tier_str,
                        "decision": "promoted",
                        "ref_name": event.ref_name,
                        "after_oid": event.after_oid,
                        "promoted_oid": rev.oid,
                        "promoted_tree": rev.tree,
                        "author": turn.author,
                        "source_branch": turn.source_branch,
                    }),
                )
            }
            Decision::Quarantined { restored, failure } => {
                let precheck_notice = notifications
                    .iter()
                    .find(|notice| notice.stream == "FORGE_DEFECTS");
                let is_precheck = tier_str == "main"
                    && precheck_notice.is_some()
                    && turn.open_defect.as_ref().is_some_and(|d| {
                        d.required_order.rank() > VerificationOrder::MainEmbeddedE2e.rank()
                    });
                if is_precheck {
                    Self::clear_active_turn_tx(tx, owner_id, project_alias, tier_str, turn.id)?;
                    if let Some(open) = &turn.open_defect {
                        let payload: Value = serde_json::from_slice(
                            &precheck_notice.ok_or(GuardianError::Contract)?.payload,
                        )
                        .map_err(|_| GuardianError::Contract)?;
                        precheck_receipt = Some(
                            PgDefectDlqStore::record_precheck_failure_in_tx(
                                tx,
                                owner_id,
                                open.defect_id,
                                payload["candidate_tree_sha"].as_str(),
                            )
                            .map_err(|_| GuardianError::Port)?
                            .1,
                        );
                    }
                } else {
                    Self::advance_anchor_tx(
                        tx,
                        owner_id,
                        project_alias,
                        tier_str,
                        turn.id,
                        restored,
                        "rewound",
                    )?;
                    let required_order: i16 = match tier_str {
                        "main" => 2,
                        "rc" => 3,
                        _ => return Err(GuardianError::Contract),
                    };
                    let defect_source = match tier_str {
                        "main" => event.ref_name.clone(),
                        "rc" => turn.source_branch.clone().ok_or(GuardianError::Contract)?,
                        _ => return Err(GuardianError::Contract),
                    };
                    let defect_id = Uuid::new_v5(&turn.id, b"branch_defect");
                    tx.execute_count(
                        "INSERT INTO forge_kernel.branch_defects ( \
                             defect_id, owner_id, project_alias, guardian_turn_id, \
                             failed_tier, required_order, healthy_anchor_oid, healthy_tree_sha, \
                             culprit_oid, author_agent, source_branch, repro_target, \
                             failure_summary, failure_artifact_sha256 \
                         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
                         ON CONFLICT (owner_id, project_alias, failed_tier, culprit_oid) \
                         DO UPDATE SET \
                             guardian_turn_id = EXCLUDED.guardian_turn_id, \
                             healthy_anchor_oid = EXCLUDED.healthy_anchor_oid, \
                             healthy_tree_sha = EXCLUDED.healthy_tree_sha, \
                             repro_target = EXCLUDED.repro_target, \
                             failure_summary = EXCLUDED.failure_summary, \
                             failure_artifact_sha256 = EXCLUDED.failure_artifact_sha256, \
                             updated_at = pg_catalog.clock_timestamp()",
                        &[
                            &defect_id,
                            &owner_id,
                            &project_alias,
                            &turn.id,
                            &tier_str,
                            &required_order,
                            &turn.healthy.oid,
                            &turn.healthy.tree,
                            &event.after_oid,
                            &turn.author,
                            &defect_source,
                            &failure.repro_target,
                            &failure.summary,
                            &failure.artifact_sha256,
                        ],
                    )
                    .map_err(|_| GuardianError::Port)?;
                }
                (
                    "quarantined",
                    "failed",
                    json!({
                        "tier": tier_str,
                        "decision": "quarantined",
                        "precheck": is_precheck,
                        "ref_name": event.ref_name,
                        "culprit_oid": event.after_oid,
                        "restored_oid": restored.oid,
                        "restored_tree": restored.tree,
                        "repro_target": failure.repro_target,
                        "failure_artifact_sha256": failure.artifact_sha256,
                    }),
                )
            }
            Decision::Excised { restored } => {
                Self::advance_anchor_tx(
                    tx,
                    owner_id,
                    project_alias,
                    tier_str,
                    turn.id,
                    restored,
                    "excised_rollback",
                )?;
                tx.execute_count(
                    "UPDATE forge_kernel.branch_defects \
                        SET excise_turn_id = $1, \
                            updated_at = pg_catalog.clock_timestamp() \
                      WHERE owner_id = $2 \
                        AND project_alias = $3 \
                        AND failed_tier = 'rc' \
                        AND culprit_oid = $4",
                    &[&turn.id, &owner_id, &project_alias, &event.after_oid],
                )
                .map_err(|_| GuardianError::Port)?;
                (
                    "excised",
                    "succeeded",
                    json!({
                        "tier": tier_str,
                        "decision": "excised",
                        "culprit_oid": event.after_oid,
                        "restored_oid": restored.oid,
                        "restored_tree": restored.tree,
                    }),
                )
            }
            Decision::Refused { reason } => {
                Self::clear_active_turn_tx(tx, owner_id, project_alias, tier_str, turn.id)?;
                (
                    "refused",
                    "failed",
                    json!({
                        "tier": tier_str,
                        "decision": "refused",
                        "reason": refusal_reason_str(*reason),
                        "ref_name": event.ref_name,
                        "after_oid": event.after_oid,
                    }),
                )
            }
        };

        let deliveries = notifications
            .iter()
            .map(|notice| {
                let mut delivery = DeliveryEvent::from_payload(&notice.payload)
                    .map_err(|_| GuardianError::Contract)?;
                if delivery.stream() != notice.stream || delivery.subject() != notice.subject {
                    return Err(GuardianError::Contract);
                }
                if let (DeliveryKind::BranchDefectNotice(defect), Some(receipt)) =
                    (&mut delivery.kind, &precheck_receipt)
                {
                    let notification = receipt
                        .notification
                        .as_ref()
                        .ok_or(GuardianError::Contract)?;
                    defect.target = notification
                        .subject
                        .rsplit('.')
                        .next()
                        .ok_or(GuardianError::Contract)?
                        .into();
                    defect.repair_attempts = Some(receipt.repair_attempts);
                    defect.attempt_remaining =
                        receipt.max_attempts.saturating_sub(receipt.repair_attempts);
                    defect.status = Some(receipt.status.as_str().into());
                    if delivery.subject() != notification.subject {
                        return Err(GuardianError::Contract);
                    }
                }
                let bytes = delivery.to_payload().map_err(|_| GuardianError::Contract)?;
                let payload =
                    serde_json::from_slice::<Value>(&bytes).map_err(|_| GuardianError::Contract)?;
                Ok((delivery, payload))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let extra_events = i64::try_from(deliveries.len().saturating_sub(1))
            .map_err(|_| GuardianError::Contract)?;
        let next_seq = last_seq
            .checked_add(extra_events + 1)
            .ok_or(GuardianError::Contract)?;
        tx.execute_count(
            "UPDATE forge_kernel.orchestrations \
                SET current_stage = $1, \
                    status = $2, \
                    last_seq = $3, \
                    version = version + 1, \
                    overview = $4, \
                    updated_at = pg_catalog.clock_timestamp(), \
                    completed_at = pg_catalog.clock_timestamp() \
              WHERE owner_id = $5 AND correlation_id = $6",
            &[
                &stage_name,
                &status_name,
                &next_seq,
                &next_overview,
                &owner_id,
                &turn.id,
            ],
        )
        .map_err(|_| GuardianError::Port)?;

        // Each relay confirmation is keyed by event_id == sub_event_id.
        // Attach the last notice to the terminal event and give earlier notices their own stage event.
        for (offset, (delivery, payload)) in
            deliveries.iter().take(extra_events as usize).enumerate()
        {
            let seq = last_seq + offset as i64 + 1;
            let key = format!("guardian-notification:{}", delivery.event_id);
            tx.execute_count(
                "INSERT INTO forge_kernel.sub_events ( \
                     correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                     actor_id, idempotency_key, causation_ids, payload \
                 ) VALUES ($1, $2, $3, 'stage', 'branch_guardian', 'notification', \
                           $4, $5, '{}'::uuid[], $6)",
                &[
                    &turn.id,
                    &seq,
                    &delivery.event_id,
                    &GUARDIAN_PRINCIPAL,
                    &key,
                    payload,
                ],
            )
            .map_err(|_| GuardianError::Port)?;
        }
        let sub_event_id = deliveries
            .last()
            .map_or_else(Uuid::new_v4, |(event, _)| event.event_id);
        let idempotency_key = format!("guardian-settle:{}", turn.id);
        tx.execute_count(
            "INSERT INTO forge_kernel.sub_events ( \
                 correlation_id, seq, sub_event_id, node_role, node_kind, node_name, \
                 actor_id, idempotency_key, causation_ids, artifact_sha256, payload \
             ) VALUES ($1, $2, $3, 'terminal', 'branch_guardian', $4, \
                       $5, $6, '{}'::uuid[], NULL, $7)",
            &[
                &turn.id,
                &next_seq,
                &sub_event_id,
                &stage_name,
                &GUARDIAN_PRINCIPAL,
                &idempotency_key,
                &next_overview,
            ],
        )
        .map_err(|_| GuardianError::Port)?;

        for (delivery, payload) in deliveries {
            let stream = delivery.stream();
            let subject = delivery.subject();
            tx.execute_count(
                "INSERT INTO forge_kernel.outbox ( \
                     owner_id, correlation_id, sub_event_id, stream_name, subject, payload \
                 ) VALUES ($1, $2, $3, $4, $5, $6)",
                &[
                    &owner_id,
                    &turn.id,
                    &delivery.event_id,
                    &stream,
                    &subject,
                    &payload,
                ],
            )
            .map_err(|_| GuardianError::Port)?;
        }
        Ok(())
    }

    fn clear_active_turn_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        tier: &str,
        turn_id: Uuid,
    ) -> Result<(), GuardianError> {
        let updated = tx
            .execute_count(
                "UPDATE forge_kernel.branch_anchors \
                    SET active_turn_id = NULL, \
                        active_candidate_oid = NULL, \
                        updated_at = pg_catalog.clock_timestamp() \
                  WHERE owner_id = $1 \
                    AND project_alias = $2 \
                    AND branch_tier = $3 \
                    AND active_turn_id = $4",
                &[&owner_id, &project_alias, &tier, &turn_id],
            )
            .map_err(|_| GuardianError::Port)?;
        if updated != 1 {
            return Err(GuardianError::Contract);
        }
        Ok(())
    }

    fn advance_anchor_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        project_alias: &str,
        tier: &str,
        turn_id: Uuid,
        revision: &Revision,
        action: &str,
    ) -> Result<(), GuardianError> {
        let updated = tx
            .execute_count(
                "UPDATE forge_kernel.branch_anchors \
                    SET healthy_oid = $1, \
                        healthy_tree_sha = $2, \
                        anchor_epoch = CASE WHEN healthy_oid <> $1 THEN anchor_epoch + 1 ELSE anchor_epoch END, \
                        active_turn_id = NULL, \
                        active_candidate_oid = NULL, \
                        last_action = $3, \
                        updated_at = pg_catalog.clock_timestamp() \
                  WHERE owner_id = $4 \
                    AND project_alias = $5 \
                    AND branch_tier = $6 \
                    AND active_turn_id = $7",
                &[
                    &revision.oid,
                    &revision.tree,
                    &action,
                    &owner_id,
                    &project_alias,
                    &tier,
                    &turn_id,
                ],
            )
            .map_err(|_| GuardianError::Port)?;
        if updated != 1 {
            return Err(GuardianError::Contract);
        }
        Ok(())
    }
}

pub(super) fn decode_defect_for_guardian(row: &DatabaseRow) -> Result<DefectRecord, GuardianError> {
    let failed_tier_raw: String = row.get(4);
    let failed_tier = DefectTier::parse(&failed_tier_raw).ok_or(GuardianError::Contract)?;
    let status_raw: String = row.get(14);
    let status = DefectStatus::parse(&status_raw).ok_or(GuardianError::Contract)?;
    let lease_expires_at: Option<chrono::DateTime<chrono::Utc>> = row.get(17);
    let repair_attempts: i16 = row.get(18);
    let max_attempts: i16 = row.get(19);
    let no_progress_streak: i16 = row.get(20);
    let created_at: chrono::DateTime<chrono::Utc> = row.get(23);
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
        repair_attempts: u16::try_from(repair_attempts).map_err(|_| GuardianError::Contract)?,
        max_attempts: u16::try_from(max_attempts).map_err(|_| GuardianError::Contract)?,
        no_progress_streak: u16::try_from(no_progress_streak)
            .map_err(|_| GuardianError::Contract)?,
        last_attempt_tree_sha: row.get(21),
        resolved_by_oid: row.get(22),
        created_at_unix_ms: created_at.timestamp_millis(),
    })
}

impl IoClient for PgGuardianStore {
    type Request = StoreRequest;
    type Response = StoreResponse;
    type Error = GuardianError;

    fn execute(&self, request: StoreRequest) -> Result<StoreResponse, GuardianError> {
        let owner = self.owner_id.clone();
        let project = self.project_alias.clone();
        let mut outcome: Result<StoreResponse, GuardianError> = Err(GuardianError::Contract);
        let tx_res =
            execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
                let res = match &request {
                    StoreRequest::Claim { config, event } => {
                        Self::claim_tx(tx, &owner, &project, *config, event)
                            .map(StoreResponse::Claimed)
                    }
                    StoreRequest::Settle {
                        turn,
                        event,
                        decision,
                        notifications,
                    } => {
                        Self::settle_tx(tx, &owner, &project, turn, event, decision, notifications)
                            .map(|()| StoreResponse::Settled)
                    }
                };
                match res {
                    Ok(resp) => {
                        outcome = Ok(resp);
                        Ok(())
                    }
                    Err(err) => {
                        outcome = Err(err);
                        Err(crate::error::AdapterError::OutcomeConflict(format!(
                            "guardian store error: {err:?}"
                        )))
                    }
                }
            });
        if outcome.is_err() {
            return outcome;
        }
        tx_res.map_err(|_| GuardianError::Port)?;
        outcome
    }
}
