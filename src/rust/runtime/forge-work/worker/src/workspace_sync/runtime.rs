//! One admitted proxy turn combining durable writer admission and job observation.

use super::{
    Assignment, BundleVerificationCompletion, DisabledPublishOrders, DisabledVerificationObserver,
    JobError, JobOutcome, PublishDisposition, PublishLease, PublishOrderObservation, PublishStop,
    PublishStore, RepairLease, SyncAttempt, SyncError, SyncOutcome, SyncStoreRequest,
    SyncStoreResponse, VerificationLookup, WorkspacePublishHandoffTask, WorkspaceSync,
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

    fn active_sync(&self) -> Result<Option<SyncAttempt>, String> {
        Ok(None)
    }

    fn record_verified_publish_receipt(
        &self,
        _source_lease: Uuid,
        _verification_digest: &str,
        _verified_by: &str,
        _candidate_commit: &str,
        _candidate_tree: &str,
    ) -> Result<Uuid, String> {
        Err("verified publish receipt store is not configured".into())
    }

    fn promote_verified_publish(
        &self,
        _source_lease: Uuid,
        _verification_receipt_id: Uuid,
    ) -> Result<PublishLease, String> {
        Err("verified publish promotion is not configured".into())
    }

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

pub struct Proxy<S, J, R, P = DisabledPublishOrders, V = DisabledVerificationObserver> {
    assignment: Assignment,
    store: S,
    sync: J,
    repair: R,
    publish: P,
    verifier: V,
}

impl<S, J, R, P, V> Proxy<S, J, R, P, V> {
    pub(crate) fn with_publish_and_verifier(
        assignment: Assignment,
        store: S,
        sync: J,
        repair: R,
        publish: P,
        verifier: V,
    ) -> Self {
        Self {
            assignment,
            store,
            sync,
            repair,
            publish,
            verifier,
        }
    }
}

impl<S, J, R, P, V> Proxy<S, J, R, P, V>
where
    S: RepairStore,
    P: IoClient<Request = PublishLease, Response = PublishOrderObservation, Error = String>,
    V: IoClient<
        Request = VerificationLookup,
        Response = Option<BundleVerificationCompletion>,
        Error = String,
    >,
{
    fn settle_publish_observation(
        &self,
        lease: PublishLease,
        observation: PublishOrderObservation,
    ) -> Result<Turn, SyncError> {
        match observation {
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
        }
    }

    fn try_complete_verification(
        &self,
        source_lease: Uuid,
        main_revision: String,
    ) -> Result<Option<Turn>, SyncError> {
        let Some(completion) = self
            .verifier
            .execute(VerificationLookup {
                assignment: self.assignment.clone(),
                source_lease,
                main_revision,
            })
            .map_err(SyncError::Store)?
        else {
            return Ok(None);
        };
        let handoff = WorkspacePublishHandoffTask::new(
            self.assignment.clone(),
            StorePublishRef(&self.store),
            PublishRef(&self.publish),
        )
        .map_err(SyncError::Store)?;
        let outcome = handoff.run(completion).map_err(SyncError::Store)?;
        self.settle_publish_observation(outcome.lease, outcome.observation)
            .map(Some)
    }
}

impl<S, J, R, P, V> Task for Proxy<S, J, R, P, V>
where
    S: RepairStore
        + IoClient<Request = SyncStoreRequest, Response = SyncStoreResponse, Error = String>,
    J: IoClient<Request = SyncAttempt, Response = JobOutcome, Error = JobError>,
    R: IoClient<Request = RepairLease, Response = RepairObservation, Error = String>,
    P: IoClient<Request = PublishLease, Response = PublishOrderObservation, Error = String>,
    V: IoClient<
        Request = VerificationLookup,
        Response = Option<BundleVerificationCompletion>,
        Error = String,
    >,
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
            let observation = self
                .publish
                .execute(lease.clone())
                .map_err(SyncError::JobUncertain)?;
            return self.settle_publish_observation(lease, observation);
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
                RepairObservation::Pending => {
                    if lease.repair.stage.job_action() == Some("continue") {
                        if let Some(turn) = self.try_complete_verification(
                            lease.lease,
                            lease.repair.conflict.main_revision.clone(),
                        )? {
                            return Ok(turn);
                        }
                    }
                    Ok(Turn::RepairPending(lease))
                }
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
        let outcome = WorkspaceSync::new(StoreRef(&self.store), JobRef(&self.sync))
            .run(self.assignment.scope.clone())?;
        if outcome == SyncOutcome::Pending {
            if let Some(attempt) = self.store.active_sync().map_err(SyncError::Store)? {
                if attempt.scope == self.assignment.scope
                    && !attempt.lease.is_nil()
                    && super::coordinator::revision(&attempt.main_revision)
                {
                    if let Some(turn) =
                        self.try_complete_verification(attempt.lease, attempt.main_revision)?
                    {
                        return Ok(turn);
                    }
                }
            }
        }
        Ok(Turn::Sync(outcome))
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

struct StorePublishRef<'a, S>(&'a S);

impl<S: RepairStore> PublishStore for StorePublishRef<'_, S> {
    fn record_verified_publish_receipt(
        &self,
        source_lease: Uuid,
        verification_digest: &str,
        verified_by: &str,
        candidate_commit: &str,
        candidate_tree: &str,
    ) -> Result<Uuid, String> {
        self.0.record_verified_publish_receipt(
            source_lease,
            verification_digest,
            verified_by,
            candidate_commit,
            candidate_tree,
        )
    }

    fn promote_verified_publish(
        &self,
        source_lease: Uuid,
        verification_receipt_id: Uuid,
    ) -> Result<PublishLease, String> {
        self.0
            .promote_verified_publish(source_lease, verification_receipt_id)
    }

    fn active_publish(&self) -> Result<Option<PublishLease>, String> {
        self.0.active_publish()
    }

    fn finish_publish(&self, lease: &PublishLease) -> Result<bool, String> {
        self.0.finish_publish(lease)
    }

    fn fail_publish(
        &self,
        lease: &PublishLease,
        stop: PublishStop,
    ) -> Result<PublishDisposition, String> {
        self.0.fail_publish(lease, stop)
    }
}

struct PublishRef<'a, P>(&'a P);

impl<P> IoClient for PublishRef<'_, P>
where
    P: IoClient<Request = PublishLease, Response = PublishOrderObservation, Error = String>,
{
    type Request = PublishLease;
    type Response = PublishOrderObservation;
    type Error = String;

    fn execute(&self, request: PublishLease) -> Result<PublishOrderObservation, String> {
        self.0.execute(request)
    }
}
