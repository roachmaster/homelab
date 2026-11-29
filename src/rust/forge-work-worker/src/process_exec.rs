//! Bounded subprocess execution behind `forge_core::io_client::IoClient`.
//!
//! Unifies the worker's and publication crate's bounded subprocess calls
//! (`CommandGitRunner`, `SystemCommandPort`, `consumer_cache::git`,
//! and `ProcessObserverExecute`) behind a single typed
//! `IoClient` contract with an explicit `EnvPolicy`, optional stdin, and
//! captured stdout/stderr, plus an effect-free `forge_core::bootstrap`
//! registrar for host composition.

use crate::error::WorkerError;
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_process::{
    EnvPolicy as UniversalEnvPolicy, ProcessError, ProcessRequest as UniversalProcessRequest,
    ProcessResponse, StdinPolicy, StdioPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use std::collections::BTreeMap;
use std::time::Duration;

pub const PROCESS_EXEC_GROUP: &str = "forge.work_worker.process_exec";
pub const PROCESS_EXEC_BINDING: &str = "forge.work_worker.process_exec.client";

/// Explicit environment policy for a bounded subprocess invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvPolicy {
    /// Inherit the parent process environment unchanged.
    Inherit,
    /// Clear the environment, retain only allowlisted host keys, and set explicit overrides.
    Cleared {
        retain: Vec<String>,
        set: Vec<(String, String)>,
    },
}

/// Prepared request for one bounded subprocess execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRequest {
    pub argv: Vec<String>,
    pub timeout_seconds: u64,
    pub env: EnvPolicy,
    pub stdin: Option<Vec<u8>>,
}

impl ProcessRequest {
    pub fn inherited(argv: Vec<String>, timeout_seconds: u64) -> Self {
        Self {
            argv,
            timeout_seconds,
            env: EnvPolicy::Inherit,
            stdin: None,
        }
    }

    pub fn cleared(
        argv: Vec<String>,
        timeout_seconds: u64,
        retain: &[&str],
        set: &[(&str, &str)],
    ) -> Self {
        Self {
            argv,
            timeout_seconds,
            env: EnvPolicy::Cleared {
                retain: retain.iter().map(|key| (*key).to_string()).collect(),
                set: set
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect(),
            },
            stdin: None,
        }
    }

    pub fn with_stdin(mut self, input: Vec<u8>) -> Self {
        self.stdin = Some(input);
        self
    }
}

/// Captured exit status, stdout, and stderr bytes from a bounded subprocess execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Translate a worker `ProcessRequest` into a universal `forge_process::ProcessRequest`.
pub fn to_universal_request(request: ProcessRequest) -> UniversalProcessRequest {
    let env = match request.env {
        EnvPolicy::Inherit => UniversalEnvPolicy::Inherit,
        EnvPolicy::Cleared { retain, set } => UniversalEnvPolicy::Cleared {
            retain,
            set: set.into_iter().collect::<BTreeMap<_, _>>(),
        },
    };
    let stdin = match request.stdin {
        Some(bytes) => StdinPolicy::Bytes(bytes),
        None => StdinPolicy::Null,
    };
    UniversalProcessRequest {
        argv: request.argv,
        cwd: None,
        env,
        stdin,
        stdio: StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: None,
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(request.timeout_seconds.max(1))),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

/// Execute a worker `ProcessRequest` through any universal `forge-process` `IoClient`.
pub fn execute_with<C>(client: &C, request: ProcessRequest) -> Result<ProcessOutput, WorkerError>
where
    C: IoClient<
        Request = UniversalProcessRequest,
        Response = ProcessResponse,
        Error = ProcessError,
    >,
{
    if request.argv.first().is_none_or(|arg| arg.trim().is_empty()) {
        return Err(WorkerError::Protocol(
            "command argv must not be empty".to_string(),
        ));
    }
    let response = client
        .execute(to_universal_request(request))
        .map_err(|err| match err {
            ProcessError::TimedOut { .. } => {
                WorkerError::Protocol("command exceeded its time bound".to_string())
            }
            ProcessError::SpawnFailed { message, .. } => {
                WorkerError::Protocol(format!("command spawn failed: {message}"))
            }
            other => WorkerError::Protocol(other.to_string()),
        })?;
    Ok(ProcessOutput {
        exit_code: response.status.code().unwrap_or(-1),
        stdout: response.stdout,
        stderr: response.stderr,
    })
}

/// Concrete `IoClient` that executes bounded subprocesses through `forge-process`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessExec;

impl IoClient for SystemProcessExec {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        execute_with(&SystemProcessClient::default(), request)
    }
}

/// Factory for `SystemProcessExec`. Creation is explicit and side-effect-free.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessExecFactory;

impl Factory<SystemProcessExec> for ProcessExecFactory {
    type Error = WorkerError;

    fn create(&self) -> Result<SystemProcessExec, Self::Error> {
        Ok(SystemProcessExec)
    }
}

/// Stage the worker's process-exec `IoClient` factory into a `PreparedGroup`.
pub fn register_process_exec() -> Result<PreparedGroup<ProcessExecFactory>, WorkerError> {
    Ok(PreparedGroup::new(
        PROCESS_EXEC_GROUP,
        &[PROCESS_EXEC_BINDING],
        &[],
        ProcessExecFactory,
    )
    .expect("fixed process-exec group identifiers are valid"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports_runtime::{CommandPort, GitRunner, ProcessCommandPort, ProcessGitRunner};
    use forge_core::bootstrap::Registry;
    use forge_core::provider::{InstanceProvider, Singleton};
    use std::cell::RefCell;
    use std::path::Path;

    struct FakeProcessExec {
        captured: RefCell<Vec<ProcessRequest>>,
        response: RefCell<Result<ProcessOutput, WorkerError>>,
    }

    impl FakeProcessExec {
        fn returning(response: Result<ProcessOutput, WorkerError>) -> Self {
            Self {
                captured: RefCell::new(Vec::new()),
                response: RefCell::new(response),
            }
        }
    }

    impl IoClient for FakeProcessExec {
        type Request = ProcessRequest;
        type Response = ProcessOutput;
        type Error = WorkerError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            self.captured.borrow_mut().push(request);
            match &*self.response.borrow() {
                Ok(out) => Ok(out.clone()),
                Err(WorkerError::Protocol(msg)) => Err(WorkerError::Protocol(msg.clone())),
                Err(_) => Err(WorkerError::Protocol("fake failure".to_string())),
            }
        }
    }

    #[test]
    fn rejects_empty_argv_without_spawning() {
        let err = SystemProcessExec
            .execute(ProcessRequest::inherited(Vec::new(), 5))
            .unwrap_err();
        assert!(matches!(err, WorkerError::Protocol(_)));

        let err = SystemProcessExec
            .execute(ProcessRequest::inherited(vec![String::new()], 5))
            .unwrap_err();
        assert!(matches!(err, WorkerError::Protocol(_)));
    }

    #[test]
    fn executes_real_subprocess_with_stdin_and_captures_stdout_stderr() {
        let out = SystemProcessExec
            .execute(
                ProcessRequest::inherited(vec!["/bin/cat".into()], 5)
                    .with_stdin(b"forge-stdin".to_vec()),
            )
            .unwrap();
        assert_eq!(out.exit_code, 0);
        assert_eq!(out.stdout, b"forge-stdin");
        assert!(out.stderr.is_empty());

        let false_bin = if Path::new("/bin/false").exists() {
            "/bin/false"
        } else {
            "/usr/bin/false"
        };
        let failed = SystemProcessExec
            .execute(ProcessRequest::inherited(vec![false_bin.into()], 5))
            .unwrap();
        assert_ne!(failed.exit_code, 0);
    }

    #[test]
    fn cleared_env_policy_strips_unlisted_vars_and_sets_overrides() {
        let out = SystemProcessExec
            .execute(ProcessRequest::cleared(
                vec!["/usr/bin/env".into()],
                5,
                &[],
                &[("FORGE_EXEC_MARKER", "present")],
            ))
            .unwrap();
        assert_eq!(out.exit_code, 0);
        let env_text = String::from_utf8_lossy(&out.stdout);
        assert!(env_text.contains("FORGE_EXEC_MARKER=present"));
        assert!(!env_text.contains("HOME="));
    }

    #[test]
    fn kills_subprocess_when_timeout_expires() {
        let err = SystemProcessExec
            .execute(ProcessRequest::inherited(
                vec!["/bin/sleep".into(), "5".into()],
                1,
            ))
            .unwrap_err();
        match err {
            WorkerError::Protocol(msg) => assert!(msg.contains("time bound"), "got: {msg}"),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn registrar_stages_freezes_and_rejects_duplicates() {
        let reg = Registry::new()
            .register(register_process_exec().unwrap())
            .expect("first registration succeeds");
        let rejected = reg
            .register(register_process_exec().unwrap())
            .expect_err("duplicate binding rejected");
        assert_eq!(rejected.original().group_count(), 1);

        let frozen = rejected.into_parts().0.freeze().expect("freeze succeeds");
        let ((), factory) = frozen.into_factories();
        let provider = Singleton::new(factory.create().expect("factory creates client"));
        let client = provider.acquire().expect("provider acquires client");
        let out = client
            .execute(ProcessRequest::inherited(
                vec!["/bin/echo".into(), "wired".into()],
                5,
            ))
            .unwrap();
        assert_eq!(out.exit_code, 0);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "wired");
    }

    #[test]
    fn process_git_runner_builds_hardened_request_and_masks_failures() {
        let fake = FakeProcessExec::returning(Ok(ProcessOutput {
            exit_code: 0,
            stdout: b"abc123\n".to_vec(),
            stderr: Vec::new(),
        }));
        let mut runner = ProcessGitRunner::new(fake, 40);
        let out = runner
            .git(Path::new("/tmp/repo"), &["rev-parse", "HEAD"])
            .unwrap();
        assert_eq!(out, "abc123\n");

        let reqs = runner.client().captured.borrow();
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            reqs[0].argv,
            vec![
                "/usr/bin/git",
                "-c",
                "core.hooksPath=/dev/null",
                "-C",
                "/tmp/repo",
                "rev-parse",
                "HEAD",
            ]
        );
        assert_eq!(reqs[0].timeout_seconds, 40);
        match &reqs[0].env {
            EnvPolicy::Cleared { retain, set } => {
                assert!(retain.iter().any(|k| k == "PATH"));
                assert!(set.contains(&("GIT_CONFIG_NOSYSTEM".into(), "1".into())));
                assert!(set.contains(&("GIT_CONFIG_GLOBAL".into(), "/dev/null".into())));
                assert!(set.contains(&("GIT_TERMINAL_PROMPT".into(), "0".into())));
            }
            EnvPolicy::Inherit => panic!("git runner must clear environment"),
        }
        drop(reqs);

        let failing = FakeProcessExec::returning(Ok(ProcessOutput {
            exit_code: 128,
            stdout: Vec::new(),
            stderr: b"fatal: not a git repo\n".to_vec(),
        }));
        let mut failing_runner = ProcessGitRunner::new(failing, 40);
        let err = failing_runner
            .git(Path::new("/tmp/repo"), &["status"])
            .unwrap_err();
        assert!(format!("{err:?}").contains("approved repository or revision is unavailable"));
    }

    #[test]
    fn process_command_port_forwards_inherited_request() {
        let fake = FakeProcessExec::returning(Ok(ProcessOutput {
            exit_code: 0,
            stdout: b"ActiveState=inactive\n".to_vec(),
            stderr: Vec::new(),
        }));
        let mut port = ProcessCommandPort::new(fake);
        let argv = vec!["systemctl".into(), "show".into(), "unit.scope".into()];
        let (code, stdout) = port.run(&argv, 10).unwrap();
        assert_eq!(code, 0);
        assert_eq!(stdout, b"ActiveState=inactive\n");

        let reqs = port.client().captured.borrow();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].argv, argv);
        assert_eq!(reqs[0].timeout_seconds, 10);
        assert_eq!(reqs[0].env, EnvPolicy::Inherit);
    }

    #[test]
    fn execute_with_translates_worker_request_to_universal_process_request() {
        let double = forge_process::boot::memory::MemoryProcessClient::new();
        double.push_exit(0, b"ok", b"warn");
        double.push_timeout(Duration::from_secs(12), true);

        let req = ProcessRequest::cleared(
            vec!["/usr/bin/git".into(), "status".into()],
            12,
            &["PATH"],
            &[("GIT_TERMINAL_PROMPT", "0")],
        )
        .with_stdin(b"payload".to_vec());
        let out = execute_with(&double, req).unwrap();
        assert_eq!(out.exit_code, 0);
        assert_eq!(out.stdout, b"ok");
        assert_eq!(out.stderr, b"warn");

        let err = execute_with(
            &double,
            ProcessRequest::inherited(vec!["/bin/sleep".into(), "5".into()], 12),
        )
        .unwrap_err();
        assert!(matches!(err, WorkerError::Protocol(msg) if msg.contains("time bound")));

        let recorded = double.recorded_requests();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].argv, vec!["/usr/bin/git", "status"]);
        assert_eq!(recorded[0].stdin, StdinPolicy::Bytes(b"payload".to_vec()));
        assert_eq!(
            recorded[0].timeout,
            TimeoutPolicy::Bounded(Duration::from_secs(12))
        );
        assert_eq!(recorded[0].teardown, TeardownPolicy::KillChild);
        assert!(matches!(
            recorded[0].env,
            UniversalEnvPolicy::Cleared { .. }
        ));
    }
}
