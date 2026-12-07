//! Selected native usage provider configuration.

use serde_json::Value;

use crate::rpc::MetadataProcessConfig;
use crate::types::{identifier, text};

#[derive(Debug, Clone, PartialEq)]
pub struct UsageProviderConfig {
    pub alias: String,
    pub label: String,
    pub provider: String,
    pub model: String,
    pub process: Option<MetadataProcessConfig>,
}

impl UsageProviderConfig {
    pub fn new(
        alias: &str,
        label: &str,
        provider: &str,
        model: &str,
        process: Option<MetadataProcessConfig>,
    ) -> Result<UsageProviderConfig, String> {
        identifier(&Value::String(alias.to_string())).map_err(|error| error.0.to_string())?;
        text(&Value::String(label.to_string()), 128, false).map_err(|error| error.0.to_string())?;
        text(&Value::String(model.to_string()), 128, false).map_err(|error| error.0.to_string())?;
        if !["antigravity", "codex", "grok", "muse"].contains(&provider) {
            return Err("Unknown usage provider".to_string());
        }
        if matches!(provider, "codex" | "muse") && process.is_none() {
            return Err("Native usage requires typed process configuration".to_string());
        }
        if provider == "muse" {
            if let Some(process) = &process {
                if process.code_home.is_some() {
                    return Err("Muse usage requires isolated native state".to_string());
                }
            }
        }
        Ok(UsageProviderConfig {
            alias: alias.to_string(),
            label: label.to_string(),
            provider: provider.to_string(),
            model: model.to_string(),
            process,
        })
    }
}

/// The pinned adapter versions from the worker POLICY document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterVersions {
    pub codex: String,
    pub grok: String,
    pub muse: String,
}
