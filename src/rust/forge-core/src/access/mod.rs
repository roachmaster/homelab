//! Verify evidence at ingress and admit only explicitly permitted routes.

mod boundary;
mod error;
mod policy;
#[cfg(test)]
mod tests;

pub use boundary::{AuthenticatedBoundary, Context, IdentityFacts, Verifier};
pub use error::{AuthenticationError, GrantError};
pub use policy::{Grant, RoutePolicy};
