//! Turn a pinned base-image declaration into a local OCI archive and K3s image.

mod lifecycle;

pub use lifecycle::{BuildInput, Report};
pub(crate) use lifecycle::{
    archive_path, build, containerfile, import, plan, sha256_digest, validate_image,
};

#[cfg(test)]
#[path = "base_image_lifecycle_test.rs"]
mod lifecycle_tests;
