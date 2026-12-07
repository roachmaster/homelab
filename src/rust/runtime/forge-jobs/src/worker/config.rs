use crate::JobError;
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct WorkerConfig {
    pub poll_interval: Duration,
    pub lease: Duration,
    pub retries: u32,
}

impl WorkerConfig {
    pub(super) fn validate(self) -> Result<(), JobError> {
        if self.poll_interval.is_zero()
            || self.poll_interval > Duration::from_secs(5)
            || !(1000..=300_000).contains(&self.lease.as_millis())
            || self.retries > 10
        {
            return Err(JobError::InvalidConfiguration);
        }
        Ok(())
    }
}
