//! Bounded `RustcClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_non_empty_path,
    validate_program, validate_tool_bounds, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

/// Default `rustc` executable name resolved by the process host.
pub const DEFAULT_RUSTC_PROGRAM: &str = "rustc";

/// Execution policy for `RustcClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RustcPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for RustcPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_RUSTC_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl RustcPolicy {
    pub fn with_program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
        self
    }

    pub fn with_max_stdout(mut self, max_stdout: usize) -> Self {
        self.max_stdout = max_stdout;
        self
    }

    pub fn with_max_stderr(mut self, max_stderr: usize) -> Self {
        self.max_stderr = max_stderr;
        self
    }

    pub fn with_env(mut self, env: EnvPolicy) -> Self {
        self.env = env;
        self
    }

    pub fn with_teardown(mut self, teardown: TeardownPolicy) -> Self {
        self.teardown = teardown;
        self
    }

    /// Pure freeze-time policy validation against the underlying `process::Config`.
    pub fn validate(&self, proc_cfg: &process::Config) -> Result<(), String> {
        validate_program("rustc.policy.program", &self.program)?;
        validate_tool_bounds(
            "rustc",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Rust language edition flag passed via `--edition`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustEdition {
    Edition2015,
    Edition2018,
    Edition2021,
    Edition2024,
}

impl RustEdition {
    fn as_flag(self) -> &'static str {
        match self {
            Self::Edition2015 => "2015",
            Self::Edition2018 => "2018",
            Self::Edition2021 => "2021",
            Self::Edition2024 => "2024",
        }
    }
}

/// Rust crate target kind passed via `--crate-type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustCrateType {
    Bin,
    Lib,
    Rlib,
    Dylib,
    Cdylib,
    Staticlib,
    ProcMacro,
}

impl RustCrateType {
    fn as_flag(self) -> &'static str {
        match self {
            Self::Bin => "bin",
            Self::Lib => "lib",
            Self::Rlib => "rlib",
            Self::Dylib => "dylib",
            Self::Cdylib => "cdylib",
            Self::Staticlib => "staticlib",
            Self::ProcMacro => "proc-macro",
        }
    }
}

/// Compiler optimization level passed via `-C opt-level=<level>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustOptLevel {
    Zero,
    One,
    Two,
    Three,
    Size,
    MinSize,
}

impl RustOptLevel {
    fn as_codegen_opt(self) -> &'static str {
        match self {
            Self::Zero => "opt-level=0",
            Self::One => "opt-level=1",
            Self::Two => "opt-level=2",
            Self::Three => "opt-level=3",
            Self::Size => "opt-level=s",
            Self::MinSize => "opt-level=z",
        }
    }
}

/// Output artifact kind passed via `--emit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustEmitKind {
    Asm,
    LlvmBc,
    LlvmIr,
    Obj,
    Metadata,
    Link,
    DepInfo,
    Mir,
}

impl RustEmitKind {
    fn as_flag(self) -> &'static str {
        match self {
            Self::Asm => "asm",
            Self::LlvmBc => "llvm-bc",
            Self::LlvmIr => "llvm-ir",
            Self::Obj => "obj",
            Self::Metadata => "metadata",
            Self::Link => "link",
            Self::DepInfo => "dep-info",
            Self::Mir => "mir",
        }
    }
}

/// Typed options for compiling a Rust source file with `rustc`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RustcCompileOptions {
    pub source: PathBuf,
    pub cwd: Option<PathBuf>,
    pub edition: Option<RustEdition>,
    pub crate_type: Option<RustCrateType>,
    pub opt_level: Option<RustOptLevel>,
    pub emit: Vec<RustEmitKind>,
    pub output_path: Option<PathBuf>,
    pub extra_args: Vec<String>,
}

/// Bounded `rustc` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct RustcClient<P = SystemProcessClient> {
    client: P,
    policy: RustcPolicy,
}

impl Default for RustcClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), RustcPolicy::default())
    }
}

impl RustcClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: RustcPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> RustcClient<P> {
    pub fn new(client: P, policy: RustcPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, RustcPolicy::default())
    }

    pub fn policy(&self) -> &RustcPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_compile_request(
        &self,
        options: &RustcCompileOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("rustc.source", &options.source)?;
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("rustc.cwd", cwd)?;
        }
        if let Some(out) = &options.output_path {
            validate_non_empty_path("rustc.output_path", out)?;
        }
        validate_extra_args("rustc.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.program.clone()];
        if let Some(edition) = options.edition {
            argv.push("--edition".to_string());
            argv.push(edition.as_flag().to_string());
        }
        if let Some(crate_type) = options.crate_type {
            argv.push("--crate-type".to_string());
            argv.push(crate_type.as_flag().to_string());
        }
        if let Some(opt_level) = options.opt_level {
            argv.push("-C".to_string());
            argv.push(opt_level.as_codegen_opt().to_string());
        }
        if !options.emit.is_empty() {
            let kinds: Vec<&'static str> = options.emit.iter().map(|k| k.as_flag()).collect();
            argv.push("--emit".to_string());
            argv.push(kinds.join(","));
        }
        if let Some(out) = &options.output_path {
            argv.push("-o".to_string());
            argv.push(out.to_string_lossy().into_owned());
        }
        argv.push(options.source.to_string_lossy().into_owned());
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

    pub fn build_version_request(&self, timeout: TimeoutPolicy) -> ProcessRequest {
        build_bounded_request(
            vec![self.policy.program.clone(), "--version".to_string()],
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        )
    }

    pub fn build_version_verbose_request(&self, timeout: TimeoutPolicy) -> ProcessRequest {
        build_bounded_request(
            vec![self.policy.program.clone(), "-Vv".to_string()],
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

impl<P> RustcClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn compile(
        &self,
        options: &RustcCompileOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_compile_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_request(timeout);
        self.client.execute(req)
    }

    pub fn version_verbose(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_verbose_request(timeout);
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_rustc_argv_for_compile_version_and_verbose_version() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"", b"");
        mem.push_exit(0, b"rustc 1.97.1\n", b"");
        mem.push_exit(0, b"rustc 1.97.1\nhost: aarch64\n", b"");
        let client = RustcClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));

        client
            .compile(
                &RustcCompileOptions {
                    source: PathBuf::from("src/main.rs"),
                    cwd: Some(PathBuf::from("/workspace/probe")),
                    edition: Some(RustEdition::Edition2024),
                    crate_type: Some(RustCrateType::Bin),
                    opt_level: Some(RustOptLevel::Two),
                    emit: vec![RustEmitKind::Link, RustEmitKind::DepInfo],
                    output_path: Some(PathBuf::from("target/probe")),
                    extra_args: vec!["--deny".into(), "warnings".into()],
                },
                timeout,
            )
            .unwrap();
        client.version(timeout).unwrap();
        client.version_verbose(timeout).unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(
            reqs[0].argv,
            vec![
                "rustc",
                "--edition",
                "2024",
                "--crate-type",
                "bin",
                "-C",
                "opt-level=2",
                "--emit",
                "link,dep-info",
                "-o",
                "target/probe",
                "src/main.rs",
                "--deny",
                "warnings",
            ]
        );
        assert_eq!(reqs[0].cwd, Some(PathBuf::from("/workspace/probe")));
        assert_eq!(reqs[1].argv, vec!["rustc", "--version"]);
        assert_eq!(reqs[2].argv, vec!["rustc", "-Vv"]);
    }

    #[test]
    fn rejects_empty_source_or_output_path_purely() {
        let mem = MemoryProcessClient::new();
        let client = RustcClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.compile(&RustcCompileOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.compile(
                &RustcCompileOptions {
                    source: PathBuf::from("lib.rs"),
                    output_path: Some(PathBuf::new()),
                    ..RustcCompileOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
