//! Fixed metadata-only Codex RPC client.

use serde_json::{Map, Value};
use std::sync::Arc;
use std::time::Duration;

use super::config::MetadataProcessConfig;
use super::connection::{stop_rpc_process, Connection};
use super::failure::{ProviderFailure, ProviderResult};
use super::port::{MetadataProcess, ProcessPorts, SpawnSpec};

/// Fixed metadata-only argv/RPC allowlist with injected process
/// ownership (CodexMetadataRPC in usage_rpc.py).
pub struct CodexMetadataRPC {
    config: MetadataProcessConfig,
    ports: Arc<ProcessPorts>,
}

impl CodexMetadataRPC {
    pub fn new(config: MetadataProcessConfig, ports: Arc<ProcessPorts>) -> CodexMetadataRPC {
        CodexMetadataRPC { config, ports }
    }

    pub fn config(&self) -> &MetadataProcessConfig {
        &self.config
    }

    fn start(&self, arguments: &[&str]) -> ProviderResult<Box<dyn MetadataProcess>> {
        let mut argv = vec![self.config.binary.to_string_lossy().into_owned()];
        argv.extend(arguments.iter().map(|arg| arg.to_string()));
        let spec = SpawnSpec {
            argv,
            env: self.config.environment(),
            run_uid: self.config.run_uid,
            run_gid: self.config.run_gid,
            piped_stdin: true,
        };
        if self.config.run_uid.is_none() && self.ports.euid == 0 {
            return Err(ProviderFailure::unavailable());
        }
        self.ports.factory.spawn(&spec)
    }

    pub fn version(&self) -> ProviderResult<String> {
        let mut process = self.start(&["--version"])?;
        let result = (|| {
            let timeout = self.config.timeout().min(Duration::from_secs(5));
            let mut connection = Connection::new(&mut *process, timeout);
            let line = connection.line()?;
            let value =
                String::from_utf8(line).map_err(|_| ProviderFailure::new("unsupported_version"))?;
            let value = value.trim();
            if !value.starts_with("codex-cli ") || value.len() > 80 {
                return Err(ProviderFailure::new("unsupported_version"));
            }
            Ok(value["codex-cli ".len()..].to_string())
        })();
        let stop = stop_rpc_process(&self.ports, &mut *process);
        // A failure in the finally-stop replaces the outcome, as in
        // Python.
        stop?;
        result
    }

    pub fn read(&self) -> ProviderResult<Value> {
        let mut process = self.start(&[
            "--no-daemon",
            "app-server",
            "--stdio",
            "-c",
            "analytics.enabled=false",
        ])?;
        let result = (|| {
            let mut connection = Connection::new(&mut *process, self.config.timeout());
            let mut client_info = Map::new();
            client_info.insert("name".into(), Value::String("forge_usage".to_string()));
            client_info.insert("version".into(), Value::String("1".to_string()));
            let mut initialize = Map::new();
            initialize.insert("clientInfo".into(), Value::Object(client_info));
            initialize.insert("capabilities".into(), Value::Null);
            connection.request(1, "initialize", Some(Value::Object(initialize)))?;
            let mut initialized = Map::new();
            initialized.insert("method".into(), Value::String("initialized".to_string()));
            connection.send(&Value::Object(initialized))?;
            let mut read_params = Map::new();
            read_params.insert("refreshToken".into(), Value::Bool(false));
            let account =
                connection.request(2, "account/read", Some(Value::Object(read_params)))?;
            let current = account.get("account").cloned().unwrap_or(Value::Null);
            if current.is_null() {
                return Err(ProviderFailure::new("auth_required"));
            }
            if !current.is_object() {
                return Err(ProviderFailure::new("malformed_metadata"));
            }
            let account_type = current.get("type").and_then(Value::as_str);
            if !matches!(
                account_type,
                Some("chatgpt" | "chatgptAuthTokens" | "personalAccessToken" | "agentIdentity")
            ) {
                let mut result = Map::new();
                result.insert("account".into(), account);
                result.insert("quota".into(), Value::Null);
                result.insert("activity".into(), Value::Null);
                result.insert("quota_after".into(), Value::Null);
                return Ok(Value::Object(result));
            }
            let mut params = Map::new();
            params.insert("supportsLunaReserve".into(), Value::Bool(false));
            params.insert("excludeResetCreditDetails".into(), Value::Bool(true));
            let params = Value::Object(params);
            let quota = connection.request(3, "account/rateLimits/read", Some(params.clone()))?;
            let activity = match connection.request(4, "account/usage/read", None) {
                Ok(activity) => Some(activity),
                Err(error) if error.code == "unavailable" => None,
                Err(error) => return Err(error),
            };
            // Bind the account-wide activity read to the same quota
            // principal.
            let quota_after = connection.request(5, "account/rateLimits/read", Some(params))?;
            let mut result = Map::new();
            result.insert("account".into(), account);
            result.insert("quota".into(), quota);
            result.insert("activity".into(), activity.unwrap_or(Value::Null));
            result.insert("quota_after".into(), quota_after);
            Ok(Value::Object(result))
        })();
        let stop = stop_rpc_process(&self.ports, &mut *process);
        stop?;
        result
    }
}
