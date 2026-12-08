//! Bounded no-follow file access and durable protected writes.
//!
//! Inputs are captured before an untrusted UID starts; outputs are read only
//! after UID quiescence. [`protected`] owns canonical JSON, digests, no-follow
//! reads, and exclusive publication.

mod protected;

#[cfg(test)]
mod tests;

pub(crate) use protected::{
    atomic_bytes, atomic_json, canonical, digest, directory, identity, new_file,
    no_symlink_components, publish_immutable, read_owned, sync_dir, write_new,
};
