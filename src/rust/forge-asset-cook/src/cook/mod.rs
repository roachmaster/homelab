//! Game asset cooker (`cook.py`) and Scout character showcase exporter (`build_assets.py`).

use crate::error::CookError;
use crate::ports::{AssetFsRequest, AssetFsResponse};
use crate::recipe::Frame;
use forge_core::io_client::IoClient;
use std::path::{Path, PathBuf};

pub const ATLAS_ID: &str = "scout-atlas";
pub const IMAGE_ID: &str = "scout-atlas-image";
pub const ATLAS_PATH: &str = "atlas/manifest.json";
pub const IMAGE_PATH: &str = "atlas/sheet.png";
pub const ATLAS_SCALE: u32 = 4;
pub(super) const SHOWCASE_VIEWS: [&str; 4] = ["idle", "front", "back", "ladder"];
pub(super) const SHOWCASE_BG: &str = "#121721";
pub(super) const COOKER_FORMAT_VERSION: &str = "forge-asset-cook-v1";

/// Options for one `cook_assets` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookOptions {
    pub out_dir: PathBuf,
    pub levels_dir: PathBuf,
    pub recipe_path: PathBuf,
    pub skin_path: PathBuf,
    pub archive_dir: Option<PathBuf>,
    pub clean: bool,
}

/// Summary of a completed `cook_assets` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookReport {
    pub entry_count: usize,
    pub generation_id: String,
    pub reused_atlas: bool,
}

/// Options for `build_character_showcase` (replaces `build_assets.py`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterShowcaseOptions {
    pub repo_root: PathBuf,
    pub examples_dir: PathBuf,
    pub output_dir: PathBuf,
}

/// Summary of a completed `build_character_showcase` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterShowcaseReport {
    pub clip_count: usize,
    pub frame_count: usize,
}

/// Compute cumulative centisecond GIF delays matching `build_assets.py:gif_delays`.
pub fn gif_delays(frames: &[Frame]) -> Result<Vec<i32>, CookError> {
    let mut elapsed: i32 = 0;
    let mut previous: i32 = 0;
    let mut delays = Vec::with_capacity(frames.len());
    for frame in frames {
        elapsed += frame.duration_ms;
        let rounded = (elapsed + 5) / 10;
        let delay = rounded - previous;
        if delay < 1 {
            return Err(CookError::Recipe(
                "GIF frame delay must be at least 1 centisecond".into(),
            ));
        }
        delays.push(delay);
        previous = rounded;
    }
    Ok(delays)
}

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

mod atlas;
mod showcase;

pub use atlas::cook_assets;
pub use showcase::build_character_showcase;
