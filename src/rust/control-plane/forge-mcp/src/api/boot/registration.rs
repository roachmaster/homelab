//! MCP Mission Control port and service registration.

use super::config::Config;
use super::error::BootError;
use super::factory::{ClientFactory, Factories};
use crate::contract::{McError, McRequest, McResponse};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;

pub const GROUP_ID: &str = "forge.mcp";
pub const MISSION_CONTROL_BINDING: &str = "forge.mcp.mission_control";

pub type MissionControlRequest = McRequest;
pub type MissionControlResponse = McResponse;
pub type MissionControlError = McError;

/// Stage any `IoClient` implementing the Mission Control contract under `MISSION_CONTROL_BINDING`.
pub fn register_with<C>(config: Config, client: C) -> Result<PreparedGroup<Factories<C>>, BootError>
where
    C: IoClient<Request = McRequest, Response = McResponse, Error = McError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[MISSION_CONTROL_BINDING],
        &[],
        Factories {
            mission_control: ClientFactory {
                client,
                fail_on_create: false,
            },
        },
    )
    .map_err(BootError::Registration)
}
