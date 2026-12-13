//! Kernel claim (`mac.drive.ingest`), manifest artifact verification, terminal settlement,
//! and atomic `FORGE_WORKSPACES` (`forge.workspaces.wake`) return wakeup emission on `main`.

use super::service::{derive_uuid, map_kernel_error, DrivePacketService};
use super::settlement_types::{
    DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketClaimedJob,
    DrivePacketSettleInput, DrivePacketSettleOutcome, DrivePacketSettled,
    DRIVE_PACKET_RECEIPT_MEDIA_TYPE,
};
use super::types::{
    DrivePacketError, DrivePacketManifest, DRIVE_PACKET_MEDIA_TYPE, MAC_DRIVE_INGEST_QUEUE,
};
use crate::event_delivery::{
    DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION, WORKSPACE_STREAM, WORKSPACE_SUBJECT,
};
use crate::kernel::{
    ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest, KernelStoreResponse,
    OrchestrationHead, OrchestrationStatus, OutboxWakeup, SubEventRecord, TransitionAction,
    TransitionCommand,
};
use forge_core::io_client::IoClient;
use serde_json::Value;
use uuid::Uuid;

impl<S> DrivePacketService<S>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>,
{
    pub(crate) fn admit_claim(
        &self,
        input: DrivePacketClaimInput,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
        let now_unix_ms = (self.clock_ms)();
        match input.target_correlation_id {
            Some(correlation_id) => self.claim_targeted(correlation_id, input, now_unix_ms),
            None => self.claim_next_queued(input, now_unix_ms),
        }
    }

    fn claim_targeted(
        &self,
        correlation_id: Uuid,
        input: DrivePacketClaimInput,
        now_unix_ms: i64,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
        let (head, events) = self.load_scoped_timeline(correlation_id)?;
        if head.status.is_terminal() {
            self.untrack_lease(correlation_id);
            return Ok(DrivePacketClaimDisposition::AlreadyTerminal {
                correlation_id,
                status: head.status.as_str().to_string(),
            });
        }
        if head.status == OrchestrationStatus::Leased {
            if head.lease_token == Some(input.lease_token) {
                self.track_lease(correlation_id);
                let job = self.build_claimed_job(&head, &events, input.lease_token)?;
                return Ok(DrivePacketClaimDisposition::Acquired(Box::new(job)));
            }
            if head
                .lease_expires_at_ms
                .is_some_and(|expires| expires > now_unix_ms)
            {
                return Ok(DrivePacketClaimDisposition::ActiveElsewhere { correlation_id });
            }
        }
        if head.assigned_queue.as_deref() != Some(MAC_DRIVE_INGEST_QUEUE) {
            return Err(DrivePacketError::rejected(
                409,
                "conflict",
                format!(
                    "orchestration `{correlation_id}` is not assigned to `{MAC_DRIVE_INGEST_QUEUE}`"
                ),
            ));
        }

        let sub_event_id = derive_uuid(
            "claim_lease",
            &self.owner_id,
            &correlation_id.to_string(),
            &input.idempotency_key,
        );
        let causation_ids = events
            .last()
            .map(|ev| vec![ev.sub_event_id])
            .unwrap_or_default();
        let command = TransitionCommand {
            sub_event_id,
            node_name: "drive.packet_leased".to_string(),
            actor_id: format!("mac.worker.{}", input.worker_id),
            idempotency_key: input.idempotency_key,
            causation_ids,
            artifact_sha256: None,
            action: TransitionAction::AcquireLease {
                stage: head.current_stage.clone(),
                queue: MAC_DRIVE_INGEST_QUEUE.to_string(),
                holder: input.worker_id,
                lease_token: input.lease_token,
                lease_ttl_secs: input.lease_ttl_secs,
            },
        };
        let response = self
            .store
            .execute(KernelStoreRequest::Transition {
                correlation_id,
                expected_version: head.version,
                expected_last_seq: head.last_seq,
                command,
                artifact: None,
                wakeup: None,
                now_unix_ms,
            })
            .map_err(map_kernel_error)?;
        let KernelStoreResponse::Committed(committed) = response else {
            return Err(DrivePacketError::Unavailable(
                "unexpected kernel store response for targeted claim".into(),
            ));
        };
        let job = self.build_claimed_job(&committed.head, &events, input.lease_token)?;
        self.track_lease(job.correlation_id);
        Ok(DrivePacketClaimDisposition::Acquired(Box::new(job)))
    }

    fn claim_next_queued(
        &self,
        input: DrivePacketClaimInput,
        now_unix_ms: i64,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
        let sub_event_id = derive_uuid(
            "claim_next",
            &self.owner_id,
            &input.worker_id,
            &input.idempotency_key,
        );
        let response = self
            .store
            .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
                queue: MAC_DRIVE_INGEST_QUEUE.to_string(),
                holder: input.worker_id,
                lease_token: input.lease_token,
                sub_event_id,
                node_name: "drive.packet_leased".to_string(),
                idempotency_key: input.idempotency_key,
                lease_ttl_secs: input.lease_ttl_secs,
                now_unix_ms,
            }))
            .map_err(map_kernel_error)?;
        let KernelStoreResponse::Claimed(claimed) = response else {
            return Err(DrivePacketError::Unavailable(
                "unexpected kernel store response for ClaimNext".into(),
            ));
        };
        let Some(committed) = claimed else {
            return Ok(DrivePacketClaimDisposition::Empty);
        };
        let (_, events) = self.load_scoped_timeline(committed.head.correlation_id)?;
        let job = self.build_claimed_job(&committed.head, &events, input.lease_token)?;
        self.track_lease(job.correlation_id);
        Ok(DrivePacketClaimDisposition::Acquired(Box::new(job)))
    }

    pub(crate) fn admit_settle(
        &self,
        input: DrivePacketSettleInput,
    ) -> Result<DrivePacketSettled, DrivePacketError> {
        let (head, events) = self.load_scoped_timeline(input.correlation_id)?;
        let receipt_bytes = input.encode_receipt_bytes()?;
        let receipt_artifact =
            ArtifactBlob::from_bytes(DRIVE_PACKET_RECEIPT_MEDIA_TYPE, receipt_bytes)
                .map_err(map_kernel_error)?;
        let receipt_sha256 = receipt_artifact.sha256.clone();

        // Check idempotent replay when this exact settlement idempotency_key already committed.
        if let Some(existing) = events
            .iter()
            .find(|ev| ev.idempotency_key == input.idempotency_key)
        {
            if existing.artifact_sha256.as_deref() != Some(receipt_sha256.as_str()) {
                return Err(DrivePacketError::rejected(
                    409,
                    "idempotency_conflict",
                    "settlement idempotency_key already committed for a different receipt",
                ));
            }
            let (final_stage, status, result_revision, main_updated) =
                outcome_projection(&input.outcome);
            let seq = u64::try_from(existing.seq).unwrap_or(0);
            self.untrack_lease(head.correlation_id);
            return Ok(DrivePacketSettled {
                request_id: input.request_id,
                correlation_id: head.correlation_id,
                sub_event_id: existing.sub_event_id,
                project_alias: head.project_alias,
                final_stage,
                status,
                sequence: seq,
                result_revision,
                receipt_sha256,
                main_updated,
                workspace_wake_enqueued: main_updated,
                replayed: true,
            });
        }

        let sub_event_id = derive_uuid(
            "settle_terminal",
            &self.owner_id,
            &input.correlation_id.to_string(),
            &input.idempotency_key,
        );
        let causation_ids = events
            .last()
            .map(|ev| vec![ev.sub_event_id])
            .unwrap_or_default();

        let (node_name, action, final_stage, status, result_revision, main_updated) =
            match &input.outcome {
                DrivePacketSettleOutcome::Succeeded {
                    final_stage,
                    result_revision,
                    main_updated,
                    summary,
                    ..
                } => (
                    final_stage.clone(),
                    TransitionAction::CompleteSucceeded {
                        lease_token: Some(input.lease_token),
                        final_stage: final_stage.clone(),
                        result_revision: result_revision.clone(),
                        summary: summary.clone(),
                        usage: None,
                    },
                    final_stage.clone(),
                    "succeeded",
                    result_revision.clone(),
                    *main_updated,
                ),
                DrivePacketSettleOutcome::Failed {
                    final_stage,
                    error_code,
                    detail,
                    ..
                } => (
                    "drive.ingest_failed".to_string(),
                    TransitionAction::CompleteFailed {
                        lease_token: Some(input.lease_token),
                        final_stage: final_stage.clone(),
                        error_code: error_code.clone(),
                        detail: detail.clone(),
                        usage: None,
                    },
                    final_stage.clone(),
                    "failed",
                    None,
                    false,
                ),
            };

        let wakeup = if main_updated {
            Some(build_workspace_wake(sub_event_id, &head.project_alias)?)
        } else {
            None
        };

        let command = TransitionCommand {
            sub_event_id,
            node_name,
            actor_id: format!("mac.worker.{}", input.worker_id),
            idempotency_key: input.idempotency_key,
            causation_ids,
            artifact_sha256: Some(receipt_sha256.clone()),
            action,
        };

        let now_unix_ms = (self.clock_ms)();
        let response = self
            .store
            .execute(KernelStoreRequest::Transition {
                correlation_id: input.correlation_id,
                expected_version: input.expected_version,
                expected_last_seq: input.expected_last_seq,
                command,
                artifact: Some(receipt_artifact),
                wakeup,
                now_unix_ms,
            })
            .map_err(map_kernel_error)?;
        let KernelStoreResponse::Committed(committed) = response else {
            return Err(DrivePacketError::Unavailable(
                "unexpected kernel store response for settlement transition".into(),
            ));
        };
        let sequence = u64::try_from(committed.event.seq).unwrap_or(0);
        self.untrack_lease(committed.head.correlation_id);

        Ok(DrivePacketSettled {
            request_id: input.request_id,
            correlation_id: committed.head.correlation_id,
            sub_event_id: committed.event.sub_event_id,
            project_alias: committed.head.project_alias,
            final_stage,
            status,
            sequence,
            result_revision,
            receipt_sha256,
            main_updated,
            workspace_wake_enqueued: main_updated,
            replayed: committed.replayed,
        })
    }

    pub(crate) fn load_scoped_timeline(
        &self,
        correlation_id: Uuid,
    ) -> Result<(OrchestrationHead, Vec<SubEventRecord>), DrivePacketError> {
        let response = self
            .store
            .execute(KernelStoreRequest::LoadTimeline {
                correlation_id,
                after_seq: 0,
            })
            .map_err(map_kernel_error)?;
        let KernelStoreResponse::Timeline { head, events } = response else {
            return Err(DrivePacketError::Unavailable(
                "unexpected kernel store response when loading timeline".into(),
            ));
        };
        if head.owner_id != self.owner_id {
            return Err(DrivePacketError::rejected(
                403,
                "denied",
                "orchestration owner_id does not match service scope",
            ));
        }
        if !self.allowed_projects.contains(&head.project_alias) {
            return Err(DrivePacketError::rejected(
                403,
                "project_not_allowed",
                format!("project `{}` is not allowed", head.project_alias),
            ));
        }
        Ok((head, events))
    }

    fn build_claimed_job(
        &self,
        head: &OrchestrationHead,
        events: &[SubEventRecord],
        lease_token: Uuid,
    ) -> Result<DrivePacketClaimedJob, DrivePacketError> {
        let manifest_sha256 = events
            .first()
            .and_then(|ev| ev.artifact_sha256.clone())
            .or_else(|| {
                head.overview
                    .get("manifest_sha256")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .ok_or_else(|| {
                DrivePacketError::invalid("orchestration is missing starting manifest_sha256")
            })?;
        let response = self
            .store
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: manifest_sha256.clone(),
            })
            .map_err(map_kernel_error)?;
        let KernelStoreResponse::ArtifactLoaded(Some(blob)) = response else {
            return Err(DrivePacketError::rejected(
                404,
                "not_found",
                format!("manifest artifact `{manifest_sha256}` is missing from kernel store"),
            ));
        };
        blob.validate().map_err(map_kernel_error)?;
        if blob.media_type != DRIVE_PACKET_MEDIA_TYPE {
            return Err(DrivePacketError::invalid(
                "loaded artifact media_type is not a drive packet manifest",
            ));
        }
        let manifest = DrivePacketManifest::from_json_bytes(&blob.body)?;
        if manifest.owner_id != self.owner_id || manifest.project_alias != head.project_alias {
            return Err(DrivePacketError::rejected(
                403,
                "denied",
                "manifest scope disagrees with orchestration head",
            ));
        }
        Ok(DrivePacketClaimedJob {
            correlation_id: head.correlation_id,
            lease_token,
            lease_expires_at_ms: head.lease_expires_at_ms.unwrap_or(head.updated_at_ms),
            version: head.version,
            last_seq: head.last_seq,
            current_stage: head.current_stage.clone(),
            manifest_sha256,
            manifest,
        })
    }
}

fn outcome_projection(
    outcome: &DrivePacketSettleOutcome,
) -> (String, &'static str, Option<String>, bool) {
    match outcome {
        DrivePacketSettleOutcome::Succeeded {
            final_stage,
            result_revision,
            main_updated,
            ..
        } => (
            final_stage.clone(),
            "succeeded",
            result_revision.clone(),
            *main_updated,
        ),
        DrivePacketSettleOutcome::Failed { final_stage, .. } => {
            (final_stage.clone(), "failed", None, false)
        }
    }
}

fn build_workspace_wake(
    sub_event_id: Uuid,
    project_alias: &str,
) -> Result<OutboxWakeup, DrivePacketError> {
    let delivery = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: sub_event_id,
        kind: DeliveryKind::WorkspaceWake {
            project: project_alias.to_string(),
        },
    };
    let raw = delivery
        .to_payload()
        .map_err(|e| DrivePacketError::invalid(e.to_string()))?;
    let payload: Value =
        serde_json::from_slice(&raw).map_err(|e| DrivePacketError::invalid(e.to_string()))?;
    Ok(OutboxWakeup {
        stream_name: WORKSPACE_STREAM.to_string(),
        subject: WORKSPACE_SUBJECT.to_string(),
        payload,
    })
}
