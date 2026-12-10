//! Coordinated Mac mini worker turn loop bridging NATS JetStream `FORGE_TASKS` wakeups,
//! `DrivePacketClientPort` claim/settlement, and `DrivePacketPodExecutor` execution.

use super::broker::MacDriveBrokerPort;
use super::client::DrivePacketClientPort;
use forge_clients::fs::FsOps;
use forge_core::io_client::IoClient;
use forge_work::drive_packet::{
    fresh_drive_uuid, DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketClaimedJob,
    DrivePacketSettleInput, DrivePacketSettled, DrivePacketUuid, MAC_DRIVE_INGEST_PROFILE,
    MAC_DRIVE_INGEST_SUBJECT,
};
use forge_work::event_delivery::{DeliveryEvent, DeliveryKind};
use forge_work::worker::drive_ingest::{
    DriveIngestCommandOutput, DriveIngestCommandRequest, DrivePacketPodExecutor,
};
use std::time::Duration;

/// Observable outcome of one `MacDriveIngestWorker::run_once` turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacDriveTurnOutcome {
    Idle,
    Executed {
        correlation_id: DrivePacketUuid,
        settled: DrivePacketSettled,
    },
    ResolvedDuplicate {
        correlation_id: DrivePacketUuid,
        status: String,
    },
    DeferredActiveLease {
        correlation_id: DrivePacketUuid,
    },
}

/// Composed Mac mini worker consuming `mac-drive-ingest` notifications and executing Drive packets.
pub struct MacDriveIngestWorker<B, C, F, P> {
    broker: B,
    client: C,
    executor: DrivePacketPodExecutor<F, P>,
    lease_ttl_secs: u64,
    pull_wait: Duration,
    poll_when_idle: bool,
}

impl<B, C, F, P> MacDriveIngestWorker<B, C, F, P>
where
    B: MacDriveBrokerPort,
    C: DrivePacketClientPort,
    F: FsOps,
    P: IoClient<
        Request = DriveIngestCommandRequest,
        Response = DriveIngestCommandOutput,
        Error = String,
    >,
{
    pub fn new(
        broker: B,
        client: C,
        executor: DrivePacketPodExecutor<F, P>,
        lease_ttl_secs: u64,
        pull_wait: Duration,
        poll_when_idle: bool,
    ) -> Self {
        Self {
            broker,
            client,
            executor,
            lease_ttl_secs: lease_ttl_secs.max(5),
            pull_wait,
            poll_when_idle,
        }
    }

    pub fn broker_mut(&mut self) -> &mut B {
        &mut self.broker
    }

    /// Execute at most one JetStream pull (or optional idle DB queue poll) and settle durably.
    pub fn run_once(&mut self) -> Result<MacDriveTurnOutcome, String> {
        let worker_id = self.executor.config().worker_id.clone();
        if let Some(delivery) = self.broker.pull_next(self.pull_wait)? {
            if delivery.subject() != MAC_DRIVE_INGEST_SUBJECT {
                let _ = delivery.retry_after(Duration::from_secs(30));
                return Err(format!(
                    "unexpected delivery subject `{}` on mac-drive-ingest consumer",
                    delivery.subject()
                ));
            }
            let event = match DeliveryEvent::from_payload(delivery.payload()) {
                Ok(ev) => ev,
                Err(err) => {
                    let _ = delivery.retry_after(Duration::from_secs(30));
                    return Err(format!("invalid DeliveryEvent payload: {err}"));
                }
            };
            let DeliveryKind::TaskDispatch { task_id, profile } = event.kind else {
                let _ = delivery.retry_after(Duration::from_secs(30));
                return Err("unexpected DeliveryKind on FORGE_TASKS mac-drive-ingest".into());
            };
            if profile != MAC_DRIVE_INGEST_PROFILE {
                let _ = delivery.retry_after(Duration::from_secs(30));
                return Err(format!(
                    "task dispatch profile `{profile}` disagreed with `{MAC_DRIVE_INGEST_PROFILE}`"
                ));
            }

            let _ = delivery.progress();
            let lease_token = fresh_drive_uuid();
            let claim_req_id = fresh_drive_uuid().to_string();
            let claim_idem = format!("mac-claim-{task_id}-{lease_token}");
            let disposition = match self.client.claim(DrivePacketClaimInput {
                request_id: claim_req_id,
                worker_id: worker_id.clone(),
                lease_token,
                lease_ttl_secs: self.lease_ttl_secs,
                target_correlation_id: Some(task_id),
                idempotency_key: claim_idem,
            }) {
                Ok(disp) => disp,
                Err(err) => {
                    let _ = delivery.retry_after(Duration::from_secs(5));
                    return Err(format!("claim failed for `{task_id}`: {err}"));
                }
            };

            return match disposition {
                DrivePacketClaimDisposition::AlreadyTerminal {
                    correlation_id,
                    status,
                } => {
                    delivery.ack()?;
                    Ok(MacDriveTurnOutcome::ResolvedDuplicate {
                        correlation_id,
                        status,
                    })
                }
                DrivePacketClaimDisposition::ActiveElsewhere { correlation_id } => {
                    delivery.retry_after(Duration::from_secs(10))?;
                    Ok(MacDriveTurnOutcome::DeferredActiveLease { correlation_id })
                }
                DrivePacketClaimDisposition::Empty => {
                    delivery.ack()?;
                    Ok(MacDriveTurnOutcome::Idle)
                }
                DrivePacketClaimDisposition::Acquired(job) => {
                    let settled = match self.execute_and_settle(&worker_id, &job, &mut || {
                        let _ = delivery.progress();
                    }) {
                        Ok(settled) => settled,
                        Err(err) => {
                            let _ = delivery.retry_after(Duration::from_secs(5));
                            return Err(err);
                        }
                    };
                    delivery.ack()?;
                    Ok(MacDriveTurnOutcome::Executed {
                        correlation_id: job.correlation_id,
                        settled,
                    })
                }
            };
        }

        if !self.poll_when_idle {
            return Ok(MacDriveTurnOutcome::Idle);
        }

        let lease_token = fresh_drive_uuid();
        let claim_req_id = fresh_drive_uuid().to_string();
        let claim_idem = format!("mac-poll-{worker_id}-{lease_token}");
        let disposition = self
            .client
            .claim(DrivePacketClaimInput {
                request_id: claim_req_id,
                worker_id: worker_id.clone(),
                lease_token,
                lease_ttl_secs: self.lease_ttl_secs,
                target_correlation_id: None,
                idempotency_key: claim_idem,
            })
            .map_err(|e| format!("idle queue poll claim failed: {e}"))?;

        match disposition {
            DrivePacketClaimDisposition::Acquired(job) => {
                let settled = self.execute_and_settle(&worker_id, &job, &mut || {})?;
                Ok(MacDriveTurnOutcome::Executed {
                    correlation_id: job.correlation_id,
                    settled,
                })
            }
            _ => Ok(MacDriveTurnOutcome::Idle),
        }
    }

    fn execute_and_settle(
        &self,
        worker_id: &str,
        job: &DrivePacketClaimedJob,
        heartbeat: &mut dyn FnMut(),
    ) -> Result<DrivePacketSettled, String> {
        let outcome = self.executor.execute_claimed_with_heartbeat(job, heartbeat);
        heartbeat();
        let settle_req_id = fresh_drive_uuid().to_string();
        let settle_idem = format!("mac-settle-{}-{}", job.correlation_id, job.lease_token);
        self.client
            .settle(DrivePacketSettleInput {
                request_id: settle_req_id,
                worker_id: worker_id.to_string(),
                correlation_id: job.correlation_id,
                lease_token: job.lease_token,
                expected_version: job.version,
                expected_last_seq: job.last_seq,
                idempotency_key: settle_idem,
                outcome,
            })
            .map_err(|e| format!("settlement failed for `{}`: {e}", job.correlation_id))
    }
}
