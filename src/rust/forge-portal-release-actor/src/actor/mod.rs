//! The release state machine (PortalReleaseActor + ActorFactory in
//! portal_release_actor.py). State, plans and jobs are JSON values,
//! exactly as the durable state.json holds them.

mod main_proof;
mod ops;
mod stages;
mod types;

pub use types::{
    is_canonical_uuid, ActorFactory, PortalReleaseActor, PublicDirFn, ReadFn, WriteFn,
};
pub(super) use types::{get_str, map_of, ReceiptEvidence};

#[cfg(test)]
#[path = "../actor_test.rs"]
mod tests;
