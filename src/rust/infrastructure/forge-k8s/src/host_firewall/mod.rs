//! Declared host-firewall reconciler for the Mission Control `nftables` table.
//!
//! The policy YAML is the only source of addresses, ports, and table identity.
//! Process execution goes through [`ProcessOps`]. A candidate that would cut off
//! declared management access fails closed as [`HostFirewallError::SelfLockout`]
//! before any ruleset is written.

mod model;
mod nft;
mod reconcile;

pub use model::{load_policy, ChainModel, Match, Policy, Preserve, RuleModel, TableModel, Verdict};
pub use nft::observed_ruleset_json;
pub use reconcile::{reconcile, Outcome, ReconcileReport};

use std::fmt;

/// Failures from policy loading, lockout refusal, or nftables execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostFirewallError {
    /// The candidate table would cut off a named management path.
    SelfLockout {
        access: String,
    },
    Policy(String),
    Nft {
        action: String,
        detail: String,
    },
    Process(String),
}

impl fmt::Display for HostFirewallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SelfLockout { access } => write!(
                f,
                "self-lockout: refused to apply a ruleset that would cut off management access `{access}`"
            ),
            Self::Policy(msg) => write!(f, "host firewall policy error: {msg}"),
            Self::Nft { action, detail } => {
                write!(f, "host firewall nftables {action} failed: {detail}")
            }
            Self::Process(msg) => write!(f, "host firewall process error: {msg}"),
        }
    }
}

impl std::error::Error for HostFirewallError {}

#[cfg(test)]
mod tests;
