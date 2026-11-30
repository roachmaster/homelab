//! Bounded `UnameClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_program, validate_tool_bounds,
    BoundedText, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

pub const DEFAULT_UNAME_PROGRAM: &str = "uname";

/// Execution policy for `UnameClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnamePolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for UnamePolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_UNAME_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl UnamePolicy {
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

    pub fn validate(&self, proc_cfg: &process::Config) -> Result<(), String> {
        validate_program("uname.policy.program", &self.program)?;
        validate_tool_bounds(
            "uname",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `uname` host queries (`-s`, `-r`, `-m`, or `-a`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnameQueryOptions {
    pub kernel_name: bool,
    pub kernel_release: bool,
    pub machine: bool,
    pub all: bool,
}

/// Bounded `uname` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct UnameClient<P = SystemProcessClient> {
    client: P,
    policy: UnamePolicy,
}

impl Default for UnameClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), UnamePolicy::default())
    }
}

impl UnameClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: UnamePolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> UnameClient<P> {
    pub fn new(client: P, policy: UnamePolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, UnamePolicy::default())
    }

    pub fn policy(&self) -> &UnamePolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_query_request(
        &self,
        options: UnameQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if !options.all && !options.kernel_name && !options.kernel_release && !options.machine {
            return Err(ProcessError::InvalidRequest(
                "uname.query requires at least one field flag".into(),
            ));
        }

        let mut argv = vec![self.policy.program.clone()];
        if options.all {
            argv.push("-a".to_string());
        } else {
            if options.kernel_name {
                argv.push("-s".to_string());
            }
            if options.kernel_release {
                argv.push("-r".to_string());
            }
            if options.machine {
                argv.push("-m".to_string());
            }
        }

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

impl<P> UnameClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn query(
        &self,
        options: UnameQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_query_request(options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_uname_argv() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"Linux 6.8.0 x86_64\n", b"");
        mem.push_exit(0, b"all\n", b"");
        let client = UnameClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        let text = client
            .query(
                UnameQueryOptions {
                    kernel_name: true,
                    kernel_release: true,
                    machine: true,
                    all: false,
                },
                timeout,
            )
            .unwrap();
        assert_eq!(text.stdout, "Linux 6.8.0 x86_64\n");

        client
            .query(
                UnameQueryOptions {
                    all: true,
                    ..UnameQueryOptions::default()
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].argv, vec!["uname", "-s", "-r", "-m"]);
        assert_eq!(reqs[1].argv, vec!["uname", "-a"]);
    }

    #[test]
    fn rejects_empty_query_flags_purely() {
        let mem = MemoryProcessClient::new();
        let client = UnameClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.query(UnameQueryOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
