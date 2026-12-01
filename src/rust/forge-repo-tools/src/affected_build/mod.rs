//! Strictly 1-hop direct-dependent selective build/check/test planner and executor
//! (port of `affected_build.py` + `pr-fast-gate` plan verification).

mod detect;
mod execute;
mod schema;
mod select;

pub use detect::{detect_ast_baseline_changed_files, detect_git_changes};
pub use execute::{check_affected_plan_deferral, run_affected, AffectedRunOutcome};
pub use schema::validate_graph_schema;
pub use select::{map_files_to_modules, select_one_hop_affected};

use serde_json::Value;
use std::path::{Path, PathBuf};

pub const GLOBAL_INVALIDATION_FILES: &[&str] = &[
    "Makefile",
    "rust-toolchain.toml",
    "src/rust/Cargo.toml",
    "src/rust/Cargo.lock",
    "src/rust/rustfmt.toml",
];

/// Default output location for `affected-plan.yaml` (honors `CARGO_TARGET_DIR`).
pub fn default_plan_output_path(repo_root: &Path) -> PathBuf {
    let target_dir = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root.join("src/rust/target"));
    target_dir.join("ast").join("affected-plan.yaml")
}

/// Configuration for `select_one_hop_affected` and `run_affected`.
#[derive(Clone, Debug)]
pub struct AffectedOptions {
    pub mode: String,
    pub scope: String,
    pub base_ref: String,
    pub include_dev: bool,
    pub dry_run: bool,
    pub allow_global: bool,
    pub refresh_ast: bool,
    pub ast_out: Option<PathBuf>,
    pub ast_baseline: Option<PathBuf>,
    pub plan_out: Option<PathBuf>,
    pub explicit_files: Vec<String>,
}

impl Default for AffectedOptions {
    fn default() -> Self {
        Self {
            mode: "build".into(),
            scope: "all".into(),
            base_ref: "HEAD".into(),
            include_dev: false,
            dry_run: false,
            allow_global: false,
            refresh_ast: true,
            ast_out: None,
            ast_baseline: None,
            plan_out: None,
            explicit_files: Vec::new(),
        }
    }
}

pub(super) fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}
