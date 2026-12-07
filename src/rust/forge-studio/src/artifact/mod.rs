//! Build and serve bounded static previews from approved pinned
//! Git revisions (studio_artifact.py). Tar reading and stored-zip
//! writing/reading are hand-rolled (no tar/zip crates in the tree);
//! the writer only stores, so the reader handles stored entries.

mod archive;
mod build;
mod limits;
mod publish;
mod serve;
mod sign;
mod tar;
mod zip;

#[cfg(test)]
mod tests;

pub use archive::{archive_request, read_archive_with, read_archive_with_facade};
pub use build::{build, build_with_facade};
pub use limits::{
    content_type, path_ok, BUILD_SECONDS, CSP, LINK_SECONDS, MAX_ARCHIVE, MAX_ARTIFACT, MAX_ENTRIES,
};
pub use publish::{publish, read_artifact};
pub use serve::asset;
pub use sign::{sha256_hex, sign, valid_signature};
