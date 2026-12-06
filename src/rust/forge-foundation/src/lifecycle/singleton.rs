use super::provide::Provide;
use crate::FoundationError;
use forge_core::provider::{Factory, InstanceProvider};
use std::{fmt, sync::Arc};

/// One instance, created eagerly when the provider is built and shared by every
/// acquisition. Scoped to this provider, not to the process.
pub struct SingletonProvider<T: ?Sized> {
    value: Arc<T>,
}

impl<T: ?Sized> SingletonProvider<T> {
    /// Run the factory once, now, and keep the instance.
    pub fn from_factory<F: Factory<Arc<T>>>(factory: &F) -> Result<Self, FoundationError>
    where
        F::Error: fmt::Display,
    {
        let value = factory.create().map_err(FoundationError::create)?;
        Ok(Self { value })
    }
}

impl<T: ?Sized + Send + Sync> Provide<T> for SingletonProvider<T> {
    fn provide(&self) -> Result<Arc<T>, FoundationError> {
        Ok(Arc::clone(&self.value))
    }
}

impl<T: ?Sized> InstanceProvider<T> for SingletonProvider<T>
where
    Self: Provide<T>,
{
    type Error = FoundationError;
    type Lease<'a>
        = Arc<T>
    where
        Self: 'a,
        T: 'a;
    fn acquire<'a>(&'a self) -> Result<Arc<T>, FoundationError>
    where
        T: 'a,
    {
        self.provide()
    }
}
