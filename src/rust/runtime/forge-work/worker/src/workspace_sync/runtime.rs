//! One admitted proxy turn combining durable writer admission and job observation.

use super::{
    Assignment, DisabledPublishOrders, JobError, JobOutcome, PublishDisposition, PublishLease,
    PublishOrderObservation, PublishStop, RepairLease, SyncAttempt, SyncError, SyncOutcome,
    SyncStoreRequest, SyncStoreResponse, WorkspaceSync,
};
use forge_core::{io_client::IoClient, task::Task};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub enum RepairObservation {
    Pending,
    Stopped {
        writer_lease: Uuid,
        task_id: Uuid,
        outcome: RepairStop,
    },
    /// The observed Job stopped and proved the recorded repair target.
    Verified {
        writer_lease: Uuid,
        task_id: Uuid,
        main_revision: String,
    },
}

/// Terminal observations from a bound and stopped repair Pod.
#[derive(Debug, PartialEq, Eq)]
pub enum RepairStop {
    /// Supervisor proved the bound abort writer was killed before reporting restoration.
    AbortOom,
    Failure(String),
    Restored(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum RepairDisposition {
    RetryScheduled,
    AbortScheduled,
    TerminalFailure,
    /// The original repair remains fenced; no writer proved checkout restoration.
    RestorationExhausted,
    Superseded,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Turn {
    Sync(SyncOutcome),
    RepairPending(RepairLease),
    RepairStopped(RepairDisposition),
    RepairFinished { current: bool },
    PublishPending(PublishLease),
    PublishStopped(PublishDisposition),
    PublishFinished { current: bool },
}

/// The proxy retries observations using the same repair or publish lease. The job port
/// must resolve the existing Job by that identity before starting a new Job.
pub trait RepairStore {
    fn acquire_repair(&self) -> Result<Option<RepairLease>, String>;
    fn stop_repair(
        &self,
        lease: RepairLease,
        outcome: RepairStop,
    ) -> Result<RepairDisposition, String>;
    fn finish_repair(&self, lease: RepairLease, main: String) -> Result<bool, String>;

    fn active_publish(&self) -> Result<Option<PublishLease>, String> {
        Ok(None)
    }

    fn finish_publish(&self, _lease: &PublishLease) -> Result<bool, String> {
        Ok(false)
    }

    fn fail_publish(
        &self,
        _lease: &PublishLease,
        _stop: PublishStop,
    ) -> Result<PublishDisposition, String> {
        Ok(PublishDisposition::Superseded)
    }
}

pub struct Proxy<S, J, R, P = DisabledPublishOrders> {
    assignment: Assignment,
    store: S,
    sync: J,
    repair: R,
    publish: P,
}

impl<S, J, R, P> Proxy<S, J, R, P> {
    pub(crate) fn with_publish(
        assignment: Assignment,
        store: S,
        sync: J,
        repair: R,
        publish: P,
    ) -> Self {
        Self {
            assignment,
            store,
            sync,
            repair,
            publish,
        }
    }
}

impl<S, J, R, P> Task for Proxy<S, J, R, P>
where
    S: RepairStore
        + IoClient<Request = SyncStoreRequest, Response = SyncStoreResponse, Error = String>,
    J: IoClient<Request = SyncAttempt, Response = JobOutcome, Error = JobError>,
    R: IoClient<Request = RepairLease, Response = RepairObservation, Error = String>,
    P: IoClient<Request = PublishLease, Response = PublishOrderObservation, Error = String>,
{
    type Input = ();
    type Output = Turn;
    type Error = SyncError;

    fn run(&self, _: ()) -> Result<Turn, SyncError> {
        if let Some(lease) = self.store.active_publish().map_err(SyncError::Store)? {
            if lease.assignment != self.assignment
                || lease.lease.is_nil()
                || lease.verification_receipt_id.is_nil()
                || !super::coordinator::revision(&lease.main_revision)
            {
                return Err(SyncError::Contract("invalid workspace publish lease"));
            }
            return match self
                .publish
                .execute(lease.clone())
                .map_err(SyncError::JobUncertain)?
            {
                PublishOrderObservation::Pending { grant } => {
                    if grant.receipt_id != lease.verification_receipt_id {
                        return Err(SyncError::Contract(
                            "publish grant differs from the recorded verification receipt",
                        ));
                    }
                    Ok(Turn::PublishPending(lease))
                }
                PublishOrderObservation::Published { .. } => {
                    let current = self
                        .store
                        .finish_publish(&lease)
                        .map_err(SyncError::Store)?;
                    Ok(Turn::PublishFinished { current })
                }
                PublishOrderObservation::Retry { reason } => self
                    .store
                    .fail_publish(&lease, PublishStop::Retry { reason })
                    .map(Turn::PublishStopped)
                    .map_err(SyncError::Store),
                PublishOrderObservation::OomKilled => self
                    .store
                    .fail_publish(&lease, PublishStop::OomKilled)
                    .map(Turn::PublishStopped)
                    .map_err(SyncError::Store),
            };
        }
        if let Some(lease) = self.store.acquire_repair().map_err(SyncError::Store)? {
            if lease.assignment != self.assignment
                || lease.lease.is_nil()
                || lease.repair.task_id.is_nil()
            {
                return Err(SyncError::Contract("invalid workspace repair lease"));
            }
            return match self
                .repair
                .execute(lease.clone())
                .map_err(SyncError::JobUncertain)?
            {
                RepairObservation::Pending => Ok(Turn::RepairPending(lease)),
                RepairObservation::Verified {
                    writer_lease,
                    task_id,
                    main_revision,
                } if writer_lease == lease.lease
                    && task_id == lease.repair.task_id
                    && main_revision == lease.repair.conflict.main_revision
                    && lease.repair.stage.job_action() == Some("continue") =>
                {
                    let current = self
                        .store
                        .finish_repair(lease, main_revision)
                        .map_err(SyncError::Store)?;
                    Ok(Turn::RepairFinished { current })
                }
                RepairObservation::Stopped {
                    writer_lease,
                    task_id,
                    outcome,
                } if writer_lease == lease.lease && task_id == lease.repair.task_id => self
                    .store
                    .stop_repair(lease, outcome)
                    .map(Turn::RepairStopped)
                    .map_err(SyncError::Store),
                RepairObservation::Stopped { .. } | RepairObservation::Verified { .. } => {
                    Err(SyncError::Contract(
                        "repair proof differs from the recorded writer, task, or target",
                    ))
                }
            };
        }
        WorkspaceSync::new(StoreRef(&self.store), JobRef(&self.sync))
            .run(self.assignment.scope.clone())
            .map(Turn::Sync)
    }
}

// The synchronous turn borrows the clients selected at startup.
struct StoreRef<'a, S>(&'a S);

impl<S> IoClient for StoreRef<'_, S>
where
    S: IoClient<Request = SyncStoreRequest, Response = SyncStoreResponse, Error = String>,
{
    type Request = SyncStoreRequest;
    type Response = SyncStoreResponse;
    type Error = String;

    fn execute(&self, request: SyncStoreRequest) -> Result<SyncStoreResponse, String> {
        self.0.execute(request)
    }
}

struct JobRef<'a, J>(&'a J);

impl<J> IoClient for JobRef<'_, J>
where
    J: IoClient<Request = SyncAttempt, Response = JobOutcome, Error = JobError>,
{
    type Request = SyncAttempt;
    type Response = JobOutcome;
    type Error = JobError;

    fn execute(&self, request: SyncAttempt) -> Result<JobOutcome, JobError> {
        self.0.execute(request)
    }
}
