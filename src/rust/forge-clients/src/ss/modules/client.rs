//! Bounded `SsClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_non_empty_arg,
    validate_program, validate_tool_bounds, BoundedText, DEFAULT_TOOL_MAX_STDERR,
    DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

pub const DEFAULT_SS_PROGRAM: &str = "ss";

/// Execution policy for `SsClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for SsPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_SS_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl SsPolicy {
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
        validate_program("ss.policy.program", &self.program)?;
        validate_tool_bounds(
            "ss",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `ss` socket inspection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsListOptions {
    pub no_header: bool,
    pub listening: bool,
    pub numeric: bool,
    pub tcp: bool,
    pub udp: bool,
    pub filter: Option<String>,
    pub extra_args: Vec<String>,
}

/// Bounded `ss` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct SsClient<P = SystemProcessClient> {
    client: P,
    policy: SsPolicy,
}

impl Default for SsClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), SsPolicy::default())
    }
}

impl SsClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: SsPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> SsClient<P> {
    pub fn new(client: P, policy: SsPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, SsPolicy::default())
    }

    pub fn policy(&self) -> &SsPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_list_request(
        &self,
        options: &SsListOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if let Some(filter) = &options.filter {
            validate_non_empty_arg("ss.filter", filter)?;
        }
        validate_extra_args("ss.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.program.clone()];
        if options.no_header {
            argv.push("-H".to_string());
        }
        if options.listening {
            argv.push("-l".to_string());
        }
        if options.numeric {
            argv.push("-n".to_string());
        }
        if options.tcp {
            argv.push("-t".to_string());
        }
        if options.udp {
            argv.push("-u".to_string());
        }
        if let Some(filter) = &options.filter {
            argv.push(filter.clone());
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

impl<P> SsClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn list(
        &self,
        options: &SsListOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_list_request(options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_ss_argv_with_flags_and_filter() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"LISTEN 0 128 127.0.0.1:18084 0.0.0.0:*\n", b"");
        let client = SsClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(10));

        let out = client
            .list(
                &SsListOptions {
                    no_header: true,
                    listening: true,
                    numeric: true,
                    tcp: true,
                    udp: false,
                    filter: Some("sport = :18084".into()),
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        assert!(out.stdout.contains("127.0.0.1:18084"));

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            reqs[0].argv,
            vec!["ss", "-H", "-l", "-n", "-t", "sport = :18084"]
        );
    }

    #[test]
    fn rejects_empty_filter_purely() {
        let mem = MemoryProcessClient::new();
        let client = SsClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.list(
                &SsListOptions {
                    filter: Some("   ".into()),
                    ..SsListOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
