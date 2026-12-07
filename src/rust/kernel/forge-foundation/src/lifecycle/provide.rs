use crate::FoundationError;
use std::sync::Arc;

/// Object-safe acquisition of a shared instance of port `T`.
///
/// This is the shape a dependent holds: it asks for its collaborator when it
/// needs it and never learns whether the provider shares, defers or recreates.
/// Every provider here also implements `forge_core`'s `InstanceProvider` with an
/// `Arc<T>` lease, so generic `forge-core` code can use them too.
pub trait Provide<T: ?Sized>: Send + Sync {
    fn provide(&self) -> Result<Arc<T>, FoundationError>;
}

/// A shared handle to any provider of port `T`.
pub type ProviderRef<T> = Arc<dyn Provide<T>>;
