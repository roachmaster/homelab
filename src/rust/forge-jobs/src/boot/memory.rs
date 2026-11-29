//! In-memory `MemoryJobStore` test double for `forge-jobs::boot`.

use crate::boot::{BootError, JobStoreClient, JobStoreRequest, JobStoreResponse, STORE_BINDING};
use crate::{Claim, JobError, JobId, JobStore, Owner, Receipt, State, Status, Work};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.jobs.memory";

#[derive(Clone, Debug)]
struct Record {
    owner: Owner,
    key: String,
    work: Work,
    status: Status,
    lease_until: Option<u64>,
}

/// Thread-safe in-memory `JobStore` double with zero filesystem access.
#[derive(Clone, Debug)]
pub struct MemoryJobStore {
    max_jobs: usize,
    jobs: Arc<Mutex<Vec<Record>>>,
}

impl Default for MemoryJobStore {
    fn default() -> Self {
        Self::new(256)
    }
}

impl MemoryJobStore {
    pub fn new(max_jobs: usize) -> Self {
        Self {
            max_jobs,
            jobs: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

fn index(id: JobId) -> Option<usize> {
    usize::try_from(id.0.checked_sub(1)?).ok()
}

fn deadline(now: u64, lease: u64) -> Result<u64, JobError> {
    now.checked_add(lease)
        .filter(|_| lease != 0)
        .ok_or(JobError::InvalidConfiguration)
}

impl JobStore for MemoryJobStore {
    fn submit(&self, owner: &Owner, key: &str, work: Work) -> Result<Receipt, JobError> {
        if key.is_empty() || key.len() > 64 {
            return Err(JobError::InvalidRequest);
        }
        let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(record) = jobs
            .iter()
            .find(|record| &record.owner == owner && record.key == key)
        {
            if record.work != work {
                return Err(JobError::Conflict);
            }
            return Ok(Receipt {
                id: record.status.id,
            });
        }
        if jobs.len() >= self.max_jobs {
            return Err(JobError::Capacity);
        }
        let id = JobId(jobs.len() as u64 + 1);
        jobs.push(Record {
            owner: owner.clone(),
            key: key.to_string(),
            work,
            status: Status {
                id,
                state: State::Queued,
                attempt: 0,
            },
            lease_until: None,
        });
        Ok(Receipt { id })
    }

    fn status(&self, owner: &Owner, id: JobId) -> Result<Status, JobError> {
        let jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        index(id)
            .and_then(|i| jobs.get(i))
            .filter(|record| &record.owner == owner)
            .map(|record| record.status)
            .ok_or(JobError::NotFound)
    }

    fn cancel(&self, owner: &Owner, id: JobId) -> Result<Status, JobError> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        let record = index(id)
            .and_then(|i| jobs.get_mut(i))
            .filter(|record| &record.owner == owner)
            .ok_or(JobError::NotFound)?;
        if matches!(record.status.state, State::Queued | State::Running) {
            record.status.state = State::Cancelled;
            record.lease_until = None;
        }
        Ok(record.status)
    }

    fn claim(&self, now: u64, lease: u64, retries: u32) -> Result<Option<Claim>, JobError> {
        let until = deadline(now, lease)?;
        let max_attempts = retries
            .checked_add(1)
            .ok_or(JobError::InvalidConfiguration)?;
        let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        for record in jobs.iter_mut() {
            if record.lease_until.is_some_and(|u| u <= now) {
                record.lease_until = None;
                record.status.state = if record.status.attempt < max_attempts {
                    State::Queued
                } else {
                    State::Failed
                };
            }
        }
        let Some(record) = jobs
            .iter_mut()
            .find(|record| record.status.state == State::Queued)
        else {
            return Ok(None);
        };
        record.status.attempt += 1;
        record.status.state = State::Running;
        record.lease_until = Some(until);
        Ok(Some(Claim {
            id: record.status.id,
            attempt: record.status.attempt,
            work: record.work,
        }))
    }

    fn renew(&self, claim: Claim, now: u64, lease: u64) -> Result<(), JobError> {
        let until = deadline(now, lease)?;
        let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        let record = index(claim.id)
            .and_then(|i| jobs.get_mut(i))
            .filter(|record| {
                record.status.attempt == claim.attempt
                    && record.work == claim.work
                    && record.lease_until.is_some_and(|d| now < d)
            })
            .ok_or(JobError::StaleAttempt)?;
        record.lease_until = Some(until);
        Ok(())
    }

    fn finish(&self, claim: Claim, now: u64, result: u64) -> Result<(), JobError> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        let record = index(claim.id)
            .and_then(|i| jobs.get_mut(i))
            .filter(|record| {
                record.status.attempt == claim.attempt
                    && record.work == claim.work
                    && record.lease_until.is_some_and(|d| now < d)
            })
            .ok_or(JobError::StaleAttempt)?;
        record.status.state = State::Succeeded { result };
        record.lease_until = None;
        Ok(())
    }
}

impl IoClient for MemoryJobStore {
    type Request = JobStoreRequest;
    type Response = JobStoreResponse;
    type Error = JobError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        JobStoreClient::new(Arc::new(self.clone())).execute(request)
    }
}

/// Seed configuration for `MemoryJobStore`.
#[derive(Clone, Debug)]
pub struct MemorySeed {
    pub max_jobs: usize,
}

impl Default for MemorySeed {
    fn default() -> Self {
        Self { max_jobs: 256 }
    }
}

impl MemorySeed {
    pub fn new(max_jobs: usize) -> Self {
        Self { max_jobs }
    }
}

/// Repeatable `Factory` for `Arc<MemoryJobStore>`.
#[derive(Clone, Debug)]
pub struct MemoryStoreFactory {
    store: Arc<MemoryJobStore>,
}

impl Factory<Arc<MemoryJobStore>> for MemoryStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<Arc<MemoryJobStore>, Self::Error> {
        Ok(Arc::clone(&self.store))
    }
}

/// Stage `MemoryJobStore` under `STORE_BINDING` (`forge.jobs.store`) with `requires: &[]`.
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryStoreFactory>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[STORE_BINDING],
        &[],
        MemoryStoreFactory {
            store: Arc::new(MemoryJobStore::new(seed.max_jobs)),
        },
    )
    .map_err(BootError::Registration)
}
