//! Dedicated wakeup subscriptions for Forge stores.

use std::time::Duration;

use crate::error::AdapterError;

#[derive(Clone, Copy)]
pub(crate) enum WakeChannel {
    CiEvents,
    Publication,
    Gpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    Signal,
    Timeout,
    Disconnected,
}

pub(crate) trait WakeSubscription: Send {
    fn wait(&mut self, timeout: Duration) -> Wake;
}

pub(crate) trait WakeProvider: Send + Sync {
    fn subscribe(&self) -> Result<Box<dyn WakeSubscription>, AdapterError>;
}
