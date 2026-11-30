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
/// Default `rustc` executable name resolved for version queries.
pub const DEFAULT_RUSTC_PROGRAM: &str = "rustc";

/// Execution policy for `CargoClient` and `RustcVersionClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoPolicy {
    pub program: String,
    pub rustc_program: String,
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
            rustc_program: DEFAULT_RUSTC_PROGRAM.to_string(),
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

    /// Override the `rustc` executable path or program name used for version queries.
    pub fn with_rustc_program(mut self, rustc_program: impl Into<String>) -> Self {
        self.rustc_program = rustc_program.into();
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
        validate_program("cargo.policy.rustc_program", &self.rustc_program)?;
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

    /// Build a version-only `rustc` query request (`--version` or `-Vv`).
    pub(crate) fn build_rustc_version_request(
        &self,
        verbose: bool,
        timeout: TimeoutPolicy,
    ) -> ProcessRequest {
        let flag = if verbose { "-Vv" } else { "--version" };
        build_bounded_request(
            vec![self.policy.rustc_program.clone(), flag.to_string()],
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        )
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

    pub fn rustc_version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_rustc_version_request(false, timeout);
        self.client.execute(req)
    }

    pub fn rustc_version_verbose(
        &self,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_rustc_version_request(true, timeout);
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use crate::process::{ExitStatus, StdinPolicy, StdioPolicy};
    use std::time::Duration;

    #[test]
    fn builds_exact_argv_for_subcommands_fmt_and_metadata() {
        let mem = MemoryProcessClient::new();
        for _ in 0..7 {
            mem.push_exit(0, b"ok\n", b"");
        }
        let client = CargoClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(60));

        let opts = CargoOptions {
            cwd: Some(PathBuf::from("/workspace")),
            manifest_path: Some(PathBuf::from("src/rust/Cargo.toml")),
            package: CargoPackageSelection::Packages(vec![
                "forge-clients".into(),
                "forge-core".into(),
            ]),
            features: CargoFeatures {
                all_features: false,
                no_default_features: true,
                features: vec!["process".into(), "git".into()],
            },
            release: true,
            extra_args: vec!["--locked".into(), "--offline".into()],
        };

        let check_resp = client.check(&opts, timeout).unwrap();
        assert_eq!(check_resp.status, ExitStatus::Exited(0));
        client.build(&opts, timeout).unwrap();
        client.test(&opts, timeout).unwrap();
        client.clippy(&opts, timeout).unwrap();

        let fmt_check = CargoFmtOptions {
            cwd: None,
            manifest_path: Some(PathBuf::from("src/rust/Cargo.toml")),
            package: CargoPackageSelection::Workspace,
            mode: CargoFmtMode::Check,
            extra_args: vec!["--verbose".into()],
        };
        client.fmt(&fmt_check, timeout).unwrap();

        let fmt_apply = CargoFmtOptions {
            mode: CargoFmtMode::Apply,
            ..fmt_check
        };
        client.fmt(&fmt_apply, timeout).unwrap();

        let meta_opts = CargoMetadataOptions {
            cwd: None,
            manifest_path: Some(PathBuf::from("src/rust/Cargo.toml")),
            features: CargoFeatures {
                all_features: true,
                no_default_features: false,
                features: Vec::new(),
            },
            format_version: Some(1),
            no_deps: true,
            extra_args: vec!["--locked".into()],
        };
        client.metadata(&meta_opts, timeout).unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 7);
        assert_eq!(
            reqs[0].argv,
            vec![
                "cargo",
                "check",
                "--manifest-path",
                "src/rust/Cargo.toml",
                "-p",
                "forge-clients",
                "-p",
                "forge-core",
                "--no-default-features",
                "--features",
                "process,git",
                "--release",
                "--locked",
                "--offline",
            ]
        );
        assert_eq!(reqs[0].cwd, Some(PathBuf::from("/workspace")));
        assert_eq!(reqs[0].stdin, StdinPolicy::Null);
        assert_eq!(
            reqs[0].stdio,
            StdioPolicy::Capture {
                max_stdout: Some(DEFAULT_TOOL_MAX_STDOUT),
                max_stderr: Some(DEFAULT_TOOL_MAX_STDERR),
                discard_stderr: false,
            }
        );
        assert_eq!(reqs[0].timeout, timeout);
        assert_eq!(reqs[1].argv[1], "build");
        assert_eq!(reqs[2].argv[1], "test");
        assert_eq!(reqs[3].argv[1], "clippy");

        assert_eq!(
            reqs[4].argv,
            vec![
                "cargo",
                "fmt",
                "--manifest-path",
                "src/rust/Cargo.toml",
                "--all",
                "--check",
                "--verbose",
            ]
        );
        assert_eq!(
            reqs[5].argv,
            vec![
                "cargo",
                "fmt",
                "--manifest-path",
                "src/rust/Cargo.toml",
                "--all",
                "--verbose",
            ]
        );
        assert_eq!(
            reqs[6].argv,
            vec![
                "cargo",
                "metadata",
                "--manifest-path",
                "src/rust/Cargo.toml",
                "--all-features",
                "--format-version",
                "1",
                "--no-deps",
                "--locked",
            ]
        );
    }

    #[test]
    fn rejects_empty_package_list_or_flag_unsafe_feature_without_consuming_queue() {
        let mem = MemoryProcessClient::new();
        let client = CargoClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(10));

        let bad_pkgs = CargoOptions {
            package: CargoPackageSelection::Packages(Vec::new()),
            ..CargoOptions::default()
        };
        assert!(matches!(
            client.build(&bad_pkgs, timeout),
            Err(ProcessError::InvalidRequest(_))
        ));

        let bad_feat = CargoOptions {
            features: CargoFeatures {
                features: vec!["--bad".into()],
                ..CargoFeatures::default()
            },
            ..CargoOptions::default()
        };
        assert!(matches!(
            client.check(&bad_feat, timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
