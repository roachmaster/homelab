//! Selected native usage adapters (usage_provider.py); no scraping,
//! generation, login or fallback.

mod clock;
mod config;
mod factory;
mod port;
mod providers;
mod quota;
mod snapshot;

pub use clock::{system_clock, utc_now_iso, UsageClock};
pub(crate) use clock::iso_from_epoch;
pub use config::{AdapterVersions, UsageProviderConfig};
pub use factory::{MuseProcessDeps, UsageProviderFactory};
pub use port::{MuseReader, UsageProvider};
pub use providers::{
    AntigravityUsageProvider, CodexUsageProvider, GrokUsageProvider, MuseUsageProvider,
    UnavailableUsageProvider,
};

#[cfg(test)]
use crate::rpc::{MetadataProcessConfig, ProviderResult};
#[cfg(test)]
use quota::{activity_value, hmac_sha256_hex, quota_windows};
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
#[path = "provider_test.rs"]
mod tests;
