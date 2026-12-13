//! Bounded, idempotent expired-lease reaper for `mac.drive.ingest` orchestrations.
//!
//! Expired `Leased` orchestrations (`lease_expires_at_ms <= now_unix_ms`) are returned to
//! `OrchestrationStatus::Queued` through the existing `TransitionAction::EnqueueStage` FSM
//! transition (`SubEventPayload::StageQueued`), with CAS version/sequence fencing and an atomic
//! `FORGE_TASKS` dispatch wakeup. No new event kinds or schema changes are introduced.

use super::service::{build_dispatch_wakeup, derive_uuid, map_kernel_error, DrivePacketService};
use super::types::{DrivePacketError, MAC_DRIVE_INGEST_QUEUE};
use crate::kernel::{
    KernelError, KernelStoreRequest, KernelStoreResponse, OrchestrationStatus, TransitionAction,
    TransitionCommand,
};
use forge_core::io_client::IoClient;
use std::collections::BTreeSet;
use uuid::Uuid;

/// Default maximum number of expired leases reaped in a single bounded pass.
pub const DEFAULT_REAP_LIMIT: usize = 32;

/// Hard upper bound on expired leases reaped per call.
pub const MAX_REAP_LIMIT: usize = 64;

/// Single-orchestration disposition returned by `DrivePacketService::reap_expired_lease`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrivePacketReapDisposition {
    /// Expired lease transitioned cleanly back to `Queued` on `mac.drive.ingest`.
    Reaped,
    /// Lease is still active (`lease_expires_at_ms > now_unix_ms`) and was left untouched.
    Live,
    /// Orchestration is not currently `Leased` on `mac.drive.ingest` (queued, terminal, etc.).
    NotLeased,
    /// Concurrent settlement, renewal, or reap advanced the CAS version before our transition.
    Conflict,
}

/// Bounded summary returned by `reap_expired_leases` / `reap_tracked_expired_leases`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrivePacketReapReport {
    pub inspected: usize,
    pub reaped: Vec<Uuid>,
    pub skipped_live: usize,
    pub skipped_not_leased: usize,
    pub skipped_conflict: usize,
}

impl<S> DrivePacketService<S>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>,
{
    /// Inspect one Drive packet orchestration and return it to `Queued` iff it holds an expired
    /// lease on `mac.drive.ingest`. Live leases, queued jobs, and terminal jobs are untouched.
    pub fn reap_expired_lease(
        &self,
        correlation_id: Uuid,
    ) -> Result<DrivePacketReapDisposition, DrivePacketError> {
        if correlation_id.is_nil() {
            return Err(DrivePacketError::invalid("correlation_id must not be nil"));
        }
        let (head, events) = self.load_scoped_timeline(correlation_id)?;
        if head.status != OrchestrationStatus::Leased
            || head.assigned_queue.as_deref() != Some(MAC_DRIVE_INGEST_QUEUE)
        {
            self.untrack_lease(correlation_id);
            return Ok(DrivePacketReapDisposition::NotLeased);
        }

        let now_unix_ms = (self.clock_ms)();
        if head
            .lease_expires_at_ms
            .is_none_or(|expires_at_ms| expires_at_ms > now_unix_ms)
        {
            return Ok(DrivePacketReapDisposition::Live);
        }

        let expired_lease_token = head.lease_token.unwrap_or_else(Uuid::nil);
        let idempotency_key = format!("reap-{correlation_id}-{expired_lease_token}");
        let sub_event_id = derive_uuid(
            "reap_expired_lease",
            &self.owner_id,
            &correlation_id.to_string(),
            &idempotency_key,
        );
        let causation_ids = events
            .last()
            .map(|ev| vec![ev.sub_event_id])
            .unwrap_or_default();
        let wakeup = build_dispatch_wakeup(sub_event_id, correlation_id)?;

        let command = TransitionCommand {
            sub_event_id,
            node_name: "drive.packet_requeued".to_string(),
            actor_id: "drive.lease_reaper".to_string(),
            idempotency_key,
            causation_ids,
            artifact_sha256: None,
            action: TransitionAction::EnqueueStage {
                stage: head.current_stage.clone(),
                queue: MAC_DRIVE_INGEST_QUEUE.to_string(),
                reason: Some(format!("expired_lease_reaped:{expired_lease_token}")),
            },
        };

        match self.store.execute(KernelStoreRequest::Transition {
            correlation_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command,
            artifact: None,
            wakeup: Some(wakeup),
            now_unix_ms,
        }) {
            Ok(KernelStoreResponse::Committed(_)) => {
                self.untrack_lease(correlation_id);
                Ok(DrivePacketReapDisposition::Reaped)
            }
            Ok(_) => Err(DrivePacketError::Unavailable(
                "unexpected kernel store response for expired lease reap".into(),
            )),
            Err(KernelError::Conflict(_)) => Ok(DrivePacketReapDisposition::Conflict),
            Err(err) => Err(map_kernel_error(err)),
        }
    }

    /// Reap at most `max_reap` (1..=`MAX_REAP_LIMIT`) expired leases from `candidates`.
    /// Duplicate candidate IDs are deduplicated, and re-running is an idempotent no-op.
    pub fn reap_expired_leases(
        &self,
        candidates: &[Uuid],
        max_reap: usize,
    ) -> Result<DrivePacketReapReport, DrivePacketError> {
        if max_reap == 0 || max_reap > MAX_REAP_LIMIT {
            return Err(DrivePacketError::invalid(format!(
                "max_reap must be between 1 and {MAX_REAP_LIMIT}"
            )));
        }

        let mut seen = BTreeSet::new();
        let mut report = DrivePacketReapReport::default();
        for &correlation_id in candidates {
            if report.reaped.len() >= max_reap {
                break;
            }
            if !seen.insert(correlation_id) {
                continue;
            }
            let disposition = self.reap_expired_lease(correlation_id)?;
            report.inspected += 1;
            match disposition {
                DrivePacketReapDisposition::Reaped => report.reaped.push(correlation_id),
                DrivePacketReapDisposition::Live => report.skipped_live += 1,
                DrivePacketReapDisposition::NotLeased => report.skipped_not_leased += 1,
                DrivePacketReapDisposition::Conflict => report.skipped_conflict += 1,
            }
        }
        Ok(report)
    }

    /// Reap at most `max_reap` expired leases among orchestrations tracked by this service.
    pub fn reap_tracked_expired_leases(
        &self,
        max_reap: usize,
    ) -> Result<DrivePacketReapReport, DrivePacketError> {
        let candidates = self.tracked_lease_snapshot();
        self.reap_expired_leases(&candidates, max_reap)
    }
}
