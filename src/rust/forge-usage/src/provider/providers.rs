//! Selected native usage provider implementations.

use serde_json::Value;

use crate::rpc::{CodexMetadataRPC, ProviderFailure, ProviderResult};
use crate::types::text;

use super::clock::UsageClock;
use super::config::UsageProviderConfig;
use super::port::{MuseReader, UsageProvider};
use super::quota::{activity_value, hmac_sha256_hex, quota_windows};
use super::snapshot::{empty_allowance, snapshot, unknown_activity, SnapshotProvenance};

/// Headless usage is obtained from owned attempts; no quota polling
/// exists.
pub struct AntigravityUsageProvider {
    pub(super) config: UsageProviderConfig,
    pub(super) clock: UsageClock,
}

impl UsageProvider for AntigravityUsageProvider {
    fn config(&self) -> &UsageProviderConfig {
        &self.config
    }

    fn read_snapshot(&self) -> ProviderResult<Value> {
        snapshot(
            "unknown",
            Some((self.clock)()),
            SnapshotProvenance {
                source: "agy-headless/allowance-capability",
                version: "unknown",
            },
            None,
            empty_allowance("unsupported", Some("unsupported_headless")),
            unknown_activity("unknown"),
            None,
        )
    }
}

/// No qualified headless allowance schema; no daemon/OAuth polling.
pub struct GrokUsageProvider {
    pub(super) config: UsageProviderConfig,
    pub(super) clock: UsageClock,
    pub(super) version: String,
}

impl UsageProvider for GrokUsageProvider {
    fn config(&self) -> &UsageProviderConfig {
        &self.config
    }

    fn manual_refresh_only(&self) -> bool {
        true
    }

    fn read_snapshot(&self) -> ProviderResult<Value> {
        snapshot(
            "unknown",
            Some((self.clock)()),
            SnapshotProvenance {
                source: "grok-headless/allowance-capability",
                version: &self.version,
            },
            None,
            empty_allowance("unsupported", Some("unsupported_headless")),
            unknown_activity("unknown"),
            None,
        )
    }
}

/// One explicit metadata read; absence is never zero or unlimited
/// quota.
pub struct MuseUsageProvider {
    pub(super) config: UsageProviderConfig,
    pub(super) process: Box<dyn MuseReader>,
    pub(super) clock: UsageClock,
    pub(super) version: String,
}

impl UsageProvider for MuseUsageProvider {
    fn config(&self) -> &UsageProviderConfig {
        &self.config
    }

    fn manual_refresh_only(&self) -> bool {
        true
    }

    fn read_snapshot(&self) -> ProviderResult<Value> {
        let raw = self.process.read()?;
        let valid = (|| {
            let object = raw.as_object()?;
            if object.len() != 4
                || !["schemaVersion", "allowance", "reason", "hint"]
                    .iter()
                    .all(|key| object.contains_key(*key))
            {
                return None;
            }
            if object["schemaVersion"].as_i64() != Some(1)
                || !object["allowance"].is_null()
                || object["reason"].as_str() != Some("no_allowance")
                || !object["hint"].is_null()
            {
                return None;
            }
            Some(())
        })();
        if valid.is_none() {
            return Err(ProviderFailure::new("malformed_metadata"));
        }
        snapshot(
            "fresh",
            Some((self.clock)()),
            SnapshotProvenance {
                source: "muse-cli/usage-json-v1",
                version: &self.version,
            },
            Some("setup_required"),
            empty_allowance("unsupported", Some("no_allowance")),
            unknown_activity("unknown"),
            None,
        )
    }
}

pub struct UnavailableUsageProvider {
    pub(super) config: UsageProviderConfig,
    pub(super) code: String,
    pub version: String,
}

impl UsageProvider for UnavailableUsageProvider {
    fn config(&self) -> &UsageProviderConfig {
        &self.config
    }

    fn manual_refresh_only(&self) -> bool {
        self.config.provider == "muse"
    }

    fn read_snapshot(&self) -> ProviderResult<Value> {
        Err(ProviderFailure::new(&self.code))
    }
}

pub struct CodexUsageProvider {
    pub(super) config: UsageProviderConfig,
    pub(super) rpc: CodexMetadataRPC,
    pub(super) hmac_key: Vec<u8>,
    pub version: String,
    pub(super) clock: UsageClock,
}

impl UsageProvider for CodexUsageProvider {
    fn config(&self) -> &UsageProviderConfig {
        &self.config
    }

    fn read_snapshot(&self) -> ProviderResult<Value> {
        let raw = self.rpc.read()?;
        let object = raw
            .as_object()
            .ok_or_else(|| ProviderFailure::new("malformed_metadata"))?;
        let quota = object.get("quota").cloned().unwrap_or(Value::Null);
        if quota.is_null() {
            return snapshot(
                "unknown",
                Some((self.clock)()),
                SnapshotProvenance {
                    source: "codex-app-server/account-metadata",
                    version: &self.version,
                },
                None,
                empty_allowance("unsupported", Some("unsupported_auth_mode")),
                unknown_activity("unknown"),
                None,
            );
        }
        let after = object.get("quota_after").cloned().unwrap_or(Value::Null);
        if !quota.is_object() || !after.is_object() {
            return Err(ProviderFailure::new("malformed_metadata"));
        }
        let identity = quota.get("accountId").cloned().unwrap_or(Value::Null);
        let next_identity = after.get("accountId").cloned().unwrap_or(Value::Null);
        for value in [&identity, &next_identity] {
            if !value.is_null() {
                text(value, 256, false).map_err(|_| ProviderFailure::new("malformed_metadata"))?;
            }
        }
        if identity != next_identity {
            return Err(ProviderFailure::new("account_changed"));
        }
        let normalized = quota_windows(&after)?;
        // One unavailable metric must not discard valid allowance data.
        let activity = activity_value(object.get("activity").filter(|value| !value.is_null()))
            .unwrap_or_else(|_| unknown_activity("unavailable"));
        let binding = if let Some(identity) = identity.as_str() {
            let mut message = b"codex\0".to_vec();
            message.extend_from_slice(identity.as_bytes());
            Some(hmac_sha256_hex(&self.hmac_key, &message))
        } else {
            None
        };
        snapshot(
            "fresh",
            Some((self.clock)()),
            SnapshotProvenance {
                source: "codex-app-server/account-metadata",
                version: &self.version,
            },
            None,
            normalized,
            activity,
            binding,
        )
    }
}
