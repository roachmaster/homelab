//! Selected provider factory.

use serde_json::Value;
use std::sync::Arc;

use crate::muse_process::MuseUsageProcess;
use crate::rpc::{CodexMetadataRPC, ProcessPorts};
use crate::types::text;

use super::clock::UsageClock;
use super::config::{AdapterVersions, UsageProviderConfig};
use super::port::UsageProvider;
use super::providers::{
    AntigravityUsageProvider, CodexUsageProvider, GrokUsageProvider, MuseUsageProvider,
    UnavailableUsageProvider,
};

/// What the provider factory needs to build Muse processes.
pub struct MuseProcessDeps {
    pub ports: Arc<ProcessPorts>,
    pub stager: Arc<dyn crate::muse_process::AuthStager>,
    pub binary_sha256: String,
}

/// Select effect-free factories; only Codex creation probes a safe
/// version (UsageProviderFactory in usage_provider.py).
pub struct UsageProviderFactory {
    config: UsageProviderConfig,
    hmac_key: Vec<u8>,
    ports: Arc<ProcessPorts>,
    muse_deps: Option<Arc<MuseProcessDeps>>,
    versions: AdapterVersions,
    clock: UsageClock,
}

impl UsageProviderFactory {
    pub fn new(
        config: UsageProviderConfig,
        hmac_key: Vec<u8>,
        ports: Arc<ProcessPorts>,
        muse_deps: Option<Arc<MuseProcessDeps>>,
        versions: AdapterVersions,
        clock: UsageClock,
    ) -> Result<UsageProviderFactory, String> {
        if hmac_key.len() < 32 {
            return Err("Usage provider requires an injected private HMAC key".to_string());
        }
        Ok(UsageProviderFactory {
            config,
            hmac_key,
            ports,
            muse_deps,
            versions,
            clock,
        })
    }

    pub fn config(&self) -> &UsageProviderConfig {
        &self.config
    }

    pub fn create(&self) -> Result<Box<dyn UsageProvider>, String> {
        match self.config.provider.as_str() {
            "antigravity" => Ok(Box::new(AntigravityUsageProvider {
                config: self.config.clone(),
                clock: self.clock.clone(),
            })),
            "grok" => Ok(Box::new(GrokUsageProvider {
                config: self.config.clone(),
                clock: self.clock.clone(),
                version: self.versions.grok.clone(),
            })),
            "muse" => {
                let deps = self
                    .muse_deps
                    .clone()
                    .ok_or_else(|| "Muse usage requires process dependencies".to_string())?;
                let process = MuseUsageProcess::new(
                    self.config
                        .process
                        .clone()
                        .ok_or_else(|| "Muse usage requires process configuration".to_string())?,
                    deps.ports.clone(),
                    deps.stager.clone(),
                    deps.binary_sha256.clone(),
                )?;
                Ok(Box::new(MuseUsageProvider {
                    config: self.config.clone(),
                    process: Box::new(process),
                    clock: self.clock.clone(),
                    version: self.versions.muse.clone(),
                }))
            }
            _ => {
                let process = self
                    .config
                    .process
                    .clone()
                    .ok_or_else(|| "Codex usage requires process configuration".to_string())?;
                let rpc = CodexMetadataRPC::new(process, self.ports.clone());
                match rpc.version() {
                    Ok(version) => {
                        if text(&Value::String(version.clone()), 64, false).is_err() {
                            return Ok(Box::new(UnavailableUsageProvider {
                                config: self.config.clone(),
                                code: "unavailable".to_string(),
                                version: "unknown".to_string(),
                            }));
                        }
                        if version != self.versions.codex {
                            return Ok(Box::new(UnavailableUsageProvider {
                                config: self.config.clone(),
                                code: "unsupported_version".to_string(),
                                version,
                            }));
                        }
                        Ok(Box::new(CodexUsageProvider {
                            config: self.config.clone(),
                            rpc,
                            hmac_key: self.hmac_key.clone(),
                            version,
                            clock: self.clock.clone(),
                        }))
                    }
                    Err(error) => Ok(Box::new(UnavailableUsageProvider {
                        config: self.config.clone(),
                        code: error.code,
                        version: "unknown".to_string(),
                    })),
                }
            }
        }
    }
}
