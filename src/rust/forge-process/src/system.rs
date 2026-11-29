//! Canonical production bounded subprocess `IoClient` adapter (`SystemProcessClient`).
//!
//! This module is the single approved host OS subprocess launcher under
//! `UNIVERSAL_ADAPTERS` in `forge-repo-tools::check_process_exec`.

use crate::boot::Config;
use crate::types::{
    EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Concrete `IoClient` executing bounded subprocesses on the host OS.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemProcessClient {
    config: Config,
}

impl SystemProcessClient {
    /// Create a client enforcing the given `Config` limits on every request.
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    /// Create a client allowing explicit `TimeoutPolicy::Unbounded` requests
    /// (for interactive CLI/build tools).
    pub fn allowing_unbounded() -> Self {
        Self {
            config: Config::allow_unbounded(),
        }
    }

    /// Inspect the active configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }
}

fn effective_cap(request_cap: Option<usize>, config_cap: Option<usize>) -> Option<usize> {
    match (request_cap, config_cap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn read_bounded<R: Read>(mut reader: R, cap: Option<usize>) -> (Vec<u8>, bool) {
    let mut collected = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Some(limit) = cap {
                    if collected.len() < limit {
                        let take = (limit - collected.len()).min(n);
                        collected.extend_from_slice(&buf[..take]);
                        if take < n {
                            truncated = true;
                        }
                    } else {
                        truncated = true;
                    }
                } else {
                    collected.extend_from_slice(&buf[..n]);
                }
            }
            Err(_) => break,
        }
    }
    (collected, truncated)
}

fn convert_status(status: std::process::ExitStatus) -> ExitStatus {
    if let Some(code) = status.code() {
        return ExitStatus::Exited(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return ExitStatus::Signaled(sig);
        }
    }
    ExitStatus::Exited(-1)
}

fn wait_reap_child(child: &mut Child, max_wait: Duration) -> bool {
    let deadline = Instant::now() + max_wait;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return false,
        }
    }
}

fn teardown_timed_out_child(child: &mut Child, teardown: TeardownPolicy) -> bool {
    match teardown {
        TeardownPolicy::KillChild => {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return true;
            }
            let _ = child.kill();
            wait_reap_child(child, Duration::from_secs(2))
        }
        TeardownPolicy::ProcessGroup { grace, kill_wait } => {
            #[cfg(all(unix, feature = "unix-signals"))]
            {
                use nix::errno::Errno;
                use nix::sys::signal::{killpg, Signal};
                use nix::unistd::Pid;

                let pgid = Pid::from_raw(child.id() as i32);
                let mut leader_reaped = matches!(child.try_wait(), Ok(Some(_)));

                if !leader_reaped && !grace.is_zero() {
                    let _ = killpg(pgid, Signal::SIGTERM);
                    leader_reaped = wait_reap_child(child, grace);
                }

                // Check whether any member remains in the process group.
                let group_empty = matches!(killpg(pgid, None), Err(Errno::ESRCH));
                if leader_reaped && group_empty {
                    return true;
                }

                // Escalate to SIGKILL for the entire group and wait up to kill_wait.
                let _ = killpg(pgid, Signal::SIGKILL);
                if !leader_reaped {
                    let _ = child.kill();
                }
                let kill_deadline = Instant::now() + kill_wait;
                loop {
                    if !leader_reaped && matches!(child.try_wait(), Ok(Some(_))) {
                        leader_reaped = true;
                    }
                    let empty = matches!(killpg(pgid, None), Err(Errno::ESRCH));
                    if leader_reaped && empty {
                        return true;
                    }
                    if Instant::now() >= kill_deadline {
                        return false;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
            #[cfg(not(all(unix, feature = "unix-signals")))]
            {
                let _ = grace;
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return true;
                }
                let _ = child.kill();
                wait_reap_child(child, kill_wait.max(Duration::from_millis(50)))
            }
        }
    }
}

impl IoClient for SystemProcessClient {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        request.validate(&self.config)?;

        let program = request.argv[0].clone();
        let mut cmd = Command::new(&program);
        cmd.args(&request.argv[1..]);

        if let Some(cwd) = &request.cwd {
            cmd.current_dir(cwd);
        }

        match &request.env {
            EnvPolicy::Inherit => {}
            EnvPolicy::InheritWith(map) => {
                for (key, value) in map {
                    cmd.env(key, value);
                }
            }
            EnvPolicy::Cleared { retain, set } => {
                cmd.env_clear();
                for (key, value) in std::env::vars() {
                    if retain.iter().any(|allowed| allowed == &key) {
                        cmd.env(key, value);
                    }
                }
                for (key, value) in set {
                    cmd.env(key, value);
                }
            }
        }

        match &request.stdin {
            StdinPolicy::Null => {
                cmd.stdin(Stdio::null());
            }
            StdinPolicy::Bytes(_) => {
                cmd.stdin(Stdio::piped());
            }
            StdinPolicy::Inherit => {
                cmd.stdin(Stdio::inherit());
            }
        }

        let capture_bounds = match &request.stdio {
            StdioPolicy::Capture {
                max_stdout,
                max_stderr,
                discard_stderr,
            } => {
                cmd.stdout(Stdio::piped());
                cmd.stderr(if *discard_stderr {
                    Stdio::null()
                } else {
                    Stdio::piped()
                });
                Some((
                    effective_cap(*max_stdout, self.config.max_capture_bytes),
                    if *discard_stderr {
                        None
                    } else {
                        Some(effective_cap(*max_stderr, self.config.max_capture_bytes))
                    },
                ))
            }
            StdioPolicy::Inherit => {
                cmd.stdout(Stdio::inherit());
                cmd.stderr(Stdio::inherit());
                None
            }
            StdioPolicy::Null => {
                cmd.stdout(Stdio::null());
                cmd.stderr(Stdio::null());
                None
            }
        };

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            if matches!(request.teardown, TeardownPolicy::ProcessGroup { .. }) {
                cmd.process_group(0);
            }
            if let Some(creds) = request.credentials {
                cmd.uid(creds.uid).gid(creds.gid);
            }
        }
        #[cfg(not(unix))]
        {
            if request.credentials.is_some() {
                return Err(ProcessError::InvalidRequest(
                    "UnixCredentials are only supported on Unix targets".into(),
                ));
            }
        }

        let mut child = cmd.spawn().map_err(|err| ProcessError::SpawnFailed {
            program: program.clone(),
            message: err.to_string(),
        })?;

        if let StdinPolicy::Bytes(bytes) = request.stdin {
            if let Some(mut stdin_pipe) = child.stdin.take() {
                thread::spawn(move || {
                    let _ = stdin_pipe.write_all(&bytes);
                    let _ = stdin_pipe.flush();
                });
            }
        }

        let out_rx = capture_bounds.and_then(|(out_cap, _)| {
            child.stdout.take().map(|pipe| {
                let (tx, rx) = mpsc::channel::<(Vec<u8>, bool)>();
                thread::spawn(move || {
                    let _ = tx.send(read_bounded(pipe, out_cap));
                });
                rx
            })
        });

        let err_rx = capture_bounds.and_then(|(_, err_cap_opt)| {
            err_cap_opt.and_then(|err_cap| {
                child.stderr.take().map(|pipe| {
                    let (tx, rx) = mpsc::channel::<(Vec<u8>, bool)>();
                    thread::spawn(move || {
                        let _ = tx.send(read_bounded(pipe, err_cap));
                    });
                    rx
                })
            })
        });

        let started = Instant::now();
        let exit_status = match request.timeout {
            TimeoutPolicy::Unbounded => child
                .wait()
                .map_err(|err| ProcessError::Io(format!("wait failed: {err}")))?,
            TimeoutPolicy::Bounded(limit) => {
                let deadline = started + limit;
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break status,
                        Ok(None) => {
                            if Instant::now() >= deadline {
                                let cleanup_confirmed =
                                    teardown_timed_out_child(&mut child, request.teardown);
                                return Err(ProcessError::TimedOut {
                                    elapsed: started.elapsed(),
                                    cleanup_confirmed,
                                });
                            }
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(err) => {
                            let _ = teardown_timed_out_child(&mut child, request.teardown);
                            return Err(ProcessError::Io(format!("wait failed: {err}")));
                        }
                    }
                }
            }
        };

        let (stdout, stdout_truncated) = out_rx
            .and_then(|rx| rx.recv().ok())
            .unwrap_or((Vec::new(), false));
        let (stderr, stderr_truncated) = err_rx
            .and_then(|rx| rx.recv().ok())
            .unwrap_or((Vec::new(), false));

        Ok(ProcessResponse {
            status: convert_status(exit_status),
            stdout,
            stderr,
            timed_out: false,
            stdout_truncated,
            stderr_truncated,
            cleanup_confirmed: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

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
}
