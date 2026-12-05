//! Worker context, reviewed evidence, and protected proof strategies.

pub mod candidate_source;
pub mod context_providers;
pub mod external_context;
pub mod model_route_proofs;
pub mod peer_validator;

#[cfg(test)]
#[path = "tests/context_proofs_offline.rs"]
mod context_proofs_offline;
