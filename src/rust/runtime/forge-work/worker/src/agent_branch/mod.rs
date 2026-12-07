//! Per-agent persistent branch policy and the exclusive ownership
//! provider (the half of work_agent_branch.py that S2 did not port:
//! S2's config_profile carries the branch-name/slug validators and
//! branch.rs the row types).
//!
//! Each admitted agent profile gets one deterministic non-main
//! persistent branch and one matching Jenkins cache scope.
//! Exclusive active-workflow ownership is enforced through the
//! provider's store port (the agent_branch_* scoped store methods).
//! No global registries and no I/O happen before startup freeze.

mod errors;
mod policy;
mod ports;
mod provider;

pub use errors::{BranchError, BranchOwnershipConflictError};
pub use policy::{
    branch_scope_for_branch, canonical_branch_slug, validate_branch_policy,
    validate_profile_branch, AgentBranchPolicy, BranchReservation,
};
pub use policy::{
    AGENT_BRANCH_INSTRUCTIONS, EPHEMERAL_BRANCH_POLICY, PERSISTENT_BRANCH_POLICY,
    VALID_BRANCH_POLICIES, VALID_CACHE_STATUSES, VALID_RELEASE_REASONS, VALID_RESERVATION_BLOCKERS,
    VALID_RESERVATION_STATUSES, VALID_SCOPE_KINDS, VALID_SYNC_STATUSES,
};
pub use ports::{BranchProviderPort, PullRequestsPort};
pub use provider::AgentBranchProvider;

#[cfg(test)]
#[path = "../agent_branch_test.rs"]
mod tests;
