//! Bounded `ProcpsClient<P>` (`pgrep`, `pkill`) over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_non_empty_arg,
    validate_program, validate_tool_bounds, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

pub const DEFAULT_PGREP_PROGRAM: &str = "pgrep";
pub const DEFAULT_PKILL_PROGRAM: &str = "pkill";

/// Execution policy for `ProcpsClient` (`pgrep` and `pkill`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcpsPolicy {
    pub pgrep_program: String,
    pub pkill_program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for ProcpsPolicy {
    fn default() -> Self {
        Self {
            pgrep_program: DEFAULT_PGREP_PROGRAM.to_string(),
            pkill_program: DEFAULT_PKILL_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl ProcpsPolicy {
    pub fn with_pgrep_program(mut self, program: impl Into<String>) -> Self {
        self.pgrep_program = program.into();
        self
    }

    pub fn with_pkill_program(mut self, program: impl Into<String>) -> Self {
        self.pkill_program = program.into();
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
        validate_program("procps.policy.pgrep_program", &self.pgrep_program)?;
        validate_program("procps.policy.pkill_program", &self.pkill_program)?;
        validate_tool_bounds(
            "procps",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Signal flag passed to `pkill` (for example `-KILL`, `-TERM`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcpsSignal {
    Term,
    Kill,
    Int,
    Hup,
    Usr1,
    Usr2,
}

impl ProcpsSignal {
    fn as_flag(self) -> &'static str {
        match self {
            Self::Term => "-TERM",
            Self::Kill => "-KILL",
            Self::Int => "-INT",
            Self::Hup => "-HUP",
            Self::Usr1 => "-USR1",
            Self::Usr2 => "-USR2",
        }
    }
}

/// Typed options for `pgrep`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PgrepOptions {
    pub uid: Option<u32>,
    pub full: bool,
    pub pattern: Option<String>,
    pub extra_args: Vec<String>,
}

/// Typed options for `pkill`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PkillOptions {
    pub signal: Option<ProcpsSignal>,
    pub uid: Option<u32>,
    pub full: bool,
    pub pattern: Option<String>,
    pub extra_args: Vec<String>,
}

/// Bounded `pgrep`/`pkill` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct ProcpsClient<P = SystemProcessClient> {
    client: P,
    policy: ProcpsPolicy,
}

impl Default for ProcpsClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), ProcpsPolicy::default())
    }
}

impl ProcpsClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: ProcpsPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> ProcpsClient<P> {
    pub fn new(client: P, policy: ProcpsPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, ProcpsPolicy::default())
    }

    pub fn policy(&self) -> &ProcpsPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_pgrep_request(
        &self,
        options: &PgrepOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if options.uid.is_none() && options.pattern.is_none() {
            return Err(ProcessError::InvalidRequest(
                "procps.pgrep requires uid or pattern".into(),
            ));
        }
        if let Some(pat) = &options.pattern {
            validate_non_empty_arg("procps.pgrep.pattern", pat)?;
        }
        validate_extra_args("procps.pgrep.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.pgrep_program.clone()];
        if let Some(uid) = options.uid {
            argv.push("-u".to_string());
            argv.push(uid.to_string());
        }
        if options.full {
            argv.push("-f".to_string());
        }
        if let Some(pat) = &options.pattern {
            argv.push(pat.clone());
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

    pub fn build_pkill_request(
        &self,
        options: &PkillOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if options.uid == Some(0) {
            return Err(ProcessError::InvalidRequest(
                "procps.pkill refuses uid 0".into(),
            ));
        }
        if options.uid.is_none() && options.pattern.is_none() {
            return Err(ProcessError::InvalidRequest(
                "procps.pkill requires uid or pattern".into(),
            ));
        }
        if let Some(pat) = &options.pattern {
            validate_non_empty_arg("procps.pkill.pattern", pat)?;
        }
        validate_extra_args("procps.pkill.extra_args", &options.extra_args)?;

        let mut argv = vec![self.policy.pkill_program.clone()];
        if let Some(sig) = options.signal {
            argv.push(sig.as_flag().to_string());
        }
        if let Some(uid) = options.uid {
            argv.push("-u".to_string());
            argv.push(uid.to_string());
        }
        if options.full {
            argv.push("-f".to_string());
        }
        if let Some(pat) = &options.pattern {
            argv.push(pat.clone());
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

impl<P> ProcpsClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn pgrep(
        &self,
        options: &PgrepOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_pgrep_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn pkill(
        &self,
        options: &PkillOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_pkill_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_pgrep_and_pkill_argv() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"123\n", b"");
        mem.push_exit(0, b"", b"");
        let client = ProcpsClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(10));

        client
            .pgrep(
                &PgrepOptions {
                    uid: Some(1001),
                    full: false,
                    pattern: None,
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        client
            .pkill(
                &PkillOptions {
                    signal: Some(ProcpsSignal::Kill),
                    uid: Some(1001),
                    full: true,
                    pattern: Some("forge-worker".into()),
                    extra_args: vec!["--exact".into()],
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].argv, vec!["pgrep", "-u", "1001"]);
        assert_eq!(
            reqs[1].argv,
            vec![
                "pkill",
                "-KILL",
                "-u",
                "1001",
                "-f",
                "forge-worker",
                "--exact",
            ]
        );
    }

    #[test]
    fn rejects_empty_selector_or_root_pkill_purely() {
        let mem = MemoryProcessClient::new();
        let client = ProcpsClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.pgrep(&PgrepOptions::default(), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.pkill(
                &PkillOptions {
                    uid: Some(0),
                    ..PkillOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
