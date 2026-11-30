//! Bounded `NodeJsClient<P>` over `forge-clients::process`.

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

/// Default `node` runtime executable name.
pub const DEFAULT_NODEJS_PROGRAM: &str = "node";
/// Default `npx` executable name.
pub const DEFAULT_NPX_PROGRAM: &str = "npx";

/// Execution policy for `NodeJsClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeJsPolicy {
    pub node_program: String,
    pub npx_program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for NodeJsPolicy {
    fn default() -> Self {
        Self {
            node_program: DEFAULT_NODEJS_PROGRAM.to_string(),
            npx_program: DEFAULT_NPX_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl NodeJsPolicy {
    pub fn with_node_program(mut self, program: impl Into<String>) -> Self {
        self.node_program = program.into();
        self
    }

    pub fn with_npx_program(mut self, program: impl Into<String>) -> Self {
        self.npx_program = program.into();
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
        validate_program("nodejs.policy.node_program", &self.node_program)?;
        validate_program("nodejs.policy.npx_program", &self.npx_program)?;
        validate_tool_bounds(
            "nodejs",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `node <script> [args...]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeScriptOptions {
    pub script: PathBuf,
    pub cwd: Option<PathBuf>,
    pub node_args: Vec<String>,
    pub args: Vec<String>,
}

/// Typed options for `npx <package_command> [args...]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NpxOptions {
    pub package_command: String,
    pub cwd: Option<PathBuf>,
    pub yes: bool,
    pub no_install: bool,
    pub args: Vec<String>,
}

/// Bounded Node.js runtime client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct NodeJsClient<P = SystemProcessClient> {
    client: P,
    policy: NodeJsPolicy,
}

impl Default for NodeJsClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), NodeJsPolicy::default())
    }
}

impl NodeJsClient<SharedProcessIo> {
    /// Wrap a shared dynamic process core into a [`NodeJsClient`].
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: NodeJsPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> NodeJsClient<P> {
    pub fn new(client: P, policy: NodeJsPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, NodeJsPolicy::default())
    }

    pub fn policy(&self) -> &NodeJsPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    /// Build the [`ProcessRequest`] for `node --version`.
    pub fn build_version_request(&self, timeout: TimeoutPolicy) -> ProcessRequest {
        build_bounded_request(
            vec![self.policy.node_program.clone(), "--version".to_string()],
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        )
    }

    /// Build the [`ProcessRequest`] for executing a Node.js script file with args.
    pub fn build_run_script_request(
        &self,
        options: &NodeScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("nodejs.script", &options.script)?;
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("nodejs.cwd", cwd)?;
        }
        validate_extra_args("nodejs.node_args", &options.node_args)?;
        validate_extra_args("nodejs.args", &options.args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.node_program.clone());
        argv.extend(options.node_args.iter().cloned());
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

    /// Build the [`ProcessRequest`] for executing an `npx` package command with args.
    pub fn build_npx_request(
        &self,
        options: &NpxOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("nodejs.npx.package_command", &options.package_command)?;
        if options.yes && options.no_install {
            return Err(ProcessError::InvalidRequest(
                "nodejs.npx cannot set both yes=true and no_install=true".into(),
            ));
        }
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("nodejs.npx.cwd", cwd)?;
        }
        validate_extra_args("nodejs.npx.args", &options.args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.npx_program.clone());
        if options.yes {
            argv.push("--yes".to_string());
        }
        if options.no_install {
            argv.push("--no-install".to_string());
        }
        argv.push(options.package_command.clone());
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

impl<P> NodeJsClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_request(timeout);
        self.client.execute(req)
    }

    pub fn run_script(
        &self,
        options: &NodeScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_run_script_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn npx_run(
        &self,
        options: &NpxOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_npx_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_argv_for_version_script_and_npx() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"v22.1.0\n", b"");
        mem.push_exit(0, b"script-ok\n", b"");
        mem.push_exit(0, b"npx-ok\n", b"");
        let client = NodeJsClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(20));

        client.version(timeout).unwrap();
        client
            .run_script(
                &NodeScriptOptions {
                    script: PathBuf::from("tests/browser/journey.mjs"),
                    cwd: Some(PathBuf::from("/workspace")),
                    node_args: vec!["--enable-source-maps".into()],
                    args: vec!["--headless".into(), "true".into()],
                },
                timeout,
            )
            .unwrap();
        client
            .npx_run(
                &NpxOptions {
                    package_command: "playwright".into(),
                    cwd: Some(PathBuf::from("/workspace")),
                    yes: true,
                    no_install: false,
                    args: vec!["--version".into()],
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].argv, vec!["node", "--version"]);
        assert_eq!(
            reqs[1].argv,
            vec![
                "node",
                "--enable-source-maps",
                "tests/browser/journey.mjs",
                "--headless",
                "true",
            ]
        );
        assert_eq!(reqs[1].cwd, Some(PathBuf::from("/workspace")));
        assert_eq!(
            reqs[2].argv,
            vec!["npx", "--yes", "playwright", "--version"]
        );
        assert_eq!(reqs[2].cwd, Some(PathBuf::from("/workspace")));
    }

    #[test]
    fn rejects_empty_script_and_conflicting_npx_flags_purely() {
        let mem = MemoryProcessClient::new();
        let client = NodeJsClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.run_script(&NodeScriptOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.npx_run(
                &NpxOptions {
                    package_command: "eslint".into(),
                    yes: true,
                    no_install: true,
                    ..NpxOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
