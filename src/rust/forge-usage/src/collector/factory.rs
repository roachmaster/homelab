//! Selected collector factory.

use serde_json::Value;
use std::sync::Arc;

use crate::provider::{UsageProvider, UsageProviderFactory};
use crate::types::{identifier, MAX_PROVIDERS};

use super::port::{CollectorClock, UsagePollStore};
use super::usage_collector::{check_timing, UsageCollector};

/// Effect-free selection; construction/acquisition happens only in
/// create (UsageCollectorFactory in usage_collector.py).
pub struct UsageCollectorFactory {
    factories: Option<Vec<UsageProviderFactory>>,
    store: Option<Arc<dyn UsagePollStore>>,
    interval: f64,
    ttl: f64,
    clock: CollectorClock,
}

impl UsageCollectorFactory {
    pub fn new(
        factories: Option<Vec<UsageProviderFactory>>,
        store: Option<Arc<dyn UsagePollStore>>,
        poll_interval: f64,
        outbox_ttl: f64,
        clock: CollectorClock,
    ) -> Result<UsageCollectorFactory, String> {
        if let Some(factories) = &factories {
            if factories.is_empty() || factories.len() > MAX_PROVIDERS || store.is_none() {
                return Err("Usage collector requires provider factories and store".to_string());
            }
            let mut seen = std::collections::HashSet::new();
            for factory in factories {
                let alias = factory.config().alias.clone();
                identifier(&Value::String(alias.clone())).map_err(|error| error.0.to_string())?;
                if !seen.insert(alias) {
                    return Err("Duplicate usage provider alias".to_string());
                }
            }
        }
        check_timing(poll_interval, outbox_ttl)?;
        Ok(UsageCollectorFactory {
            factories,
            store,
            interval: poll_interval,
            ttl: outbox_ttl,
            clock,
        })
    }

    pub fn create(&self) -> Result<Option<UsageCollector>, String> {
        let Some(factories) = &self.factories else {
            return Ok(None);
        };
        let store = self
            .store
            .clone()
            .ok_or_else(|| "Usage collector requires provider factories and store".to_string())?;
        let mut providers: Vec<Box<dyn UsageProvider>> = Vec::new();
        let acquire = |factory: &UsageProviderFactory,
                       providers: &mut Vec<Box<dyn UsageProvider>>|
         -> Result<(), String> {
            let provider = factory.create()?;
            if provider.config().alias != factory.config().alias {
                return Err("Selected usage provider identity changed".to_string());
            }
            providers.push(provider);
            Ok(())
        };
        for factory in factories {
            if let Err(error) = acquire(factory, &mut providers) {
                for provider in providers.iter().rev() {
                    provider.close();
                }
                return Err(error);
            }
        }
        UsageCollector::new(
            providers,
            store,
            self.interval,
            self.ttl,
            self.clock.clone(),
        )
        .map(Some)
    }
}
