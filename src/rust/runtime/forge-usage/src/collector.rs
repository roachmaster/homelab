//! One bounded metadata operation between jobs (usage_collector.py);
//! no generation or registry lookup.

mod factory;
mod hmac_key;
mod port;
mod usage_collector;

pub use factory::UsageCollectorFactory;
pub use hmac_key::read_hmac_key;
pub use port::{system_monotonic, CollectorClock, UsagePollStore};
pub use usage_collector::UsageCollector;

#[cfg(test)]
use crate::provider::UsageProvider;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
#[path = "collector_test.rs"]
mod tests;
