//! Repository architecture guards, pre-compile Rust syntax/import/layer checkers,
//! deterministic YAML AST graph, 1-hop affected planner, layered dead-code analysis,
//! Cargo/UI asset tooling, bounded Cargo target cache reaping, headless UI QA orchestration,
//! and style helpers wired over `forge-core` `IoClient` ports and effect-free `PreparedGroup`
//! bootstrap registration.

pub mod affected_build;
pub mod assembly;
pub mod ast_graph;
pub mod audit_postgres;
pub mod boot;
pub mod boot_check;
pub mod cargo_tools;
pub mod check_core_layers;
pub mod check_credential_parity;
pub mod check_dependencies;
pub mod check_imports;
pub mod check_process_exec;
pub mod check_reachability;
pub mod check_test_summary;
pub mod conflict_scan;
pub mod contract_validators;
pub mod dead_code;
pub mod error;
pub mod merge_orchestrate;
pub mod pin_check;
pub mod pin_refresh;
pub mod ports;
pub mod pre_ci_gate;
pub mod process;
pub mod qa_driver;
pub mod release_procedure;
pub mod rust_syntax;
pub mod style_check;
pub mod takeover;
pub mod target_reaper;
pub mod ui_qa;
pub mod ui_tools;
pub mod workspaces;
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
pub use audit_postgres::{audit_postgres_connections, PostgresConnectionSite};
pub use cargo_tools::{
    feature_args, run_cargo_helper, split_shell_words, CargoHelperOptions, CargoHelperOutcome,
};
pub use check_core_layers::{check_core_layers, CoreLayerFinding};
pub use check_credential_parity::{
    check_credential_parity, CredentialParityFinding, CredentialParityReport, UnitParitySummary,
};
pub use check_dependencies::{
    check_dependencies, validate_packages, DependencyCheckReport, ALLOWED_EDGES,
};
pub use check_imports::{check_workspace_imports, ImportFinding};
pub use check_process_exec::{
    check_process_exec, ProcessExecReport, ProcessSiteEntry, LEGACY_DEBT, STREAMING_EXCEPTIONS,
    UNIVERSAL_ADAPTERS,
};
pub use check_reachability::{check_reachability, ReachabilityFinding, ReachabilityReport};
pub use check_test_summary::{check_test_summary_file, parse_and_check_test_summary, TestSummary};
pub use conflict_scan::{
    classify_conflicts, default_generated_rules, run_conflict_scan, ClassifiedConflict,
    ConflictAction, ConflictClass, ConflictContext, ConflictEvidence, ConflictFacts,
    ConflictScanInput, GeneratorRule, HumanEditEvidence, ScanVerdict,
};
pub use contract_validators::{
    parse_contract_document, validate_comprehension_against_contract,
    validate_comprehension_manifest_file, validate_comprehension_manifest_str,
    validate_comprehension_manifest_value, validate_requirement_contract_file,
    validate_requirement_contract_str, validate_requirement_contract_value, ContractKind,
    ContractValidationReport, DocumentFormat, FieldValidationError, COMPREHENSION_MANIFEST_FIELDS,
    REQUIREMENT_CONTRACT_FIELDS,
};
pub use dead_code::{
    analyze_rust_ast_layer, build_compiler_profiles, default_report_path, run_dead_code,
    CompilerProfile, DeadCodeOptions, DeadCodeOutcome, DEAD_CODE_CLIPPY_ARGS,
};
pub use error::RepoToolError;
pub use merge_orchestrate::{
    build_merge_plan, run_merge_orchestrate, CiReconciliationSignal, DecisionPayload,
    MergeOrchestrateInput, MergeOrchestrateReport, MergeOrchestrateStatus, MergePlan, MergeStep,
    StepExecution,
};
pub use pin_check::{
    evaluate_pin_context, run_pin_check, MainTipSource, PinCheckInput, PinCheckReport, PinContext,
    PinDrift, PinVerdict,
};
pub use pin_refresh::{
    run_pin_refresh, CandidateAudit, GateEvidence, GateSpec, PinRefreshActor,
    PinRefreshAuditRecord, PinRefreshInput, PinRefreshRefusal, PinRefreshReport, PinRefreshStatus,
};
pub use ports::{
    QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse, SystemRepoFs,
};
pub use pre_ci_gate::{
    area_for_path, evaluate_deploy_contract_checklist, evaluate_diff_size, parse_git_numstat,
    plan_focused_packages, resolve_under_repo, run_pre_ci_gate, ChecklistFinding,
    DeployChecklistInput, DeployChecklistReport, DiffFileStat, DiffReviewPlan, PreCiGateInput,
    PreCiGateReport, PreCiGateVerdict, ReviewSizeBudget, ReviewSlice,
    DEFAULT_REVIEW_MAX_CHANGED_LINES, DEFAULT_REVIEW_MAX_FILES, MAX_STARTUP_GRACE_SECONDS,
};
pub use process::SystemRepoProcess;
pub use qa_driver::SystemQaDriver;
pub use release_procedure::{
    build_release_plan, run_release_procedure, validate_delivery_checkpoint, DeliveryCheckpoint,
    ReleaseMode, ReleaseProcedureReport, ReleaseStepKind, ReleaseStepRecord,
};
pub use rust_syntax::{
    build_workspace_graph, parse_rust_source, ImplDecl, ImplMethodDecl, ItemDecl, ParsedFile,
    WorkspaceGraph, STD_ROOTS,
};
pub use style_check::{
    check_yaml_and_json_files, run_portal_style_check, run_rust_fmt, FmtOptions, PortalStyleReport,
};
pub use takeover::{
    evaluate_muse_wait_action, record_takeover_in_checkpoint, validate_and_build_takeover,
    MuseWaitAction, MuseWaitInput, TakeoverActorRole, TakeoverRecord, TakeoverRequest,
    TakeoverRoute, TakeoverTrigger, WorkflowStateAfter,
};
pub use target_reaper::{
    is_authentic_cargo_target_header, is_hashed_linked_test_binary, reap_cargo_targets,
    MemoryTargetReapFs, ReapActionRecord, ReapEntryKind, ReapEntryStat, ReapMode, ReapTier,
    SkippedTargetReason, SkippedTargetRecord, SystemTargetReapFs, TargetReapConfig,
    TargetReapFsRequest, TargetReapFsResponse, TargetReapReport, CACHEDIR_TAG_SIGNATURE,
    DEFAULT_ACTIVE_GRACE_SECS, DEFAULT_INCREMENTAL_TTL_SECS, DEFAULT_LOW_WATER_BYTES,
    DEFAULT_MAX_AGE_SECS, DEFAULT_MAX_TOTAL_BYTES, DEFAULT_TEST_BIN_TTL_SECS,
};
pub use ui_qa::{
    fingerprint_source, run_qa, save_qa_report, QaReport, QaRunOutcome, QaStageRecord,
    SourceFingerprint, QA_STAGES,
};
pub use ui_tools::{
    asset_inventory, build_release_assets, build_ui_assets, check_ui_assets, cook_game_assets,
    serve_ui,
};
pub use yaml_io::{dump_yaml, load_yaml_strict};
