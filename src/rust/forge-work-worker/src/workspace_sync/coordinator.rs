//! Drive one lease-bound Job and route its typed outcome to durable settlement.

use super::port::{
    Acquire, JobError, JobOutcome, Settlement, SyncAttempt, SyncError, SyncOutcome, SyncResult,
    SyncScope, SyncStoreRequest, SyncStoreResponse,
};
use forge_core::{io_client::IoClient, task::Task};

/// The Job client must use the lease as its idempotency key and observe an
/// existing Job before creating another. The store shares write authority with
/// feature work and rejects stale lease results.
pub struct WorkspaceSync<S, J> {
    store: S,
    job: J,
}

impl<S, J> WorkspaceSync<S, J> {
    pub fn new(store: S, job: J) -> Self {
        Self { store, job }
    }
}

impl<S, J> Task for WorkspaceSync<S, J>
where
    S: IoClient<Request = SyncStoreRequest, Response = SyncStoreResponse, Error = String>,
    J: IoClient<Request = SyncAttempt, Response = JobOutcome, Error = JobError>,
{
    type Input = SyncScope;
    type Output = SyncOutcome;
    type Error = SyncError;

    fn run(&self, scope: SyncScope) -> Result<SyncOutcome, SyncError> {
        let attempt = match self
            .store
            .execute(SyncStoreRequest::Acquire(scope.clone()))
            .map_err(SyncError::Store)?
        {
            SyncStoreResponse::Acquired(Acquire::AwaitingConfirmedMain) => {
                return Ok(SyncOutcome::AwaitingConfirmedMain)
            }
            SyncStoreResponse::Acquired(Acquire::UpToDate) => return Ok(SyncOutcome::UpToDate),
            SyncStoreResponse::Acquired(Acquire::Busy) => return Ok(SyncOutcome::Busy),
            SyncStoreResponse::Acquired(Acquire::RetryExhausted) => {
                return Ok(SyncOutcome::RetryExhausted)
            }
            SyncStoreResponse::Acquired(Acquire::Granted(attempt)) => attempt,
            _ => return Err(SyncError::Contract("expected workspace acquisition")),
        };

        if attempt.scope != scope || attempt.lease.is_nil() || !revision(&attempt.main_revision) {
            return Err(SyncError::Contract("invalid workspace sync attempt"));
        }

        let result = match self.job.execute(attempt.clone()) {
            Ok(JobOutcome::Pending) => return Ok(SyncOutcome::Pending),
            Ok(JobOutcome::Synced { main_revision }) if main_revision == attempt.main_revision => {
                SyncResult::Synced
            }
            Ok(JobOutcome::Synced { .. }) => {
                return Err(SyncError::Contract(
                    "sync proof has a different main revision",
                ));
            }
            Err(JobError::Conflict(conflict))
                if conflict.main_revision == attempt.main_revision
                    && revision(&conflict.feature_revision)
                    && !conflict.paths.is_empty()
                    && conflict.paths.iter().all(|path| repository_path(path)) =>
            {
                SyncResult::Conflict(conflict)
            }
            Err(JobError::Conflict(_)) => {
                return Err(SyncError::Contract("invalid merge conflict evidence"));
            }
            Err(JobError::MainChanged(observed))
                if revision(&observed) && observed != attempt.main_revision =>
            {
                SyncResult::MainChanged { observed }
            }
            Err(JobError::MainChanged(_)) => {
                return Err(SyncError::Contract("invalid observed main ref"))
            }
            Err(JobError::WriterOom) => SyncResult::WriterOom,
            Err(JobError::Retryable(reason)) => SyncResult::Retry { reason },
            Err(JobError::Uncertain(reason)) => return Err(SyncError::JobUncertain(reason)),
        };
        let response = self
            .store
            .execute(SyncStoreRequest::Settle {
                attempt,
                result: result.clone(),
            })
            .map_err(SyncError::Store)?;
        match (result, response) {
            (_, SyncStoreResponse::Settled(settlement @ Settlement::Superseded))
            | (
                SyncResult::MainChanged { .. },
                SyncStoreResponse::Settled(settlement @ Settlement::AwaitingConfirmedMain),
            )
            | (SyncResult::Synced, SyncStoreResponse::Settled(settlement @ Settlement::Complete))
            | (
                SyncResult::Retry { .. } | SyncResult::WriterOom,
                SyncStoreResponse::Settled(
                    settlement @ (Settlement::RetryScheduled | Settlement::RetryExhausted),
                ),
            ) => Ok(SyncOutcome::Settled(settlement)),
            (
                SyncResult::Conflict(_),
                SyncStoreResponse::Settled(settlement @ Settlement::RepairQueued { task_id }),
            ) if !task_id.is_nil() => Ok(SyncOutcome::Settled(settlement)),
            _ => Err(SyncError::Contract("invalid workspace sync settlement")),
        }
    }
}

pub(super) fn revision(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn repository_path(value: &str) -> bool {
    !value.contains('\0')
        && value
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}
