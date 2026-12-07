//! Construction and lease-based acquisition contracts.

use std::ops::Deref;

/// Repeatable typed creation. Dependencies/configuration are explicit captures or
/// constructor fields, not discovered through a service locator.
pub trait Factory<T> {
    type Error;
    fn create(&self) -> Result<T, Self::Error>;
}

impl<T, E, F: Fn() -> Result<T, E>> Factory<T> for F {
    type Error = E;
    fn create(&self) -> Result<T, E> {
        self()
    }
}

/// Acquisition policy with a borrow-aware lease. This GAT trait is not dyn-
/// compatible. A lease promises shared dereferencing, not universal mutability.
/// Ordinary Drop is synchronous; no awaited rollback/reset is implied.
pub trait InstanceProvider<T: ?Sized> {
    type Error;
    type Lease<'a>: Deref<Target = T>
    where
        Self: 'a,
        T: 'a;
    fn acquire<'a>(&'a self) -> Result<Self::Lease<'a>, Self::Error>
    where
        T: 'a;
}
