//! `forge-ide` `NativeFiles` capability adapter for `forge_web_host::assets::AssetReader`.

use forge_core::io_client::IoClient;
use forge_ide::filesystem::{FsError, FsRequest, FsResponse, NativeFiles};
use forge_web_host::assets::{AssetError, AssetReader};
use std::{io, path::Path};

/// Adapter plugging `forge_ide::filesystem::NativeFiles` into the generic
/// `forge_web_host::assets` loader while preserving `cap-std` no-follow
/// directory-capability enforcement.
pub(super) struct NativeAssetReader(NativeFiles);

impl NativeAssetReader {
    pub(super) fn open(root: &Path, root_error: &'static str) -> Result<Self, AssetError> {
        NativeFiles::open(root)
            .map(Self)
            .map_err(|_| AssetError::Configuration(root_error))
    }
}

impl AssetReader for NativeAssetReader {
    fn read_file(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, AssetError> {
        match self.0.execute(FsRequest::Read {
            path: path.into(),
            max_bytes,
        }) {
            Ok(FsResponse::Read(bytes)) => Ok(Some(bytes)),
            Ok(FsResponse::Listed(_)) => Err(AssetError::Assembly),
            Err(FsError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(AssetError::Configuration("asset regular file")),
        }
    }
}
