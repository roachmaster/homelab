//! Bounded metadata polling between jobs.

use serde_json::Value;
use std::sync::Arc;

use crate::provider::UsageProvider;
use crate::types::{
    exact, identifier, is_uuid36, validate_snapshot, InvalidUsage, UsageResult, MAX_PROVIDERS,
};

use super::port::{CollectorClock, UsagePollStore};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Poll {
    profile_alias: String,
    generation: i64,
    configuration_epoch: i64,
}

fn poll_value(alias: &str, generation: &Value, epoch: &Value) -> UsageResult<Poll> {
    let valid = |value: &Value| crate::types::int_in_range(value, 1, (1i64 << 53) - 1);
    if !valid(generation) {
        return Err(InvalidUsage("invalid metadata poll generation"));
    }
    if !valid(epoch) {
        return Err(InvalidUsage("invalid metadata configuration epoch"));
    }
    Ok(Poll {
        profile_alias: identifier(&Value::String(alias.to_string()))?,
        generation: generation.as_i64().unwrap_or(0),
        configuration_epoch: epoch.as_i64().unwrap_or(0),
    })
}

fn poll_from(alias: &str, value: &Value) -> UsageResult<Poll> {
    let object = exact(value, &["generation", "configuration_epoch"])?;
    poll_value(alias, &object["generation"], &object["configuration_epoch"])
}

struct Pending {
    poll: Poll,
    snapshot: Option<Value>,
    expires_at: f64,
}

pub(super) fn check_timing(poll_interval: f64, outbox_ttl: f64) -> Result<(), String> {
    let valid = |value: f64| value.is_finite() && (5.0..=3600.0).contains(&value);
    if !valid(poll_interval) || !valid(outbox_ttl) {
        return Err("Invalid usage collector timing".to_string());
    }
    Ok(())
}

/// Owns ready provider ports and a scoped store. Every call is
/// bounded (UsageCollector in usage_collector.py).
///
/// Failed database publication retains one sanitized snapshot for
/// retry without making another provider request. The durable refresh
/// request itself belongs to the store. A worker restart can safely
/// re-poll metadata, never coding work.
pub struct UsageCollector {
    providers: Vec<Box<dyn UsageProvider>>,
    store: Arc<dyn UsagePollStore>,
    interval: f64,
    ttl: f64,
    clock: CollectorClock,
    next_due: Vec<f64>,
    index: usize,
    pending: Option<Pending>,
}

impl UsageCollector {
    pub fn new(
        providers: Vec<Box<dyn UsageProvider>>,
        store: Arc<dyn UsagePollStore>,
        poll_interval: f64,
        outbox_ttl: f64,
        clock: CollectorClock,
    ) -> Result<UsageCollector, String> {
        if providers.is_empty() || providers.len() > MAX_PROVIDERS {
            return Err("Usage collector requires selected providers and store".to_string());
        }
        let mut seen = std::collections::HashSet::new();
        for provider in &providers {
            let alias = provider.config().alias.clone();
            identifier(&Value::String(alias.clone())).map_err(|error| error.0.to_string())?;
            if !seen.insert(alias) {
                return Err("Usage collector requires selected providers and store".to_string());
            }
        }
        check_timing(poll_interval, outbox_ttl)?;
        let count = providers.len();
        Ok(UsageCollector {
            providers,
            store,
            interval: poll_interval,
            ttl: outbox_ttl,
            clock,
            next_due: vec![0.0; count],
            index: 0,
            pending: None,
        })
    }

    fn provider_index(&self, alias: &str) -> Option<usize> {
        self.providers
            .iter()
            .position(|provider| provider.config().alias == alias)
    }

    fn failed(&self, poll: &Poll, code: &str) -> bool {
        // A telemetry outage must not fail completed coding work or
        // spin.
        self.store
            .fail_usage_poll(
                &poll.profile_alias,
                poll.generation,
                poll.configuration_epoch,
                code,
            )
            .is_ok()
    }

    fn publish_pending(&mut self) -> bool {
        let now = (self.clock)();
        let pending = self.pending.as_mut().expect("pending present");
        if now >= pending.expires_at {
            pending.snapshot = None;
        }
        let poll = pending.poll.clone();
        if pending.snapshot.is_none() {
            if !self.failed(&poll, "unavailable") {
                return false;
            }
        } else {
            let snapshot = pending.snapshot.clone().expect("snapshot present");
            // False from the store means an old generation/epoch; it
            // must be discarded, not repeatedly retried or rewritten
            // using a new generation.
            if self
                .store
                .record_usage(
                    &poll.profile_alias,
                    poll.generation,
                    poll.configuration_epoch,
                    &snapshot,
                )
                .is_err()
            {
                return false;
            }
        }
        self.pending = None;
        true
    }

    pub fn run_once(&mut self) -> bool {
        if self.pending.is_some() {
            return self.publish_pending();
        }
        let refresh = match self.store.next_refresh() {
            Ok(refresh) => refresh,
            Err(_) => return false,
        };
        let poll = if let Some(refresh) = refresh {
            let parsed = (|| {
                let object = exact(
                    &refresh,
                    &[
                        "refresh_id",
                        "profile_alias",
                        "generation",
                        "configuration_epoch",
                    ],
                )?;
                let refresh_id = object["refresh_id"].as_str().unwrap_or_default();
                if !is_uuid36(refresh_id) {
                    return Err(InvalidUsage("invalid metadata refresh identity"));
                }
                let alias = identifier(&object["profile_alias"])?;
                poll_value(
                    &alias,
                    &object["generation"],
                    &object["configuration_epoch"],
                )
            })();
            match parsed {
                Ok(poll) => poll,
                Err(_) => return false,
            }
        } else {
            let now = (self.clock)();
            let mut chosen: Option<usize> = None;
            for offset in 0..self.providers.len() {
                let index = (self.index + offset) % self.providers.len();
                if self.providers[index].manual_refresh_only() {
                    continue;
                }
                if now >= self.next_due[index] {
                    chosen = Some(index);
                    self.index = (index + 1) % self.providers.len();
                    break;
                }
            }
            let Some(index) = chosen else {
                return false;
            };
            let alias = self.providers[index].config().alias.clone();
            let begun = self.store.begin_usage_poll(&alias);
            match begun {
                Ok(value) => match poll_from(&alias, &value) {
                    Ok(poll) => poll,
                    Err(_) => return false,
                },
                Err(_) => return false,
            }
        };
        if let Some(index) = self.provider_index(&poll.profile_alias) {
            self.next_due[index] = (self.clock)() + self.interval;
        }
        let Some(index) = self.provider_index(&poll.profile_alias) else {
            return self.failed(&poll, "unknown_profile");
        };
        let snapshot = match self.providers[index].read_snapshot() {
            Ok(snapshot) => match validate_snapshot(&snapshot) {
                Ok(()) => snapshot,
                Err(_) => return self.failed(&poll, "malformed_metadata"),
            },
            Err(error) => {
                let code = if error.code.is_empty() {
                    "unavailable".to_string()
                } else {
                    error.code.clone()
                };
                return self.failed(&poll, &code);
            }
        };
        self.pending = Some(Pending {
            poll,
            snapshot: Some(snapshot),
            expires_at: (self.clock)() + self.ttl,
        });
        self.publish_pending()
    }
}
