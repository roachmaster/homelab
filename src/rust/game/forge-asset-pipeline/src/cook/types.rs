//! Paths for a cook and the resulting published generation.
use std::path::PathBuf;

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
