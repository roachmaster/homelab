//! Bounded `CargoClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_flag_safe_token,
    validate_non_empty_path, validate_program, validate_tool_bounds, DEFAULT_TOOL_MAX_STDERR,
    DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

/// Default `cargo` executable name resolved by the process host.
pub const DEFAULT_CARGO_PROGRAM: &str = "cargo";

/// Execution policy for `CargoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for CargoPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_CARGO_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl CargoPolicy {
    /// Override the `cargo` executable path or program name.
    pub fn with_program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
        self
    }

    /// Override the stdout capture byte cap.
    pub fn with_max_stdout(mut self, max_stdout: usize) -> Self {
        self.max_stdout = max_stdout;
        self
    }

    /// Override the stderr capture byte cap.
    pub fn with_max_stderr(mut self, max_stderr: usize) -> Self {
        self.max_stderr = max_stderr;
        self
    }

    /// Configure explicit environment hygiene for `cargo` and `rustc` invocations.
    pub fn with_env(mut self, env: EnvPolicy) -> Self {
        self.env = env;
        self
    }

    /// Configure explicit timeout teardown behavior.
    pub fn with_teardown(mut self, teardown: TeardownPolicy) -> Self {
        self.teardown = teardown;
        self
    }

    /// Pure freeze-time policy validation against the underlying `process::Config`.
    pub fn validate(&self, proc_cfg: &process::Config) -> Result<(), String> {
        validate_program("cargo.policy.program", &self.program)?;
        validate_tool_bounds(
            "cargo",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Package selection scope for cargo commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CargoPackageSelection {
    #[default]
    Default,
    Workspace,
    Packages(Vec<String>),
}

/// Feature selection flags shared by cargo build/check/test/clippy/metadata commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CargoFeatures {
    pub all_features: bool,
    pub no_default_features: bool,
    pub features: Vec<String>,
}

/// Common typed options for `cargo check`, `build`, `test`, and `clippy`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CargoOptions {
    pub cwd: Option<PathBuf>,
    pub manifest_path: Option<PathBuf>,
    pub package: CargoPackageSelection,
    pub features: CargoFeatures,
    pub release: bool,
    pub extra_args: Vec<String>,
}

/// Mode for `cargo fmt`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CargoFmtMode {
    #[default]
    Check,
    Apply,
}

/// Typed options for `cargo fmt`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CargoFmtOptions {
    pub cwd: Option<PathBuf>,
    pub manifest_path: Option<PathBuf>,
    pub package: CargoPackageSelection,
    pub mode: CargoFmtMode,
    pub extra_args: Vec<String>,
}

/// Typed options for `cargo metadata`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CargoMetadataOptions {
    pub cwd: Option<PathBuf>,
    pub manifest_path: Option<PathBuf>,
    pub features: CargoFeatures,
    pub format_version: Option<u32>,
    pub no_deps: bool,
    pub extra_args: Vec<String>,
}

fn push_package_selection(
    argv: &mut Vec<String>,
    selection: &CargoPackageSelection,
    workspace_flag: &str,
) -> Result<(), ProcessError> {
    match selection {
        CargoPackageSelection::Default => {}
        CargoPackageSelection::Workspace => argv.push(workspace_flag.to_string()),
        CargoPackageSelection::Packages(pkgs) => {
            if pkgs.is_empty() {
                return Err(ProcessError::InvalidRequest(
                    "cargo package list must not be empty when Packages is selected".into(),
                ));
            }
            for pkg in pkgs {
                validate_flag_safe_token("cargo package", pkg)?;
                argv.push("-p".to_string());
                argv.push(pkg.clone());
            }
        }
    }
    Ok(())
}

fn push_features(argv: &mut Vec<String>, features: &CargoFeatures) -> Result<(), ProcessError> {
    if features.no_default_features {
        argv.push("--no-default-features".to_string());
    }
    if features.all_features {
        argv.push("--all-features".to_string());
    }
    if !features.features.is_empty() {
        for feat in &features.features {
            validate_flag_safe_token("cargo feature", feat)?;
        }
        argv.push("--features".to_string());
        argv.push(features.features.join(","));
    }
    Ok(())
}

/// Bounded `cargo` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct CargoClient<P = SystemProcessClient> {
    client: P,
    policy: CargoPolicy,
}

impl Default for CargoClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), CargoPolicy::default())
    }
}

impl CargoClient<SharedProcessIo> {
    /// Wrap a shared dynamic process core into a [`CargoClient`].
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: CargoPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> CargoClient<P> {
    pub fn new(client: P, policy: CargoPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, CargoPolicy::default())
    }

    pub fn policy(&self) -> &CargoPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    /// Build the [`ProcessRequest`] for `cargo <subcommand>` (`check`, `build`, `test`, `clippy`).
    pub fn build_subcommand_request(
        &self,
        subcommand: &str,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("cargo.cwd", cwd)?;
        }
        if let Some(manifest) = &options.manifest_path {
            validate_non_empty_path("cargo.manifest_path", manifest)?;
        }
        validate_extra_args("cargo.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        argv.push(subcommand.to_string());
        if let Some(manifest) = &options.manifest_path {
            argv.push("--manifest-path".to_string());
            argv.push(manifest.to_string_lossy().into_owned());
        }
        push_package_selection(&mut argv, &options.package, "--workspace")?;
        push_features(&mut argv, &options.features)?;
        if options.release {
            argv.push("--release".to_string());
        }
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            options.cwd.clone(),
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    /// Build the [`ProcessRequest`] for `cargo fmt`.
    pub fn build_fmt_request(
        &self,
        options: &CargoFmtOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("cargo.fmt.cwd", cwd)?;
        }
        if let Some(manifest) = &options.manifest_path {
            validate_non_empty_path("cargo.fmt.manifest_path", manifest)?;
        }
        validate_extra_args("cargo.fmt.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        argv.push("fmt".to_string());
        if let Some(manifest) = &options.manifest_path {
            argv.push("--manifest-path".to_string());
            argv.push(manifest.to_string_lossy().into_owned());
        }
        push_package_selection(&mut argv, &options.package, "--all")?;
        if matches!(options.mode, CargoFmtMode::Check) {
            argv.push("--check".to_string());
        }
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            options.cwd.clone(),
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    /// Build the [`ProcessRequest`] for `cargo metadata`.
    pub fn build_metadata_request(
        &self,
        options: &CargoMetadataOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("cargo.metadata.cwd", cwd)?;
        }
        if let Some(manifest) = &options.manifest_path {
            validate_non_empty_path("cargo.metadata.manifest_path", manifest)?;
        }
        validate_extra_args("cargo.metadata.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        argv.push("metadata".to_string());
        if let Some(manifest) = &options.manifest_path {
            argv.push("--manifest-path".to_string());
            argv.push(manifest.to_string_lossy().into_owned());
        }
        push_features(&mut argv, &options.features)?;
        if let Some(version) = options.format_version {
            argv.push("--format-version".to_string());
            argv.push(version.to_string());
        }
        if options.no_deps {
            argv.push("--no-deps".to_string());
        }
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            options.cwd.clone(),
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }
}

impl<P> CargoClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn check(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_subcommand_request("check", options, timeout)?;
        self.client.execute(req)
    }

    pub fn build(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_subcommand_request("build", options, timeout)?;
        self.client.execute(req)
    }

    pub fn test(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_subcommand_request("test", options, timeout)?;
        self.client.execute(req)
    }

    pub fn clippy(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_subcommand_request("clippy", options, timeout)?;
        self.client.execute(req)
    }

    pub fn fmt(
        &self,
        options: &CargoFmtOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_fmt_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn metadata(
        &self,
        options: &CargoMetadataOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_metadata_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
#[path = "client_test.rs"]
mod tests;
