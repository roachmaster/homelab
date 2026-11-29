//! Repository architecture guards, pre-compile Rust syntax/import/layer checkers,
//! deterministic YAML AST graph, 1-hop affected planner, layered dead-code analysis,
//! and style helpers wired over `forge-core` `IoClient` ports and effect-free
//! `PreparedGroup` bootstrap registration.

pub mod affected_build;
pub mod assembly;
pub mod ast_graph;
pub mod check_core_layers;
pub mod check_dependencies;
pub mod check_imports;
pub mod check_process_exec;
pub mod dead_code;
pub mod error;
pub mod ports;
pub mod process;
pub mod rust_syntax;
pub mod style_check;
pub mod yaml_io;

pub use affected_build::{
    check_affected_plan_deferral, default_plan_output_path, detect_ast_baseline_changed_files,
    detect_git_changes, map_files_to_modules, run_affected, select_one_hop_affected,
    validate_graph_schema, AffectedOptions, AffectedRunOutcome, GLOBAL_INVALIDATION_FILES,
};
pub use assembly::{
    register_repo_tools, register_repo_tools_with, GenericRepoToolsFactories, RepoToolsConfig,
    RepoToolsFactories, RepoToolsFactory, RepoToolsService, REPO_TOOLS_BINDING, REPO_TOOLS_GROUP,
};
pub use ast_graph::{
    build_ast_graph, collect_global_file_digests, default_ast_output_path, write_ast_graph,
    DESIGN_DOC_FILES, GLOBAL_TRACKED_FILES, PORTAL_RUST_CRATES, UI_ASSET_FILES,
};
pub use check_core_layers::{check_core_layers, CoreLayerFinding};
pub use check_dependencies::{
    check_dependencies, validate_packages, DependencyCheckReport, ALLOWED_EDGES,
};
pub use check_imports::{check_workspace_imports, ImportFinding};
pub use check_process_exec::{
    check_process_exec, production_slice, ProcessExecReport, ALLOWED_PROCESS_SITES,
};
pub use dead_code::{
    analyze_rust_ast_layer, build_compiler_profiles, default_report_path, run_dead_code,
    CompilerProfile, DeadCodeOptions, DeadCodeOutcome, DEAD_CODE_CLIPPY_ARGS,
};
pub use error::RepoToolError;
pub use ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse, SystemRepoFs};
pub use process::SystemRepoProcess;
pub use rust_syntax::{
    build_workspace_graph, parse_rust_source, ParsedFile, WorkspaceGraph, STD_ROOTS,
};
pub use style_check::{
    check_yaml_and_json_files, run_portal_style_check, run_rust_fmt, FmtOptions, PortalStyleReport,
};
pub use yaml_io::{dump_yaml, load_yaml_strict};
