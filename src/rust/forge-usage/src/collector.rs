//! One bounded metadata operation between jobs (usage_collector.py);
//! no generation or registry lookup.

mod factory;
mod hmac_key;
mod port;
mod usage_collector;

pub use port::{CollectorClock, UsagePollStore, system_monotonic};
pub use usage_collector::UsageCollector;
pub use factory::UsageCollectorFactory;
pub use hmac_key::read_hmac_key;

#[cfg(test)]
use crate::provider::UsageProvider;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
#[path = "collector_test.rs"]
mod tests;
