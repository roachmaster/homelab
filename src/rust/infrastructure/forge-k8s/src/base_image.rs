//! Turn a pinned base-image declaration into a local OCI archive and K3s image.

mod lifecycle;

pub(crate) use lifecycle::{
    archive_path, build, containerfile, import, plan, sha256_digest, validate_image,
};
pub use lifecycle::{is_valid_forge_base_ref, BuildInput, Report};

#[cfg(test)]
#[path = "base_image_lifecycle_test.rs"]
mod lifecycle_tests;
