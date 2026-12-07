//! Typed startup configuration and errors for `forge-jobs::boot`.

use crate::{StoreConfig, WorkerConfig};
use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// Pure startup configuration for `forge-jobs`.
#[derive(Clone, Debug)]
pub struct Config {
    pub store: StoreConfig,
    pub worker: WorkerConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            store: StoreConfig {
                directory: PathBuf::from("/var/lib/forge/jobs"),
                max_jobs: 256,
            },
            worker: WorkerConfig {
                poll_interval: Duration::from_millis(25),
                lease: Duration::from_secs(5),
                retries: 2,
            },
        }
    }
}

impl Config {
    pub fn new(directory: impl Into<PathBuf>, max_jobs: usize) -> Self {
        Self {
            store: StoreConfig {
                directory: directory.into(),
                max_jobs,
            },
            ..Self::default()
        }
    }

    /// Pure validation: checks store and worker bounds without touching disk or spawning threads.
    pub fn validate(&self) -> Result<(), BootError> {
        if self.store.directory.as_os_str().is_empty() || !(1..=4096).contains(&self.store.max_jobs)
        {
            return Err(BootError::Configuration(
                "invalid job store directory or max_jobs".into(),
            ));
        }
        validate_worker_config(self.worker)
    }
}

pub(crate) fn validate_worker_config(config: WorkerConfig) -> Result<(), BootError> {
    if config.poll_interval.is_zero()
        || config.poll_interval > Duration::from_secs(5)
        || !(1000..=300_000).contains(&config.lease.as_millis())
        || config.retries > 10
    {
        return Err(BootError::Configuration(
            "invalid job worker timing or retry configuration".into(),
        ));
    }
    Ok(())
}

/// Typed startup failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "jobs configuration error: {msg}"),
            Self::Registration(err) => write!(f, "jobs registration error: {err}"),
            Self::Construction(msg) => write!(f, "jobs construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}
