//! Bounded `RcloneClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_flag_safe_token,
    validate_non_empty_path, validate_program, validate_tool_bounds, BoundedText,
    DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

pub const DEFAULT_RCLONE_PROGRAM: &str = "rclone";

/// Execution policy for `RcloneClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RclonePolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for RclonePolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_RCLONE_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl RclonePolicy {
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
        validate_program("rclone.policy.program", &self.program)?;
        validate_tool_bounds(
            "rclone",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed source/destination location for `rclone` operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RcloneLocation {
    Local(PathBuf),
    Remote { remote: String, path: String },
}

impl RcloneLocation {
    pub fn remote(remote: impl Into<String>, path: impl Into<String>) -> Self {
        Self::Remote {
            remote: remote.into(),
            path: path.into(),
        }
    }
}

/// Shared typed options for `rclone` commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RcloneCommonOptions {
    pub config_path: Option<PathBuf>,
    pub drive_root_folder_id: Option<String>,
    pub dry_run: bool,
    pub extra_args: Vec<String>,
}

/// Typed options for two-operand `rclone` commands (`copy`, `sync`, `check`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcloneTransferOptions {
    pub source: RcloneLocation,
    pub destination: RcloneLocation,
    pub common: RcloneCommonOptions,
}

/// Typed options for single-target `rclone` commands (`ls`, `size`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcloneTargetOptions {
    pub target: RcloneLocation,
    pub common: RcloneCommonOptions,
}

fn render_location(field: &str, location: &RcloneLocation) -> Result<String, ProcessError> {
    match location {
        RcloneLocation::Local(path) => {
            validate_non_empty_path(field, path)?;
            Ok(path.to_string_lossy().into_owned())
        }
        RcloneLocation::Remote { remote, path } => {
            validate_flag_safe_token(field, remote)?;
            if remote.contains(':') {
                return Err(ProcessError::InvalidRequest(format!(
                    "{field} remote name must not contain ':'"
                )));
            }
            if path.contains('\0') {
                return Err(ProcessError::InvalidRequest(format!(
                    "{field} remote path must not contain NUL bytes"
                )));
            }
            let mut rendered = String::with_capacity(remote.len() + 1 + path.len());
            rendered.push_str(remote);
            rendered.push(':');
            rendered.push_str(path);
            Ok(rendered)
        }
    }
}

fn validate_and_push_common(
    argv: &mut Vec<String>,
    common: &RcloneCommonOptions,
) -> Result<(), ProcessError> {
    if let Some(cfg) = &common.config_path {
        validate_non_empty_path("rclone.config_path", cfg)?;
    }
    if let Some(root_id) = &common.drive_root_folder_id {
        validate_flag_safe_token("rclone.drive_root_folder_id", root_id)?;
    }
    validate_extra_args("rclone.extra_args", &common.extra_args)?;

    if let Some(cfg) = &common.config_path {
        argv.push("--config".to_string());
        argv.push(cfg.to_string_lossy().into_owned());
    }
    if let Some(root_id) = &common.drive_root_folder_id {
        argv.push("--drive-root-folder-id".to_string());
        argv.push(root_id.clone());
    }
    if common.dry_run {
        argv.push("--dry-run".to_string());
    }
    Ok(())
}

/// Bounded `rclone` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct RcloneClient<P = SystemProcessClient> {
    client: P,
    policy: RclonePolicy,
}

impl Default for RcloneClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), RclonePolicy::default())
    }
}

impl RcloneClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: RclonePolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> RcloneClient<P> {
    pub fn new(client: P, policy: RclonePolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, RclonePolicy::default())
    }

    pub fn policy(&self) -> &RclonePolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_transfer_request(
        &self,
        verb: &str,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        let source = render_location("rclone.source", &options.source)?;
        let destination = render_location("rclone.destination", &options.destination)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        argv.push(verb.to_string());
        validate_and_push_common(&mut argv, &options.common)?;
        argv.push(source);
        argv.push(destination);
        argv.extend(options.common.extra_args.iter().cloned());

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

    pub fn build_target_request(
        &self,
        verb: &str,
        options: &RcloneTargetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        let target = render_location("rclone.target", &options.target)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        argv.push(verb.to_string());
        validate_and_push_common(&mut argv, &options.common)?;
        argv.push(target);
        argv.extend(options.common.extra_args.iter().cloned());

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

impl<P> RcloneClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn copy(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_transfer_request("copy", options, timeout)?;
        self.client.execute(req)
    }

    pub fn sync(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_transfer_request("sync", options, timeout)?;
        self.client.execute(req)
    }

    pub fn ls(
        &self,
        options: &RcloneTargetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_target_request("ls", options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }

    pub fn size(
        &self,
        options: &RcloneTargetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_target_request("size", options, timeout)?;
        self.client.execute(req)
    }

    pub fn check(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_transfer_request("check", options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
#[path = "client_test.rs"]
mod tests;
