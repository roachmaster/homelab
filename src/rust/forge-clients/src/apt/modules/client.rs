//! Bounded `AptClient<P>` (`apt-get`, `dpkg-query`) over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_flag_safe_token,
    validate_non_empty_arg, validate_program, validate_tool_bounds, BoundedText,
    DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

pub const DEFAULT_APT_GET_PROGRAM: &str = "apt-get";
pub const DEFAULT_DPKG_QUERY_PROGRAM: &str = "dpkg-query";

/// Execution policy for `AptClient` (`apt-get` and `dpkg-query`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AptPolicy {
    pub apt_get_program: String,
    pub dpkg_query_program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for AptPolicy {
    fn default() -> Self {
        Self {
            apt_get_program: DEFAULT_APT_GET_PROGRAM.to_string(),
            dpkg_query_program: DEFAULT_DPKG_QUERY_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl AptPolicy {
    pub fn with_apt_get_program(mut self, program: impl Into<String>) -> Self {
        self.apt_get_program = program.into();
        self
    }

    pub fn with_dpkg_query_program(mut self, program: impl Into<String>) -> Self {
        self.dpkg_query_program = program.into();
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
        validate_program("apt.policy.apt_get_program", &self.apt_get_program)?;
        validate_program("apt.policy.dpkg_query_program", &self.dpkg_query_program)?;
        validate_tool_bounds(
            "apt",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed options for `apt-get update`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AptUpdateOptions {
    pub extra_args: Vec<String>,
}

/// Typed options for `apt-get install`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AptInstallOptions {
    pub packages: Vec<String>,
    pub assume_yes: bool,
    pub no_install_recommends: bool,
    pub extra_args: Vec<String>,
}

/// Typed options for `dpkg-query -W`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DpkgQueryOptions {
    pub package: String,
    pub format: Option<String>,
    pub extra_args: Vec<String>,
}

/// Bounded `apt` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct AptClient<P = SystemProcessClient> {
    client: P,
    policy: AptPolicy,
}

impl Default for AptClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), AptPolicy::default())
    }
}

impl AptClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: AptPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> AptClient<P> {
    pub fn new(client: P, policy: AptPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, AptPolicy::default())
    }

    pub fn policy(&self) -> &AptPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_update_request(
        &self,
        options: &AptUpdateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_extra_args("apt.update.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.apt_get_program.clone(), "update".to_string()];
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

    pub fn build_install_request(
        &self,
        options: &AptInstallOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if options.packages.is_empty() {
            return Err(ProcessError::InvalidRequest(
                "apt.install.packages must contain at least one package".into(),
            ));
        }
        for pkg in &options.packages {
            validate_flag_safe_token("apt.install.package", pkg)?;
        }
        validate_extra_args("apt.install.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.apt_get_program.clone(), "install".to_string()];
        if options.assume_yes {
            argv.push("-y".to_string());
        }
        if options.no_install_recommends {
            argv.push("--no-install-recommends".to_string());
        }
        argv.extend(options.packages.iter().cloned());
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

    pub fn build_dpkg_query_request(
        &self,
        options: &DpkgQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("apt.dpkg_query.package", &options.package)?;
        if let Some(fmt) = &options.format {
            validate_non_empty_arg("apt.dpkg_query.format", fmt)?;
        }
        validate_extra_args("apt.dpkg_query.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.dpkg_query_program.clone(), "-W".to_string()];
        if let Some(fmt) = &options.format {
            argv.push("-f".to_string());
            argv.push(fmt.clone());
        }
        argv.push(options.package.clone());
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

impl<P> AptClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn update(
        &self,
        options: &AptUpdateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_update_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn install(
        &self,
        options: &AptInstallOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_install_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn dpkg_query(
        &self,
        options: &DpkgQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_dpkg_query_request(options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_apt_get_and_dpkg_query_argv() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"", b"");
        mem.push_exit(0, b"", b"");
        mem.push_exit(0, b"2.492", b"");
        let client = AptClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(120));

        client
            .update(&AptUpdateOptions::default(), timeout)
            .unwrap();
        client
            .install(
                &AptInstallOptions {
                    packages: vec!["fontconfig".into(), "jenkins".into()],
                    assume_yes: true,
                    no_install_recommends: true,
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        let pkg = client
            .dpkg_query(
                &DpkgQueryOptions {
                    package: "jenkins".into(),
                    format: Some("${Version}".into()),
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        assert_eq!(pkg.stdout, "2.492");

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].argv, vec!["apt-get", "update"]);
        assert_eq!(
            reqs[1].argv,
            vec![
                "apt-get",
                "install",
                "-y",
                "--no-install-recommends",
                "fontconfig",
                "jenkins",
            ]
        );
        assert_eq!(
            reqs[2].argv,
            vec!["dpkg-query", "-W", "-f", "${Version}", "jenkins"]
        );
    }

    #[test]
    fn rejects_empty_install_packages_or_empty_dpkg_package_purely() {
        let mem = MemoryProcessClient::new();
        let client = AptClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.install(&AptInstallOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.dpkg_query(&DpkgQueryOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
