//! Bounded backoff for an unavailable outbox relay dependency.

use std::time::Duration;

/// The live relay resets the delay after any successful scan.
#[derive(Default)]
pub struct RelayRetry {
    failures: u32,
}

impl RelayRetry {
    pub fn recovering(&self) -> bool {
        self.failures != 0
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }

    pub fn failure_delay(&mut self) -> Duration {
        self.failures = (self.failures + 1).min(5);
        Duration::from_secs(1 << self.failures)
    }
}
