//! Native filesystem and subprocess `IoClient` strategies for `forge-asset-cook`.

pub mod fs;
pub mod process;

pub use fs::SystemAssetFs;
pub use process::{execute_with, to_universal_request, FacadeRasterProcess, SystemRasterProcess};
