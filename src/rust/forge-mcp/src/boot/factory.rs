//! Repeatable factories for injected Mission Control `IoClient` instances.

use super::error::BootError;
use forge_core::provider::Factory;

/// Repeatable `Factory` for an injected Mission Control `IoClient`.
#[derive(Clone, Debug)]
pub struct ClientFactory<C> {
    pub(super) client: C,
    pub(super) fail_on_create: bool,
}

impl<C: Clone> Factory<C> for ClientFactory<C> {
    type Error = BootError;

    fn create(&self) -> Result<C, Self::Error> {
        if self.fail_on_create {
            return Err(BootError::Construction(
                "mission control client construction failed".into(),
            ));
        }
        Ok(self.client.clone())
    }
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct Factories<C> {
    pub mission_control: ClientFactory<C>,
}
