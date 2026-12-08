//! Workspace dependency DAG, external allowlist, feature isolation, negative fixture,
//! and consumer-profile guard (port of `check_dependencies.py`).

mod check;
mod fixtures;
mod policy;
mod validate;

pub(crate) use check::check_packages;
pub use check::{check_dependencies, DependencyCheckReport};
pub use policy::ALLOWED_EDGES;
pub use validate::validate_packages;

#[cfg(test)]
mod tests;
