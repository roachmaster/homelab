//! Bounded `SystemdClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_flag_safe_token,
    validate_program, validate_tool_bounds, BoundedText, DEFAULT_TOOL_MAX_STDERR,
    DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

pub const DEFAULT_SYSTEMCTL_PROGRAM: &str = "systemctl";
pub const DEFAULT_JOURNALCTL_PROGRAM: &str = "journalctl";

/// Execution policy for `SystemdClient` (`systemctl` and `journalctl`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemdPolicy {
    pub systemctl_program: String,
    pub journalctl_program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for SystemdPolicy {
    fn default() -> Self {
        Self {
            systemctl_program: DEFAULT_SYSTEMCTL_PROGRAM.to_string(),
            journalctl_program: DEFAULT_JOURNALCTL_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl SystemdPolicy {
    pub fn with_systemctl_program(mut self, program: impl Into<String>) -> Self {
        self.systemctl_program = program.into();
        self
    }

    pub fn with_journalctl_program(mut self, program: impl Into<String>) -> Self {
        self.journalctl_program = program.into();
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
        validate_program("systemd.policy.systemctl_program", &self.systemctl_program)?;
        validate_program(
            "systemd.policy.journalctl_program",
            &self.journalctl_program,
        )?;
        validate_tool_bounds(
            "systemd",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Target systemd manager scope (`system` vs `--user`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SystemdScope {
    #[default]
    System,
    User,
}

/// Typed options for `systemctl` unit operations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemctlOptions {
    pub unit: String,
    pub scope: SystemdScope,
    pub extra_args: Vec<String>,
}

impl SystemctlOptions {
    pub fn system(unit: impl Into<String>) -> Self {
        Self {
            unit: unit.into(),
            scope: SystemdScope::System,
            extra_args: Vec::new(),
        }
    }

    pub fn user(unit: impl Into<String>) -> Self {
        Self {
            unit: unit.into(),
            scope: SystemdScope::User,
            extra_args: Vec::new(),
        }
    }
}

/// Typed options for bounded `journalctl` unit reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalctlOptions {
    pub unit: String,
    pub scope: SystemdScope,
    pub max_lines: u32,
    pub no_pager: bool,
    pub extra_args: Vec<String>,
}

impl JournalctlOptions {
    pub fn new(unit: impl Into<String>, max_lines: u32) -> Self {
        Self {
            unit: unit.into(),
            scope: SystemdScope::System,
            max_lines,
            no_pager: true,
            extra_args: Vec::new(),
        }
    }
}

/// Bounded `systemd` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct SystemdClient<P = SystemProcessClient> {
    client: P,
    policy: SystemdPolicy,
}

impl Default for SystemdClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), SystemdPolicy::default())
    }
}

impl SystemdClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: SystemdPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> SystemdClient<P> {
    pub fn new(client: P, policy: SystemdPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, SystemdPolicy::default())
    }

    pub fn policy(&self) -> &SystemdPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_systemctl_request(
        &self,
        verb: &str,
        options: &SystemctlOptions,
        no_pager: bool,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("systemd.unit", &options.unit)?;
        validate_extra_args("systemd.systemctl.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.systemctl_program.clone());
        if matches!(options.scope, SystemdScope::User) {
            argv.push("--user".to_string());
        }
        argv.push(verb.to_string());
        if no_pager {
            argv.push("--no-pager".to_string());
        }
        argv.push(options.unit.clone());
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

    pub fn build_journalctl_request(
        &self,
        options: &JournalctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("systemd.journalctl.unit", &options.unit)?;
        if options.max_lines == 0 {
            return Err(ProcessError::InvalidRequest(
                "systemd.journalctl.max_lines must be greater than zero".into(),
            ));
        }
        validate_extra_args("systemd.journalctl.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.journalctl_program.clone());
        if matches!(options.scope, SystemdScope::User) {
            argv.push("--user".to_string());
        }
        argv.push("--unit".to_string());
        argv.push(options.unit.clone());
        argv.push("-n".to_string());
        argv.push(options.max_lines.to_string());
        if options.no_pager {
            argv.push("--no-pager".to_string());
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

impl<P> SystemdClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn start(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_systemctl_request("start", options, false, timeout)?;
        self.client.execute(req)
    }

    pub fn stop(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_systemctl_request("stop", options, false, timeout)?;
        self.client.execute(req)
    }

    pub fn restart(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_systemctl_request("restart", options, false, timeout)?;
        self.client.execute(req)
    }

    pub fn is_active(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_systemctl_request("is-active", options, false, timeout)?;
        self.client.execute(req)
    }

    pub fn is_enabled(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_systemctl_request("is-enabled", options, false, timeout)?;
        self.client.execute(req)
    }

    pub fn status(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_systemctl_request("status", options, true, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }

    pub fn journalctl(
        &self,
        options: &JournalctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_journalctl_request(options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }
}

#[cfg(test)]
#[path = "client_test.rs"]
mod tests;
