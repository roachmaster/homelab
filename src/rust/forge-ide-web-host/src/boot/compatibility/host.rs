//! Legacy single-group host registration shims.

use crate::boot::config::HostConfig;
use crate::boot::error::HostError;
use crate::service::HostFactory;
use forge_core::bootstrap::PreparedGroup;

/// Stage one cohesive configured host factory without filesystem/network I/O.
/// Factory values become available through the existing consuming freeze protocol.
pub fn register_host(
    id: impl Into<String>,
    config: HostConfig,
) -> Result<PreparedGroup<HostFactory>, HostError> {
    config.validate()?;
    let id = id.into();
    PreparedGroup::new(id.clone(), &[&id], &[], HostFactory::new(config))
        .map_err(|_| HostError::Configuration("registration identifier"))
}

/// Backward-compatible wrapper preserving `register_host`.
pub fn register_host_legacy(
    id: impl Into<String>,
    config: HostConfig,
) -> Result<PreparedGroup<HostFactory>, HostError> {
    register_host(id, config)
}
