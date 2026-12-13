//! Effect-free `forge-core` bootstrap registrar, typed configuration, and factory
//! assembly for `forge-repo-tools`.

use crate::affected_build::{
    check_affected_plan_deferral, run_affected, AffectedOptions, AffectedRunOutcome,
};
use crate::ast_graph::write_ast_graph;
use crate::audit_postgres::{audit_postgres_connections, PostgresConnectionSite};
use crate::boot_check::{check_boot, BootReceipt};
use crate::cargo_tools::{run_cargo_helper, CargoHelperOptions, CargoHelperOutcome};
use crate::check_core_layers::{check_core_layers, CoreLayerFinding};
use crate::check_credential_parity::{check_credential_parity, CredentialParityReport};
use crate::check_dependencies::{check_dependencies, DependencyCheckReport};
use crate::check_imports::{check_workspace_imports, ImportFinding};
use crate::check_process_exec::{check_process_exec, ProcessExecReport};
use crate::check_reachability::{check_reachability, ReachabilityReport};
use crate::check_test_summary::{check_test_summary_file, TestSummary};
use crate::conflict_scan::{run_conflict_scan, ConflictContext, ConflictScanInput};
use crate::contract_validators::{
    validate_comprehension_manifest_file, validate_requirement_contract_file,
    ContractValidationReport,
};
use crate::dead_code::{run_dead_code, DeadCodeOptions, DeadCodeOutcome};
use crate::error::RepoToolError;
use crate::merge_orchestrate::{
    run_merge_orchestrate, MergeOrchestrateInput, MergeOrchestrateReport,
};
use crate::pin_check::{run_pin_check, PinCheckInput, PinCheckReport};
use crate::pin_refresh::{run_pin_refresh, PinRefreshInput, PinRefreshReport};
use crate::ports::{
    QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse, SystemRepoFs,
};
use crate::pre_ci_gate::{run_pre_ci_gate, PreCiGateInput, PreCiGateReport};
use crate::process::SystemRepoProcess;
use crate::release_procedure::{run_release_procedure, ReleaseMode, ReleaseProcedureReport};
use crate::rust_syntax::{build_workspace_graph, WorkspaceGraph};
use crate::style_check::{run_portal_style_check, run_rust_fmt, FmtOptions, PortalStyleReport};
use crate::takeover::{record_takeover_in_checkpoint, TakeoverRecord, TakeoverRequest};
use crate::target_reaper::{
    reap_cargo_targets, SystemTargetReapFs, TargetReapConfig, TargetReapFsRequest,
    TargetReapFsResponse, TargetReapReport,
};
use crate::ui_qa::{run_qa, QaRunOutcome};
use crate::ui_tools::{
    build_release_assets, build_ui_assets, check_ui_assets, cook_game_assets, serve_ui_with_fs,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, Singleton, Transient};
use std::path::{Path, PathBuf};

pub const REPO_TOOLS_GROUP: &str = "forge.repo_tools.runtime";
pub const REPO_TOOLS_BINDING: &str = "forge.repo_tools.runtime.factory";

/// Typed configuration selecting the repository and Rust workspace roots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoToolsConfig {
    pub repo_root: PathBuf,
    pub rust_root: PathBuf,
}

impl RepoToolsConfig {
    pub fn for_repo_root(repo_root: impl Into<PathBuf>) -> Self {
        let repo_root = repo_root.into();
        let rust_root = repo_root.join("src/rust");
        Self {
            repo_root,
            rust_root,
        }
    }

    pub fn for_rust_root(rust_root: impl Into<PathBuf>) -> Self {
        let rust_root = rust_root.into();
        let repo_root = rust_root
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| rust_root.clone());
        Self {
            repo_root,
            rust_root,
        }
    }

    pub fn validate(&self) -> Result<(), RepoToolError> {
        if self.repo_root.as_os_str().is_empty() || self.rust_root.as_os_str().is_empty() {
            return Err(RepoToolError::Config(
                "repo_root and rust_root must be non-empty".into(),
            ));
        }
        Ok(())
    }
}

/// Service facade wiring pure repo-guard logic over injected filesystem and subprocess `IoClient` ports.
#[derive(Clone, Debug)]
pub struct RepoToolsService<F, P> {
    repo_root: PathBuf,
    rust_root: PathBuf,
    fs: F,
    proc: P,
}

impl<F, P> RepoToolsService<F, P>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    pub fn new(repo_root: PathBuf, rust_root: PathBuf, fs: F, proc: P) -> Self {
        Self {
            repo_root,
            rust_root,
            fs,
            proc,
        }
    }

    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    pub fn rust_root(&self) -> &Path {
        &self.rust_root
    }

    pub fn workspace_manifests(
        &self,
        root: &Path,
        package: Option<&str>,
    ) -> Result<Vec<PathBuf>, RepoToolError> {
        let paths = crate::workspaces::manifests(&self.fs, root)?;
        match package {
            None => Ok(paths),
            Some(name) => Ok(vec![crate::workspaces::Inventory::load(
                &self.proc, root, paths,
            )?
            .owner(name)?
            .to_owned()]),
        }
    }

    /// Select an indexed shipping set, optionally checking a package belongs to it.
    pub fn workspace_set(
        &self,
        root: &Path,
        set: &str,
        package: Option<&str>,
    ) -> Result<PathBuf, RepoToolError> {
        let paths = self.workspace_manifests(root, None)?;
        let manifest = paths
            .iter()
            .find(|path| {
                path.parent()
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str())
                    == Some(set)
                    && path.parent() != Some(root)
            })
            .ok_or_else(|| RepoToolError::Config(format!("unknown shipping workspace {set:?}")))?;
        if let Some(name) = package.filter(|name| !name.is_empty()) {
            let inventory = crate::workspaces::Inventory::load(&self.proc, root, paths.clone())?;
            if inventory.owner(name)? != manifest {
                return Err(RepoToolError::Config(format!(
                    "package {name} does not belong to workspace {set}"
                )));
            }
        }
        Ok(manifest.clone())
    }

    pub fn check_cargo_locks(&self, root: &Path) -> Result<usize, RepoToolError> {
        crate::workspaces::locks::audit(&self.fs, root)
    }

    pub fn workspace_features(
        &self,
        root: &Path,
        features: &str,
    ) -> Result<Vec<(PathBuf, String)>, RepoToolError> {
        let paths = crate::workspaces::manifests(&self.fs, root)?;
        let inventory = crate::workspaces::Inventory::load(&self.proc, root, paths)?;
        let rows = inventory.feature_rows(features)?;
        crate::workspaces::validate_rows(&self.proc, &rows)?;
        Ok(rows)
    }

    pub fn check_workspaces(&self, root: &Path) -> Result<usize, RepoToolError> {
        let paths = crate::workspaces::manifests(&self.fs, root)?;
        Ok(crate::workspaces::Inventory::load(&self.proc, root, paths)?
            .members
            .len())
    }

    pub fn build_rust_ast(&self, root: Option<&Path>) -> Result<WorkspaceGraph, RepoToolError> {
        build_workspace_graph(&self.fs, root.unwrap_or(&self.rust_root))
    }

    pub fn check_imports(&self, root: Option<&Path>) -> Result<Vec<ImportFinding>, RepoToolError> {
        check_workspace_imports(&self.fs, root.unwrap_or(&self.rust_root))
    }

    pub fn check_core_layers(
        &self,
        root: Option<&Path>,
    ) -> Result<Vec<CoreLayerFinding>, RepoToolError> {
        check_core_layers(&self.fs, root.unwrap_or(&self.rust_root))
    }

    pub fn check_dependencies(
        &self,
        root: Option<&Path>,
    ) -> Result<DependencyCheckReport, RepoToolError> {
        let target = root.unwrap_or(&self.rust_root);
        if let Some(inventory) = crate::workspaces::peers(&self.fs, &self.proc, target)? {
            let packages = inventory
                .members
                .into_iter()
                .map(|(name, member)| {
                    let mut package = member.package;
                    package["workspace_manifest"] = serde_json::json!(member.owner);
                    (name, package)
                })
                .collect();
            return crate::check_dependencies::check_packages(&self.proc, target, packages);
        }
        match self
            .fs
            .execute(RepoFsRequest::IsFile(target.join("Cargo.toml")))?
        {
            RepoFsResponse::Bool(true) => {}
            RepoFsResponse::Bool(false) => {
                return Err(RepoToolError::Violation(format!(
                    "vacuous scan: missing Cargo.toml under {}",
                    target.display()
                )));
            }
            _ => return Err(RepoToolError::Io("unexpected IsFile response".into())),
        }
        check_dependencies(&self.proc, target)
    }

    pub fn check_process_exec(
        &self,
        root: Option<&Path>,
    ) -> Result<ProcessExecReport, RepoToolError> {
        check_process_exec(&self.fs, root.unwrap_or(&self.rust_root))
    }

    pub fn check_reachability(
        &self,
        root: Option<&Path>,
    ) -> Result<ReachabilityReport, RepoToolError> {
        check_reachability(&self.fs, root.unwrap_or(&self.repo_root))
    }

    pub fn check_credential_parity(
        &self,
        root: Option<&Path>,
    ) -> Result<CredentialParityReport, RepoToolError> {
        check_credential_parity(&self.fs, root.unwrap_or(&self.repo_root))
    }

    pub fn validate_requirement_contract(
        &self,
        path: &Path,
    ) -> Result<ContractValidationReport, RepoToolError> {
        validate_requirement_contract_file(&self.fs, path)
    }

    pub fn validate_comprehension_manifest(
        &self,
        manifest_path: &Path,
        contract_path: Option<&Path>,
    ) -> Result<ContractValidationReport, RepoToolError> {
        validate_comprehension_manifest_file(&self.fs, manifest_path, contract_path)
    }

    pub fn audit_postgres_connections(
        &self,
        root: Option<&Path>,
    ) -> Result<Vec<PostgresConnectionSite>, RepoToolError> {
        audit_postgres_connections(&self.fs, root.unwrap_or(&self.rust_root))
    }

    pub fn check_test_summary_file(
        &self,
        path: &Path,
        min_passed: usize,
        max_ignored: usize,
    ) -> Result<TestSummary, RepoToolError> {
        check_test_summary_file(&self.fs, path, min_passed, max_ignored)
    }

    pub fn run_pre_ci_gate(
        &self,
        input: &PreCiGateInput,
    ) -> Result<PreCiGateReport, RepoToolError> {
        run_pre_ci_gate(&self.fs, &self.proc, &self.repo_root, None, input)
    }

    pub fn run_release_procedure(
        &self,
        checkpoint_path: &Path,
        record_out: Option<&Path>,
        mode: ReleaseMode,
    ) -> Result<ReleaseProcedureReport, RepoToolError> {
        run_release_procedure(
            &self.fs,
            &self.proc,
            &self.repo_root,
            checkpoint_path,
            record_out,
            mode,
        )
    }

    pub fn record_takeover(
        &self,
        checkpoint_path: &Path,
        request: &TakeoverRequest,
    ) -> Result<TakeoverRecord, RepoToolError> {
        record_takeover_in_checkpoint(&self.fs, &self.repo_root, checkpoint_path, request)
    }

    /// Execute the four-tier Cargo target cache reaper using `SystemTargetReapFs`.
    pub fn reap_cargo_targets(
        &self,
        config: &TargetReapConfig,
    ) -> Result<TargetReapReport, RepoToolError> {
        reap_cargo_targets(&SystemTargetReapFs, config)
    }

    /// Execute the four-tier Cargo target cache reaper over a caller-supplied `IoClient` port.
    pub fn reap_cargo_targets_with<R>(
        &self,
        reap_fs: &R,
        config: &TargetReapConfig,
    ) -> Result<TargetReapReport, RepoToolError>
    where
        R: IoClient<
            Request = TargetReapFsRequest,
            Response = TargetReapFsResponse,
            Error = RepoToolError,
        >,
    {
        reap_cargo_targets(reap_fs, config)
    }

    /// Read-only pin freshness check over a validated `PinCheckInput`.
    /// Validates the input BEFORE any runtime git or filesystem port call.
    pub fn pin_check(&self, input: &PinCheckInput) -> Result<PinCheckReport, RepoToolError> {
        run_pin_check(&self.proc, &self.repo_root, input)
    }

    /// Read-only conflict scan over a validated `ConflictScanInput`.
    /// Validates the input BEFORE any runtime git or filesystem port call.
    pub fn conflict_scan(
        &self,
        input: &ConflictScanInput,
    ) -> Result<ConflictContext, RepoToolError> {
        run_conflict_scan(&self.proc, &self.repo_root, input)
    }

    /// Audited, worktree-isolated pin refresh over a validated `PinRefreshInput`.
    /// Validates syntax & pure refusals BEFORE any runtime git or filesystem port call.
    pub fn pin_refresh(&self, input: &PinRefreshInput) -> Result<PinRefreshReport, RepoToolError> {
        run_pin_refresh(&self.fs, &self.proc, &self.repo_root, input)
    }

    /// Plan-first merge orchestration over a validated `MergeOrchestrateInput`.
    /// Expresses and validates `MergePlan` BEFORE any mutating I/O.
    pub fn merge_orchestrate(
        &self,
        input: &MergeOrchestrateInput,
    ) -> Result<MergeOrchestrateReport, RepoToolError> {
        run_merge_orchestrate(&self.proc, &self.repo_root, input)
    }

    pub fn run_fmt(&self, opts: &FmtOptions) -> Result<String, RepoToolError> {
        run_rust_fmt(&self.fs, &self.proc, &self.repo_root, opts)
    }

    pub fn run_portal_style_check(&self) -> Result<PortalStyleReport, RepoToolError> {
        run_portal_style_check(&self.fs, &self.proc, &self.repo_root)
    }

    pub fn write_ast_graph(
        &self,
        out_path: Option<&Path>,
    ) -> Result<(PathBuf, String), RepoToolError> {
        write_ast_graph(&self.fs, &self.proc, &self.repo_root, out_path)
    }

    pub fn run_affected(
        &self,
        opts: &AffectedOptions,
    ) -> Result<AffectedRunOutcome, RepoToolError> {
        run_affected(&self.fs, &self.proc, &self.repo_root, opts)
    }

    pub fn check_affected_plan_deferral(
        &self,
        plan_path: &Path,
        mode: &str,
    ) -> Result<(i32, String), RepoToolError> {
        check_affected_plan_deferral(&self.fs, plan_path, mode)
    }

    pub fn run_dead_code(&self, opts: &DeadCodeOptions) -> Result<DeadCodeOutcome, RepoToolError> {
        run_dead_code(&self.fs, &self.proc, &self.repo_root, opts)
    }

    pub fn run_cargo_helper(
        &self,
        mode: &str,
        opts: &CargoHelperOptions,
    ) -> Result<CargoHelperOutcome, RepoToolError> {
        run_cargo_helper(&self.fs, &self.proc, &self.rust_root, mode, opts)
    }

    pub fn check_boot(&self, root: Option<&Path>) -> Result<Vec<BootReceipt>, RepoToolError> {
        check_boot(&self.fs, &self.proc, root.unwrap_or(&self.rust_root))
    }

    pub fn build_ui_assets(&self) -> Result<(PathBuf, PathBuf), RepoToolError> {
        build_ui_assets(&self.fs, &self.proc, &self.rust_root)
    }

    pub fn cook_game_assets(
        &self,
        out_dir: Option<&Path>,
        archive: Option<&str>,
    ) -> Result<PathBuf, RepoToolError> {
        cook_game_assets(&self.fs, &self.proc, &self.rust_root, out_dir, archive)
    }

    pub fn check_ui_assets(&self) -> Result<PathBuf, RepoToolError> {
        check_ui_assets(&self.fs, &self.proc, &self.rust_root)
    }

    pub fn build_release_assets(&self, archive: Option<&str>) -> Result<PathBuf, RepoToolError> {
        build_release_assets(&self.fs, &self.proc, &self.rust_root, archive)
    }

    pub fn release_assets_prebuilt(
        &self,
        target: &Path,
        archive: Option<&str>,
    ) -> Result<PathBuf, RepoToolError> {
        crate::ui_tools::release_assets_prebuilt(
            &self.fs,
            &self.proc,
            &self.rust_root,
            target,
            archive,
        )
    }

    pub fn serve_ui(&self, args_raw: &str) -> Result<i32, RepoToolError> {
        serve_ui_with_fs(&self.fs, &self.proc, &self.rust_root, args_raw)
    }

    pub fn run_ui_qa<D>(&self, driver: &D, output: &Path) -> Result<QaRunOutcome, RepoToolError>
    where
        D: IoClient<Request = QaDriverRequest, Response = QaDriverOutcome, Error = RepoToolError>,
    {
        run_qa(&self.fs, &self.proc, driver, &self.repo_root, output)
    }

    pub fn reserve_qa_output_dir(&self, parent: &Path) -> Result<PathBuf, RepoToolError> {
        match self.fs.execute(RepoFsRequest::CreateTempDir {
            parent: parent.to_path_buf(),
            prefix: "forge-ui-qa-".into(),
        })? {
            RepoFsResponse::Path(p) => Ok(p),
            _ => Err(RepoToolError::Io(
                "unexpected CreateTempDir response".into(),
            )),
        }
    }
}

/// `forge-core` `Factory` creating `RepoToolsService<F, P>` after registry freeze.
#[derive(Clone, Debug)]
pub struct RepoToolsFactory<F, P> {
    config: RepoToolsConfig,
    fs: F,
    proc: P,
}

impl<F, P> RepoToolsFactory<F, P>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
{
    pub fn new(config: RepoToolsConfig, fs: F, proc: P) -> Self {
        Self { config, fs, proc }
    }

    pub fn into_singleton(self) -> Result<Singleton<RepoToolsService<F, P>>, RepoToolError> {
        Ok(Singleton::new(self.create()?))
    }

    pub fn into_transient(self) -> Transient<Self> {
        Transient::new(self)
    }
}

impl<F, P> Factory<RepoToolsService<F, P>> for RepoToolsFactory<F, P>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
{
    type Error = RepoToolError;

    fn create(&self) -> Result<RepoToolsService<F, P>, Self::Error> {
        Ok(RepoToolsService::new(
            self.config.repo_root.clone(),
            self.config.rust_root.clone(),
            self.fs.clone(),
            self.proc.clone(),
        ))
    }
}

/// Generic factory group returned from `Frozen::into_factories()`.
#[derive(Clone, Debug)]
pub struct GenericRepoToolsFactories<F, P> {
    pub service: RepoToolsFactory<F, P>,
}

/// Production-typed handle over `SystemRepoFs` + `SystemRepoProcess`.
pub type RepoToolsFactories = GenericRepoToolsFactories<SystemRepoFs, SystemRepoProcess>;

/// Stage custom `IoClient`-backed `forge-repo-tools` factories (effect-free).
pub fn register_repo_tools_with<F, P>(
    config: RepoToolsConfig,
    fs: F,
    proc: P,
) -> Result<PreparedGroup<GenericRepoToolsFactories<F, P>>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        REPO_TOOLS_GROUP,
        &[REPO_TOOLS_BINDING],
        &[],
        GenericRepoToolsFactories {
            service: RepoToolsFactory::new(config, fs, proc),
        },
    )
    .map_err(|e: RegistrationError| RepoToolError::Config(e.to_string()))
}

/// Stage the production `forge-repo-tools` registrar group without performing any I/O.
pub fn register_repo_tools(
    config: RepoToolsConfig,
) -> Result<PreparedGroup<RepoToolsFactories>, RepoToolError> {
    register_repo_tools_with(config, SystemRepoFs, SystemRepoProcess)
}
