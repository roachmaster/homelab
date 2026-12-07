use crate::process::{
    EnvPolicy, ExitStatus, ProcessError, ProcessRequest, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::time::Duration;

#[test]
fn captures_stdin_stdout_and_enforces_capture_cap() {
    let client = SystemProcessClient::default();
    let resp = client
        .execute(ProcessRequest {
            argv: vec!["/bin/cat".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            stdin: StdinPolicy::Bytes(b"hello-forge-process".to_vec()),
            stdio: StdioPolicy::Capture {
                max_stdout: Some(5),
                max_stderr: None,
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .unwrap();
    assert_eq!(resp.status, ExitStatus::Exited(0));
    assert_eq!(resp.stdout, b"hello");
    assert!(resp.stdout_truncated);
    assert!(!resp.stderr_truncated);
    assert!(resp.cleanup_confirmed);
}

#[test]
fn cleared_env_isolates_child_environment() {
    let client = SystemProcessClient::default();
    let mut set = BTreeMap::new();
    set.insert("FORGE_PROC_ONLY".into(), "yes".into());
    let resp = client
        .execute(ProcessRequest {
            argv: vec!["/usr/bin/env".into()],
            cwd: None,
            env: EnvPolicy::Cleared {
                retain: Vec::new(),
                set,
            },
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: None,
                max_stderr: None,
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .unwrap();
    assert_eq!(resp.status, ExitStatus::Exited(0));
    let text = String::from_utf8_lossy(&resp.stdout);
    assert!(text.contains("FORGE_PROC_ONLY=yes"));
    assert!(!text.contains("HOME="));
}

#[test]
fn enforces_timeout_and_confirms_process_group_cleanup() {
    let client = SystemProcessClient::default();
    let err = client
        .execute(ProcessRequest {
            argv: vec!["/bin/sleep".into(), "10".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Null,
            timeout: TimeoutPolicy::Bounded(Duration::from_millis(80)),
            teardown: TeardownPolicy::ProcessGroup {
                grace: Duration::from_millis(200),
                kill_wait: Duration::from_secs(1),
            },
            credentials: None,
        })
        .unwrap_err();
    assert!(matches!(
        err,
        ProcessError::TimedOut {
            cleanup_confirmed: true,
            ..
        }
    ));
}
