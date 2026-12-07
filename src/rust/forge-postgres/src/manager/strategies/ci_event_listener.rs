//! Forge CI wakeup policy and cooperative cancellation.

use forge_ci_common::store::{JenkinsListener, JenkinsStoreError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::boot::wake_provider;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{Wake, WakeChannel, WakeProvider, WakeSubscription};

/// Waits for Jenkins events while honoring the caller's stop flag.
pub struct PgCiEventListener {
    subscription: Box<dyn WakeSubscription>,
}

impl PgCiEventListener {
    pub fn connect(config: &PgConfig) -> Result<Self, JenkinsStoreError> {
        Self::subscribe(wake_provider(config.clone(), WakeChannel::CiEvents).as_ref())
    }

    pub(crate) fn subscribe(provider: &dyn WakeProvider) -> Result<Self, JenkinsStoreError> {
        Ok(Self {
            subscription: provider.subscribe().map_err(|error| {
                JenkinsStoreError::Unavailable(match error {
                    AdapterError::Unavailable(message) => message,
                    other => other.to_string(),
                })
            })?,
        })
    }
}

impl JenkinsListener for PgCiEventListener {
    fn wait_for_signal(&mut self, timeout_seconds: f64, stop: Option<&AtomicBool>) -> bool {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout_seconds.max(0.0));
        loop {
            if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let slice = if stop.is_some() {
                remaining.min(Duration::from_millis(250))
            } else {
                remaining
            };
            match self.subscription.wait(slice) {
                Wake::Signal => return true,
                Wake::Timeout => continue,
                Wake::Disconnected => return false,
            }
        }
    }
}
