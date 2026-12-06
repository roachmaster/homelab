use super::instance::instance_provider;
use super::provide::Provide;
use crate::FoundationError;
use forge_core::provider::{Factory, InstanceProvider};
use std::{fmt, sync::Arc};

/// A new instance on every acquire. Collaborators captured by the factory may
/// still be shared.
pub struct TransientProvider<T: ?Sized, F> {
    factory: F,
    _port: std::marker::PhantomData<fn() -> Arc<T>>,
}

impl<T: ?Sized, F> TransientProvider<T, F> {
    pub fn new(factory: F) -> Self {
        Self {
            factory,
            _port: std::marker::PhantomData,
        }
    }
}

impl<T, F> Provide<T> for TransientProvider<T, F>
where
    T: ?Sized + Send + Sync,
    F: Factory<Arc<T>> + Send + Sync,
    F::Error: fmt::Display,
{
    fn provide(&self) -> Result<Arc<T>, FoundationError> {
        self.factory.create().map_err(FoundationError::create)
    }
}

instance_provider!(TransientProvider<F>);
