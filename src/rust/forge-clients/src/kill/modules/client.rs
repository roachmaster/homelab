//! Bounded `KillClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_program, validate_tool_bounds,
    DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

/// Default `kill` executable name resolved by the process host.
pub const DEFAULT_KILL_PROGRAM: &str = "kill";

/// Execution policy for `KillClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KillPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for KillPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_KILL_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl KillPolicy {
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
        validate_program("kill.policy.program", &self.program)?;
        validate_tool_bounds(
            "kill",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed POSIX signal variants supported by [`KillClient`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
    Int,
    Hup,
    Usr1,
    Usr2,
}

impl Signal {
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Term => "TERM",
            Self::Kill => "KILL",
            Self::Int => "INT",
            Self::Hup => "HUP",
            Self::Usr1 => "USR1",
            Self::Usr2 => "USR2",
        }
    }
}

/// Bounded `kill` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct KillClient<P = SystemProcessClient> {
    client: P,
    policy: KillPolicy,
}

impl Default for KillClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), KillPolicy::default())
    }
}

impl KillClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: KillPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> KillClient<P> {
    pub fn new(client: P, policy: KillPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, KillPolicy::default())
    }

    pub fn policy(&self) -> &KillPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_send_request(
        &self,
        pid: u32,
        signal: Signal,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if pid == 0 {
            return Err(ProcessError::InvalidRequest(
                "kill.pid must be greater than zero".into(),
            ));
        }

        let argv = vec![
            self.policy.program.clone(),
            "-s".to_string(),
            signal.as_name().to_string(),
            "--".to_string(),
            pid.to_string(),
        ];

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

    pub fn build_probe_request(
        &self,
        pid: u32,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if pid == 0 {
            return Err(ProcessError::InvalidRequest(
                "kill.pid must be greater than zero".into(),
            ));
        }

        let argv = vec![
            self.policy.program.clone(),
            "-0".to_string(),
            "--".to_string(),
            pid.to_string(),
        ];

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

impl<P> KillClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn send(
        &self,
        pid: u32,
        signal: Signal,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_send_request(pid, signal, timeout)?;
        self.client.execute(req)
    }

    /// Probe whether `pid` is alive via signal `0` (`kill -0 -- <pid>`).
    pub fn probe(&self, pid: u32, timeout: TimeoutPolicy) -> Result<bool, ProcessError> {
        let req = self.build_probe_request(pid, timeout)?;
        self.client
            .execute(req)
            .map(|response| response.status.success())
    }
}

#[cfg(test)]
#[path = "client_test.rs"]
mod tests;
