//! Bounded `FifoClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_non_empty_path, validate_program,
    validate_tool_bounds, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

/// Default `mkfifo` executable name resolved by the process host.
pub const DEFAULT_FIFO_PROGRAM: &str = "mkfifo";

/// Execution policy for `FifoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FifoPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for FifoPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_FIFO_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl FifoPolicy {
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
        validate_program("fifo.policy.program", &self.program)?;
        validate_tool_bounds(
            "fifo",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `mkfifo [-m <octal_mode>] -- <path>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FifoCreateOptions {
    pub path: PathBuf,
    pub mode: Option<u32>,
}

fn format_octal_mode(mode: u32) -> Result<String, ProcessError> {
    if mode > 0o7777 {
        return Err(ProcessError::InvalidRequest(
            "fifo.mode must not exceed 0o7777".into(),
        ));
    }
    const DIGITS: [u8; 8] = *b"01234567";
    let d3 = DIGITS[((mode >> 9) & 7) as usize];
    let d2 = DIGITS[((mode >> 6) & 7) as usize];
    let d1 = DIGITS[((mode >> 3) & 7) as usize];
    let d0 = DIGITS[(mode & 7) as usize];
    Ok(String::from_utf8(vec![d3, d2, d1, d0]).unwrap_or_default())
}

/// Bounded `mkfifo` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct FifoClient<P = SystemProcessClient> {
    client: P,
    policy: FifoPolicy,
}

impl Default for FifoClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), FifoPolicy::default())
    }
}

impl FifoClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: FifoPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> FifoClient<P> {
    pub fn new(client: P, policy: FifoPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, FifoPolicy::default())
    }

    pub fn policy(&self) -> &FifoPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_create_request(
        &self,
        options: &FifoCreateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("fifo.path", &options.path)?;

        let mut argv = vec![self.policy.program.clone()];
        if let Some(mode) = options.mode {
            argv.push("-m".to_string());
            argv.push(format_octal_mode(mode)?);
        }
        argv.push("--".to_string());
        argv.push(options.path.to_string_lossy().into_owned());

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

impl<P> FifoClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn create(
        &self,
        options: &FifoCreateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_create_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_mkfifo_argv_with_and_without_mode() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"", b"");
        mem.push_exit(0, b"", b"");
        let client = FifoClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        client
            .create(
                &FifoCreateOptions {
                    path: PathBuf::from("/tmp/forge.pipe"),
                    mode: Some(0o600),
                },
                timeout,
            )
            .unwrap();
        client
            .create(
                &FifoCreateOptions {
                    path: PathBuf::from("/tmp/default.pipe"),
                    mode: None,
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(
            reqs[0].argv,
            vec!["mkfifo", "-m", "0600", "--", "/tmp/forge.pipe"]
        );
        assert_eq!(reqs[1].argv, vec!["mkfifo", "--", "/tmp/default.pipe"]);
    }

    #[test]
    fn rejects_empty_path_or_out_of_range_mode_purely() {
        let mem = MemoryProcessClient::new();
        let client = FifoClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.create(&FifoCreateOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.create(
                &FifoCreateOptions {
                    path: PathBuf::from("/tmp/p"),
                    mode: Some(0o10000),
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
