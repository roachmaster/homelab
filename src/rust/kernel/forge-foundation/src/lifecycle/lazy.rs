use super::instance::instance_provider;
use super::provide::Provide;
use crate::FoundationError;
use forge_core::provider::{Factory, InstanceProvider};
use std::{
    fmt,
    sync::{Arc, OnceLock},
};

/// A simple lazy singleton: the provider holds the factory and a
/// `OnceLock<Arc<T>>`, and builds the instance on the first acquire.
///
/// A failed creation is not cached; the next acquire tries again. If two threads
/// race on the very first acquire, both may run the factory, and only the first
/// stored instance is ever handed out.
pub struct LazySingletonProvider<T: ?Sized, F> {
    factory: F,
    cell: OnceLock<Arc<T>>,
}

impl<T: ?Sized, F> LazySingletonProvider<T, F> {
    pub fn new(factory: F) -> Self {
        Self {
            factory,
            cell: OnceLock::new(),
        }
    }

    /// Whether the first acquire has already built the instance.
    pub fn is_initialized(&self) -> bool {
        self.cell.get().is_some()
    }
}

impl<T, F> Provide<T> for LazySingletonProvider<T, F>
where
    T: ?Sized + Send + Sync,
    F: Factory<Arc<T>> + Send + Sync,
    F::Error: fmt::Display,
{
    fn provide(&self) -> Result<Arc<T>, FoundationError> {
        if let Some(value) = self.cell.get() {
            return Ok(Arc::clone(value));
        }
        let created = self.factory.create().map_err(FoundationError::create)?;
        Ok(Arc::clone(self.cell.get_or_init(|| created)))
    }
}

instance_provider!(LazySingletonProvider<F>);
