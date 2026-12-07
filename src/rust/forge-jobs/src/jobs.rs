//! Job domain types and the typed-command bridge for `forge-jobs`.

mod bridge;
mod types;

pub use bridge::{authenticated_bridge, bridge};
pub(crate) use types::check_token;
pub use types::{
    Claim, Command, JobError, JobId, JobStore, Kind, Owner, Receipt, Reply, State, Status, Work,
};
