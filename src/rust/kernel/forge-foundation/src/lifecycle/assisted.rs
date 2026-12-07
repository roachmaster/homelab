use crate::FoundationError;
use std::{fmt, sync::Arc};

/// Creates a variant of an invariant type from arguments known only at get time.
pub trait AssistedFactory<A, T: ?Sized> {
    type Error: fmt::Display;
    fn create_with(&self, args: A) -> Result<Arc<T>, Self::Error>;
}

/// Assisted injection: the caller supplies the runtime arguments at get time and
/// receives a fresh variant of the same port. Everything else the variant needs
/// stays inside the factory.
pub struct AssistedProvider<A, T: ?Sized, F> {
    factory: F,
    _shape: std::marker::PhantomData<fn(A) -> Arc<T>>,
}

impl<A, T: ?Sized, F: AssistedFactory<A, T>> AssistedProvider<A, T, F> {
    pub fn new(factory: F) -> Self {
        Self {
            factory,
            _shape: std::marker::PhantomData,
        }
    }

    pub fn get(&self, args: A) -> Result<Arc<T>, FoundationError> {
        self.factory
            .create_with(args)
            .map_err(FoundationError::create)
    }
}
