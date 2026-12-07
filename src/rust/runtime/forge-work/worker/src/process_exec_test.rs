use super::*;
use crate::worker::ports_runtime::{CommandPort, GitRunner, ProcessCommandPort, ProcessGitRunner};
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
    let double = forge_clients::process::boot::memory::MemoryProcessClient::new();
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

#[test]
fn facade_registration_requires_process_binding_and_runs_over_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessSpyRecorder;
    use forge_core::bootstrap::{Registry, ValidationError};

    let missing_facade = Registry::new()
        .register(register_process_exec_with_facade().unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail worker process_exec freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let missing_proc = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_process_exec_with_facade().unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail worker process_exec freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let double = MemoryProcessClient::new();
    double.push_exit(0, b"worker-facade-ok\n", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_process_exec_with_facade().unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), recipe) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let exec = recipe.bind(facade);

    let out = exec
        .execute(ProcessRequest::inherited(
            vec!["/usr/bin/git".into(), "status".into()],
            15,
        ))
        .unwrap();
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, b"worker-facade-ok\n");
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv,
        vec!["/usr/bin/git", "status"]
    );
}
