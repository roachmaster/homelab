//! Repository architecture guards, pre-compile Rust syntax/import/layer checkers,
//! deterministic YAML utilities, and style helpers wired over `forge-core`
//! `IoClient` ports and effect-free `PreparedGroup` bootstrap registration.

pub mod assembly;
pub mod check_core_layers;
pub mod check_dependencies;
pub mod check_imports;
pub mod check_process_exec;
pub mod error;
pub mod ports;
pub mod process;
pub mod rust_syntax;
pub mod style_check;
pub mod yaml_io;

pub use assembly::{
    register_repo_tools, register_repo_tools_with, GenericRepoToolsFactories, RepoToolsConfig,
    RepoToolsFactories, RepoToolsFactory, RepoToolsService, REPO_TOOLS_BINDING, REPO_TOOLS_GROUP,
};
pub use check_core_layers::{check_core_layers, CoreLayerFinding};
pub use check_dependencies::{
    check_dependencies, validate_packages, DependencyCheckReport, ALLOWED_EDGES,
};
pub use check_imports::{check_workspace_imports, ImportFinding};
pub use check_process_exec::{
    check_process_exec, production_slice, ProcessExecReport, ALLOWED_PROCESS_SITES,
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
