//! Bounded `PythonClient<P>` over `forge-clients::process`.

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

/// Default `python3` executable name resolved by the process host.
pub const DEFAULT_PYTHON_PROGRAM: &str = "python3";

/// Execution policy for `PythonClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PythonPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for PythonPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_PYTHON_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl PythonPolicy {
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
        validate_program("python.policy.program", &self.program)?;
        validate_tool_bounds(
            "python",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `python3 [-u] <script> [args...]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PythonScriptOptions {
    pub script: PathBuf,
    pub cwd: Option<PathBuf>,
    pub unbuffered: bool,
    pub args: Vec<String>,
}

/// Typed options for `python3 [-u] -m <module> [args...]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PythonModuleOptions {
    pub module: String,
    pub cwd: Option<PathBuf>,
    pub unbuffered: bool,
    pub args: Vec<String>,
}

/// Bounded `python3` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct PythonClient<P = SystemProcessClient> {
    client: P,
    policy: PythonPolicy,
}

impl Default for PythonClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), PythonPolicy::default())
    }
}

impl PythonClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: PythonPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> PythonClient<P> {
    pub fn new(client: P, policy: PythonPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, PythonPolicy::default())
    }

    pub fn policy(&self) -> &PythonPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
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

    pub fn build_run_script_request(
        &self,
        options: &PythonScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("python.script", &options.script)?;
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("python.script.cwd", cwd)?;
        }
        validate_extra_args("python.script.args", &options.args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        if options.unbuffered {
            argv.push("-u".to_string());
        }
        argv.push(options.script.to_string_lossy().into_owned());
        argv.extend(options.args.iter().cloned());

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

    pub fn build_run_module_request(
        &self,
        options: &PythonModuleOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("python.module", &options.module)?;
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("python.module.cwd", cwd)?;
        }
        validate_extra_args("python.module.args", &options.args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        if options.unbuffered {
            argv.push("-u".to_string());
        }
        argv.push("-m".to_string());
        argv.push(options.module.clone());
        argv.extend(options.args.iter().cloned());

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

impl<P> PythonClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_request(timeout);
        self.client.execute(req)
    }

    pub fn run_script(
        &self,
        options: &PythonScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_run_script_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn run_module(
        &self,
        options: &PythonModuleOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_run_module_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_python_argv_for_version_script_and_module() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"Python 3.12.3\n", b"");
        mem.push_exit(0, b"script-out\n", b"");
        mem.push_exit(0, b"mod-out\n", b"");
        let client = PythonClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(15));

        client.version(timeout).unwrap();
        client
            .run_script(
                &PythonScriptOptions {
                    script: PathBuf::from("scripts/check.py"),
                    cwd: Some(PathBuf::from("/workspace")),
                    unbuffered: true,
                    args: vec!["--strict".into(), "all".into()],
                },
                timeout,
            )
            .unwrap();
        client
            .run_module(
                &PythonModuleOptions {
                    module: "http.server".into(),
                    cwd: Some(PathBuf::from("/srv")),
                    unbuffered: false,
                    args: vec!["8080".into()],
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].argv, vec!["python3", "--version"]);
        assert_eq!(
            reqs[1].argv,
            vec!["python3", "-u", "scripts/check.py", "--strict", "all"]
        );
        assert_eq!(reqs[1].cwd, Some(PathBuf::from("/workspace")));
        assert_eq!(reqs[2].argv, vec!["python3", "-m", "http.server", "8080"]);
        assert_eq!(reqs[2].cwd, Some(PathBuf::from("/srv")));
    }

    #[test]
    fn rejects_empty_script_and_flag_like_module_purely() {
        let mem = MemoryProcessClient::new();
        let client = PythonClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.run_script(&PythonScriptOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.run_module(
                &PythonModuleOptions {
                    module: "-c".into(),
                    ..PythonModuleOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
