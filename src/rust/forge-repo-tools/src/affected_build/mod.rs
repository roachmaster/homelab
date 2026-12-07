//! Selective build/check/test planner and executor
//! (port of `affected_build.py` + `pr-fast-gate` plan verification).

mod detect;
mod execute;
mod options;
mod schema;
mod select;

pub use detect::{detect_ast_baseline_changed_files, detect_git_changes};
pub use execute::{check_affected_plan_deferral, run_affected, AffectedRunOutcome};
pub use options::{default_plan_output_path, AffectedOptions, GLOBAL_INVALIDATION_FILES};
pub use schema::validate_graph_schema;
pub use select::{map_files_to_modules, select_main_affected, select_one_hop_affected};
