//! Driven `IoClient` contracts, typed error surface, and native strategies for `forge-asset-pipeline`.

pub mod error;
pub mod ports;
pub mod strategies;
#[cfg(test)]
mod tests;

pub use error::CookError;
pub use ports::{
    AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse, SystemAssetFs,
};
pub use strategies::process;
pub use strategies::process::{FacadeRasterProcess, SystemRasterProcess};
