//! Bounded `TrunkClient<P>` over `forge-clients::process`.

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

/// Default `trunk` executable name resolved by the process host.
pub const DEFAULT_TRUNK_PROGRAM: &str = "trunk";

/// Execution policy for `TrunkClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrunkPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for TrunkPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_TRUNK_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl TrunkPolicy {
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
        validate_program("trunk.policy.program", &self.program)?;
        validate_tool_bounds(
            "trunk",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `trunk build`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrunkBuildOptions {
    pub cwd: Option<PathBuf>,
    pub dist_dir: Option<PathBuf>,
    pub release: bool,
    pub manifest_path: Option<PathBuf>,
    pub extra_args: Vec<String>,
}

/// Bounded `trunk` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct TrunkClient<P = SystemProcessClient> {
    client: P,
    policy: TrunkPolicy,
}

impl Default for TrunkClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), TrunkPolicy::default())
    }
}

impl TrunkClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: TrunkPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> TrunkClient<P> {
    pub fn new(client: P, policy: TrunkPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, TrunkPolicy::default())
    }

    pub fn policy(&self) -> &TrunkPolicy {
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

    pub fn build_build_request(
        &self,
        options: &TrunkBuildOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if let Some(cwd) = &options.cwd {
            validate_non_empty_path("trunk.cwd", cwd)?;
        }
        if let Some(dist_dir) = &options.dist_dir {
            validate_non_empty_path("trunk.dist_dir", dist_dir)?;
        }
        if let Some(manifest) = &options.manifest_path {
            validate_non_empty_path("trunk.manifest_path", manifest)?;
        }
        validate_extra_args("trunk.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.program.clone());
        argv.push("build".to_string());
        if let Some(dist_dir) = &options.dist_dir {
            argv.push("--dist".to_string());
            argv.push(dist_dir.to_string_lossy().into_owned());
        }
        if options.release {
            argv.push("--release".to_string());
        }
        if let Some(manifest) = &options.manifest_path {
            argv.push("--manifest-path".to_string());
            argv.push(manifest.to_string_lossy().into_owned());
        }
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
}

impl<P> TrunkClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_request(timeout);
        self.client.execute(req)
    }

    pub fn build(
        &self,
        options: &TrunkBuildOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_build_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_trunk_argv_for_version_and_build() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"trunk 0.21.4\n", b"");
        mem.push_exit(0, b"dist ready\n", b"");
        let client = TrunkClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(120));

        client.version(timeout).unwrap();
        client
            .build(
                &TrunkBuildOptions {
                    cwd: Some(PathBuf::from("/workspace/ui")),
                    dist_dir: Some(PathBuf::from("pkg/dist")),
                    release: true,
                    manifest_path: Some(PathBuf::from("Cargo.toml")),
                    extra_args: vec!["--offline".into()],
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].argv, vec!["trunk", "--version"]);
        assert_eq!(
            reqs[1].argv,
            vec![
                "trunk",
                "build",
                "--dist",
                "pkg/dist",
                "--release",
                "--manifest-path",
                "Cargo.toml",
                "--offline",
            ]
        );
        assert_eq!(reqs[1].cwd, Some(PathBuf::from("/workspace/ui")));
    }

    #[test]
    fn rejects_empty_dist_dir_purely() {
        let mem = MemoryProcessClient::new();
        let client = TrunkClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.build(
                &TrunkBuildOptions {
                    dist_dir: Some(PathBuf::new()),
                    ..TrunkBuildOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
