//! Bounded `MakeClient<P>` over `forge-clients::process`.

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

/// Default `make` executable name resolved by the process host.
pub const DEFAULT_MAKE_PROGRAM: &str = "make";

/// Execution policy for `MakeClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MakePolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for MakePolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_MAKE_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl MakePolicy {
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
        validate_program("make.policy.program", &self.program)?;
        validate_tool_bounds(
            "make",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed `NAME=VALUE` make variable override.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MakeVar {
    pub name: String,
    pub value: String,
}

impl MakeVar {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

/// Typed options for a `make` invocation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MakeRunOptions {
    pub targets: Vec<String>,
    pub vars: Vec<MakeVar>,
    pub working_dir: Option<PathBuf>,
    pub dry_run: bool,
    pub extra_args: Vec<String>,
}

/// Bounded `make` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct MakeClient<P = SystemProcessClient> {
    client: P,
    policy: MakePolicy,
}

impl Default for MakeClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), MakePolicy::default())
    }
}

impl MakeClient<SharedProcessIo> {
    /// Wrap a shared dynamic process core into a [`MakeClient`].
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: MakePolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> MakeClient<P> {
    pub fn new(client: P, policy: MakePolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, MakePolicy::default())
    }

    pub fn policy(&self) -> &MakePolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    /// Build the exact [`ProcessRequest`] for running one or more `make` targets.
    pub fn build_run_request(
        &self,
        options: &MakeRunOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if options.targets.is_empty() {
            return Err(ProcessError::InvalidRequest(
                "make.targets must contain at least one target".into(),
            ));
        }
        for target in &options.targets {
            validate_flag_safe_token("make.target", target)?;
        }
        if let Some(dir) = &options.working_dir {
            validate_non_empty_path("make.working_dir", dir)?;
        }
        validate_extra_args("make.extra_args", &options.extra_args)?;

        for var in &options.vars {
            validate_flag_safe_token("make.var.name", &var.name)?;
            if var.name.contains('=') {
                return Err(ProcessError::InvalidRequest(
                    "make.var.name must not contain '='".into(),
                ));
            }
            if var.value.contains('\0') {
                return Err(ProcessError::InvalidRequest(
                    "make.var.value must not contain NUL bytes".into(),
                ));
            }
        }

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        if let Some(dir) = &options.working_dir {
            argv.push("-C".to_string());
            argv.push(dir.to_string_lossy().into_owned());
        }
        if options.dry_run {
            argv.push("-n".to_string());
        }
        for target in &options.targets {
            argv.push(target.clone());
        }
        for var in &options.vars {
            let mut assignment = String::with_capacity(var.name.len() + 1 + var.value.len());
            assignment.push_str(&var.name);
            assignment.push('=');
            assignment.push_str(&var.value);
            argv.push(assignment);
        }
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }
}

impl<P> MakeClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn run(
        &self,
        options: &MakeRunOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_run_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use crate::process::ExitStatus;
    use std::time::Duration;

    #[test]
    fn builds_exact_make_argv_with_directory_dry_run_targets_vars_and_tail() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"built\n", b"");
        let client = MakeClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(90));

        let opts = MakeRunOptions {
            targets: vec!["ci".into(), "ui-qa".into()],
            vars: vec![
                MakeVar::new("CARGO_TARGET_DIR", "/tmp/target"),
                MakeVar::new("V", "1"),
            ],
            working_dir: Some(PathBuf::from("/workspace/homelab")),
            dry_run: true,
            extra_args: vec!["--keep-going".into()],
        };

        let resp = client.run(&opts, timeout).unwrap();
        assert_eq!(resp.status, ExitStatus::Exited(0));
        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            reqs[0].argv,
            vec![
                "make",
                "-C",
                "/workspace/homelab",
                "-n",
                "ci",
                "ui-qa",
                "CARGO_TARGET_DIR=/tmp/target",
                "V=1",
                "--keep-going",
            ]
        );
        assert_eq!(reqs[0].cwd, None);
        assert_eq!(reqs[0].timeout, timeout);
    }

    #[test]
    fn rejects_missing_targets_or_invalid_var_name_purely() {
        let mem = MemoryProcessClient::new();
        let client = MakeClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.run(&MakeRunOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));

        let bad_var = MakeRunOptions {
            targets: vec!["test".into()],
            vars: vec![MakeVar::new("BAD=KEY", "1")],
            ..MakeRunOptions::default()
        };
        assert!(matches!(
            client.run(&bad_var, timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
