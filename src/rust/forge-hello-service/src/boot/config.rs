//! Pure configuration and CLI argument parsing for `forge-hello-service`.

use std::net::SocketAddr;

/// Validated runtime configuration for `forge-hello-service`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelloConfig {
    pub bind_addr: SocketAddr,
    pub service_name: String,
    pub version: String,
    pub release_id: String,
}

impl Default for HelloConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 8080)),
            service_name: "forge-hello-service".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            release_id: "dev".to_string(),
        }
    }
}

impl HelloConfig {
    /// Validate configured fields prior to binding the listening socket.
    pub fn validate(&self) -> Result<(), String> {
        if self.service_name.trim().is_empty() {
            return Err("service_name must not be empty".into());
        }
        if self.version.trim().is_empty() {
            return Err("version must not be empty".into());
        }
        if self.release_id.trim().is_empty() {
            return Err("release_id must not be empty".into());
        }
        Ok(())
    }
}

/// Parse CLI flags (`--bind`, `--service-name`, `--version`, `--release-id`), applying defaults.
pub fn parse_args(args: &[String]) -> Result<HelloConfig, String> {
    let mut cfg = HelloConfig::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--bind" => {
                let raw = args.get(i + 1).ok_or("--bind requires an address")?;
                cfg.bind_addr = raw
                    .parse()
                    .map_err(|e| format!("invalid --bind address `{raw}`: {e}"))?;
                i += 2;
            }
            "--service-name" => {
                let raw = args.get(i + 1).ok_or("--service-name requires a value")?;
                cfg.service_name = raw.clone();
                i += 2;
            }
            "--version" => {
                let raw = args.get(i + 1).ok_or("--version requires a value")?;
                cfg.version = raw.clone();
                i += 2;
            }
            "--release-id" => {
                let raw = args.get(i + 1).ok_or("--release-id requires a value")?;
                cfg.release_id = raw.clone();
                i += 2;
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    cfg.validate()?;
    Ok(cfg)
}
