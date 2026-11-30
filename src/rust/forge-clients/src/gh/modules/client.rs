//! Bounded `GhClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    StdinPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, build_bounded_request_with_stdin, default_tool_teardown,
    validate_extra_args, validate_flag_safe_token, validate_non_empty_arg, validate_program,
    validate_tool_bounds, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

/// Default `gh` executable name resolved by the process host.
pub const DEFAULT_GH_PROGRAM: &str = "gh";

/// Execution policy for `GhClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for GhPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_GH_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl GhPolicy {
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
        validate_program("gh.policy.program", &self.program)?;
        validate_tool_bounds(
            "gh",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// HTTP method passed to `gh api --method`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhHttpMethod {
    Get,
    Post,
    Patch,
    Put,
    Delete,
}

impl GhHttpMethod {
    fn as_flag(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// Typed options for `gh api`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GhApiOptions {
    pub endpoint: String,
    pub hostname: Option<String>,
    pub method: Option<GhHttpMethod>,
    pub headers: Vec<String>,
    pub jq: Option<String>,
    pub stdin_body: Option<Vec<u8>>,
    pub extra_args: Vec<String>,
}

/// Bounded `gh` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct GhClient<P = SystemProcessClient> {
    client: P,
    policy: GhPolicy,
}

impl Default for GhClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), GhPolicy::default())
    }
}

impl GhClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: GhPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> GhClient<P> {
    pub fn new(client: P, policy: GhPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, GhPolicy::default())
    }

    pub fn policy(&self) -> &GhPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_api_request(
        &self,
        options: &GhApiOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("gh.api.endpoint", &options.endpoint)?;
        if let Some(host) = &options.hostname {
            validate_flag_safe_token("gh.api.hostname", host)?;
        }
        for header in &options.headers {
            validate_non_empty_arg("gh.api.headers", header)?;
        }
        if let Some(jq) = &options.jq {
            validate_non_empty_arg("gh.api.jq", jq)?;
        }
        validate_extra_args("gh.api.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.program.clone(), "api".to_string()];
        if let Some(host) = &options.hostname {
            argv.push("--hostname".to_string());
            argv.push(host.clone());
        }
        if let Some(method) = options.method {
            argv.push("--method".to_string());
            argv.push(method.as_flag().to_string());
        }
        for header in &options.headers {
            argv.push("--header".to_string());
            argv.push(header.clone());
        }
        if let Some(jq) = &options.jq {
            argv.push("--jq".to_string());
            argv.push(jq.clone());
        }
        argv.push(options.endpoint.clone());
        let stdin = match &options.stdin_body {
            Some(body) => {
                argv.push("--input".to_string());
                argv.push("-".to_string());
                StdinPolicy::Bytes(body.clone())
            }
            None => StdinPolicy::Null,
        };
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request_with_stdin(
            argv,
            None,
            self.policy.env.clone(),
            stdin,
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_auth_setup_git_request(&self, timeout: TimeoutPolicy) -> ProcessRequest {
        build_bounded_request(
            vec![
                self.policy.program.clone(),
                "auth".to_string(),
                "setup-git".to_string(),
            ],
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        )
    }

    pub fn build_auth_status_request(&self, timeout: TimeoutPolicy) -> ProcessRequest {
        build_bounded_request(
            vec![
                self.policy.program.clone(),
                "auth".to_string(),
                "status".to_string(),
            ],
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        )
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

impl<P> GhClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn api(
        &self,
        options: &GhApiOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_api_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn auth_setup_git(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_auth_setup_git_request(timeout);
        self.client.execute(req)
    }

    pub fn auth_status(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_auth_status_request(timeout);
        self.client.execute(req)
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
    fn builds_exact_gh_argv_and_stdin_for_api_auth_and_version() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"{\"id\":1}\n", b"");
        mem.push_exit(0, b"", b"");
        mem.push_exit(0, b"Logged in\n", b"");
        mem.push_exit(0, b"gh version 2.65.0\n", b"");

        let client = GhClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));

        client
            .api(
                &GhApiOptions {
                    endpoint: "repos/roachmaster/homelab/pulls".into(),
                    hostname: Some("github.com".into()),
                    method: Some(GhHttpMethod::Post),
                    headers: vec!["Accept: application/vnd.github+json".into()],
                    jq: Some(".id".into()),
                    stdin_body: Some(b"{\"title\":\"test\"}".to_vec()),
                    extra_args: vec!["--silent".into()],
                },
                timeout,
            )
            .unwrap();
        client.auth_setup_git(timeout).unwrap();
        client.auth_status(timeout).unwrap();
        client.version(timeout).unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 4);
        assert_eq!(
            reqs[0].argv,
            vec![
                "gh",
                "api",
                "--hostname",
                "github.com",
                "--method",
                "POST",
                "--header",
                "Accept: application/vnd.github+json",
                "--jq",
                ".id",
                "repos/roachmaster/homelab/pulls",
                "--input",
                "-",
                "--silent",
            ]
        );
        assert_eq!(
            reqs[0].stdin,
            StdinPolicy::Bytes(b"{\"title\":\"test\"}".to_vec())
        );
        assert_eq!(reqs[1].argv, vec!["gh", "auth", "setup-git"]);
        assert_eq!(reqs[2].argv, vec!["gh", "auth", "status"]);
        assert_eq!(reqs[3].argv, vec!["gh", "--version"]);
    }

    #[test]
    fn rejects_empty_endpoint_or_header_purely() {
        let mem = MemoryProcessClient::new();
        let client = GhClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.api(&GhApiOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.api(
                &GhApiOptions {
                    endpoint: "user".into(),
                    headers: vec!["   ".into()],
                    ..GhApiOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
