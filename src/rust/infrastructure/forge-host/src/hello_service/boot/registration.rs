//! Validate hello configuration and stage the listener factory.

use crate::hello_service::{HelloConfig, HelloServer};
use forge_core::bootstrap::{PreparedGroup, Registry};
use forge_core::provider::Factory;

pub const GROUP_ID: &str = "forge.hello_service";
pub const SERVER_BINDING: &str = "forge.hello_service.server";

/// Binds the scoped listener when the selected recipe is created.
pub struct HelloServerFactory(HelloConfig);

impl Factory<HelloServer> for HelloServerFactory {
    type Error = String;

    fn create(&self) -> Result<HelloServer, Self::Error> {
        HelloServer::bind(self.0.clone())
    }
}

/// Stage a validated listener recipe without opening a socket.
pub fn register(config: HelloConfig) -> Result<PreparedGroup<HelloServerFactory>, String> {
    config.validate()?;
    PreparedGroup::new(GROUP_ID, &[SERVER_BINDING], &[], HelloServerFactory(config))
        .map_err(|error| error.to_string())
}

/// Create the listener after validating the selected startup registry.
pub fn assemble(config: HelloConfig) -> Result<HelloServer, String> {
    let frozen = Registry::new()
        .register(register(config)?)
        .map_err(|error| error.to_string())?
        .freeze()
        .map_err(|error| error.to_string())?;
    let ((), factory) = frozen.into_factories();
    factory.create()
}
