use super::file_store::FileStore;
use super::records::{Data, Record, REQUEST_LOCK_WAIT};
use crate::jobs::check_token;
use crate::{Claim, JobError, JobId, JobStore, Owner, Receipt, State, Status, Work};
use std::time::Duration;

fn index(id: JobId) -> Option<usize> {
    usize::try_from(id.0.checked_sub(1)?).ok()
}

fn record<'a>(data: &'a mut Data, owner: &Owner, id: JobId) -> Result<&'a mut Record, JobError> {
    index(id)
        .and_then(|index| data.jobs.get_mut(index))
        .filter(|record| &record.owner == owner)
        .ok_or(JobError::NotFound)
}

fn current(data: &mut Data, claim: Claim, now: u64) -> Result<&mut Record, JobError> {
    index(claim.id)
        .and_then(|index| data.jobs.get_mut(index))
        .filter(|record| {
            record.status.attempt == claim.attempt
                && record.work == claim.work
                && record.lease_until.is_some_and(|deadline| now < deadline)
        })
        .ok_or(JobError::StaleAttempt)
}

fn deadline(now: u64, lease: u64) -> Result<u64, JobError> {
    now.checked_add(lease)
        .filter(|_| lease != 0)
        .ok_or(JobError::InvalidConfiguration)
}

impl JobStore for FileStore {
    fn submit(&self, owner: &Owner, key: &str, work: Work) -> Result<Receipt, JobError> {
        check_token(&owner.0)?;
        check_token(key)?;
        work.validate()?;
        self.access(REQUEST_LOCK_WAIT, |data| {
            if let Some(record) = data
                .jobs
                .iter()
                .find(|record| &record.owner == owner && record.key == key)
            {
                if record.work != work {
                    return Err(JobError::Conflict);
                }
                return Ok((
                    Receipt {
                        id: record.status.id,
                    },
                    false,
                ));
            }
            if data.jobs.len() >= self.max_jobs {
                return Err(JobError::Capacity);
            }
            let id = JobId(data.jobs.len() as u64 + 1);
            data.jobs.push(Record {
                owner: owner.clone(),
                key: key.into(),
                work,
                status: Status {
                    id,
                    state: State::Queued,
                    attempt: 0,
                },
                lease_until: None,
            });
            Ok((Receipt { id }, true))
        })
    }

    fn status(&self, owner: &Owner, id: JobId) -> Result<Status, JobError> {
        self.access(REQUEST_LOCK_WAIT, |data| {
            Ok((record(data, owner, id)?.status, false))
        })
    }

    fn cancel(&self, owner: &Owner, id: JobId) -> Result<Status, JobError> {
        self.access(REQUEST_LOCK_WAIT, |data| {
            let record = record(data, owner, id)?;
            let changed = matches!(record.status.state, State::Queued | State::Running);
            if changed {
                record.status.state = State::Cancelled;
                record.lease_until = None;
            }
            Ok((record.status, changed))
        })
    }

    fn claim(&self, now: u64, lease: u64, retries: u32) -> Result<Option<Claim>, JobError> {
        let until = deadline(now, lease)?;
        let max_attempts = retries
            .checked_add(1)
            .ok_or(JobError::InvalidConfiguration)?;
        self.access(Duration::ZERO, |data| {
            let mut changed = false;
            for record in &mut data.jobs {
                if record.lease_until.is_some_and(|until| until <= now) {
                    record.lease_until = None;
                    record.status.state = if record.status.attempt < max_attempts {
                        State::Queued
                    } else {
                        State::Failed
                    };
                    changed = true;
                }
            }
            let Some(record) = data
                .jobs
                .iter_mut()
                .find(|record| record.status.state == State::Queued)
            else {
                return Ok((None, changed));
            };
            record.status.attempt += 1;
            record.status.state = State::Running;
            record.lease_until = Some(until);
            Ok((
                Some(Claim {
                    id: record.status.id,
                    attempt: record.status.attempt,
                    work: record.work,
                }),
                true,
            ))
        })
    }

    fn renew(&self, claim: Claim, now: u64, lease: u64) -> Result<(), JobError> {
        let until = deadline(now, lease)?;
        self.access(Duration::ZERO, |data| {
            current(data, claim, now)?.lease_until = Some(until);
            Ok(((), true))
        })
    }

    fn finish(&self, claim: Claim, now: u64, result: u64) -> Result<(), JobError> {
        self.access(Duration::ZERO, |data| {
            let record = current(data, claim, now)?;
            record.status.state = State::Succeeded { result };
            record.lease_until = None;
            Ok(((), true))
        })
    }
}
