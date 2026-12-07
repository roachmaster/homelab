//! Selects notification channels and the live PostgreSQL transport.

use std::sync::Arc;

use crate::config::PgConfig;
use crate::io_client::{NativeWakeProvider, WakeChannel, WakeProvider};

pub(crate) fn wake_provider(config: PgConfig, channel: WakeChannel) -> Arc<dyn WakeProvider> {
    Arc::new(NativeWakeProvider::new(config, channel))
}
