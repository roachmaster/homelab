//! Immutable verifier bundle qualification, offline Cargo registry sealing,
//! and pipeline configuration helpers owned by `forge-ci`.

mod fs;
mod package;
mod pipeline;
mod registry;

pub use fs::{directory, install_file, read_owned, run_bounded, sha256_hex};
pub use package::{trusted_directory, Bundle};
pub use pipeline::{
    configure_pipeline, pipeline_config, EXACT_CONFIG, NATIVE_CONFIG, NATIVE_RESULTS,
};
pub use registry::Selection;
