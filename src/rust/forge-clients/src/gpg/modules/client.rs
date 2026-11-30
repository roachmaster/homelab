//! Bounded `GpgClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_non_empty_path,
    validate_program, validate_tool_bounds, BoundedText, DEFAULT_TOOL_MAX_STDERR,
    DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

pub const DEFAULT_GPG_PROGRAM: &str = "gpg";

/// Execution policy for `GpgClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpgPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for GpgPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_GPG_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl GpgPolicy {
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
        validate_program("gpg.policy.program", &self.program)?;
        validate_tool_bounds(
            "gpg",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `gpg --batch --show-keys`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpgShowKeysOptions {
    pub key_path: PathBuf,
    pub with_colons: bool,
    pub extra_args: Vec<String>,
}

/// Bounded `gpg` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct GpgClient<P = SystemProcessClient> {
    client: P,
    policy: GpgPolicy,
}

impl Default for GpgClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), GpgPolicy::default())
    }
}

impl GpgClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: GpgPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> GpgClient<P> {
    pub fn new(client: P, policy: GpgPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, GpgPolicy::default())
    }

    pub fn policy(&self) -> &GpgPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_show_keys_request(
        &self,
        options: &GpgShowKeysOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("gpg.show_keys.key_path", &options.key_path)?;
        validate_extra_args("gpg.show_keys.extra_args", &options.extra_args)?;

        let mut argv = vec![
            self.policy.program.clone(),
            "--batch".to_string(),
            "--show-keys".to_string(),
        ];
        if options.with_colons {
            argv.push("--with-colons".to_string());
        }
        argv.push(options.key_path.to_string_lossy().into_owned());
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
}

impl<P> GpgClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn show_keys(
        &self,
        options: &GpgShowKeysOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_show_keys_request(options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }

    pub fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_request(timeout);
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_gpg_argv_for_show_keys_and_version() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"fpr:::::::::ABCD:\n", b"");
        mem.push_exit(0, b"gpg (GnuPG) 2.4.4\n", b"");
        let client = GpgClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(15));

        let keys = client
            .show_keys(
                &GpgShowKeysOptions {
                    key_path: PathBuf::from("/etc/apt/keyrings/jenkins-keyring.asc"),
                    with_colons: true,
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        assert!(keys.stdout.contains("fpr:"));
        client.version(timeout).unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(
            reqs[0].argv,
            vec![
                "gpg",
                "--batch",
                "--show-keys",
                "--with-colons",
                "/etc/apt/keyrings/jenkins-keyring.asc",
            ]
        );
        assert_eq!(reqs[1].argv, vec!["gpg", "--version"]);
    }

    #[test]
    fn rejects_empty_key_path_purely() {
        let mem = MemoryProcessClient::new();
        let client = GpgClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.show_keys(&GpgShowKeysOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
