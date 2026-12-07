//! Typed `AssetFsRequest` `IoClient` helper wrappers used by the cook pipelines.

use crate::error::CookError;
use crate::ports::{AssetFsRequest, AssetFsResponse};
use forge_core::io_client::IoClient;
use std::path::{Path, PathBuf};

pub(super) fn read_bytes<F>(fs: &F, path: &Path) -> Result<Vec<u8>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ReadBytes(path.to_path_buf()))? {
        AssetFsResponse::Bytes(b) => Ok(b),
        _ => Err(CookError::Io("unexpected ReadBytes response".into())),
    }
}

pub(super) fn list_dir<F>(fs: &F, path: &Path) -> Result<Vec<String>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ListDir(path.to_path_buf()))? {
        AssetFsResponse::Entries(e) => Ok(e),
        _ => Err(CookError::Io("unexpected ListDir response".into())),
    }
}

pub(super) fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::IsDir(path.to_path_buf()))? {
        AssetFsResponse::Bool(v) => Ok(v),
        _ => Err(CookError::Io("unexpected IsDir response".into())),
    }
}

pub(super) fn is_symlink<F>(fs: &F, path: &Path) -> Result<bool, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::IsSymlink(path.to_path_buf()))? {
        AssetFsResponse::Bool(v) => Ok(v),
        _ => Err(CookError::Io("unexpected IsSymlink response".into())),
    }
}

pub(super) fn exists<F>(fs: &F, path: &Path) -> Result<bool, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::Exists(path.to_path_buf()))? {
        AssetFsResponse::Bool(v) => Ok(v),
        _ => Err(CookError::Io("unexpected Exists response".into())),
    }
}

pub(super) fn resolve_exe<F>(fs: &F, name: &str) -> Result<Option<PathBuf>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ResolveExecutable(name.to_string()))? {
        AssetFsResponse::OptionalPath(p) => Ok(p),
        _ => Err(CookError::Io(
            "unexpected ResolveExecutable response".into(),
        )),
    }
}

pub(super) fn create_temp_dir<F>(fs: &F, parent: &Path, prefix: &str) -> Result<PathBuf, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::CreateTempDir {
        parent: parent.to_path_buf(),
        prefix: prefix.to_string(),
    })? {
        AssetFsResponse::Path(p) => Ok(p),
        _ => Err(CookError::Io("unexpected CreateTempDir response".into())),
    }
}
