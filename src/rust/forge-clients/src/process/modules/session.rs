//! Streaming process-session facade (`ProcessSessionOps`, `ProcessHandle`)
//! behind `feature = "process-streaming"`.
//!
//! Spawns supervised child processes in their own process group (`process_group(0)`
//! on Unix), pumps stdout and stderr incrementally on reader threads into a
//! bounded event stream, and provides `Memory` and `Spy` cores for tests.

use super::system::{apply_env_policy, convert_status, teardown_timed_out_child};
use super::types::{EnvPolicy, ExitStatus, ProcessError, TeardownPolicy, UnixCredentials};
#[cfg(any(test, feature = "test-doubles"))]
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Registry binding identifier published when `process-streaming` is enabled in `FacadeConfig`.
pub const PROCESS_STREAMING_BINDING: &str = "forge.clients.process_streaming";

/// Origin stream for an incremental [`StreamEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Stdout,
    Stderr,
}

/// Incremental chunk or end-of-stream marker emitted by a running [`ProcessHandle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    Chunk(Vec<u8>),
    Eof,
}

/// Boot-time configuration for [`SystemProcessSession`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessSessionConfig;

/// Prepared spawn request for a streaming supervised subprocess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamSpawnRequest {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: EnvPolicy,
    pub piped_stdin: bool,
    pub credentials: Option<UnixCredentials>,
}

impl StreamSpawnRequest {
    pub fn validate(&self) -> Result<(), ProcessError> {
        if self.argv.is_empty() || self.argv[0].trim().is_empty() {
            return Err(ProcessError::InvalidRequest(
                "argv must contain a non-empty program name".into(),
            ));
        }
        if let EnvPolicy::Cleared { retain, set } = &self.env {
            for name in retain {
                if name.is_empty() || name.contains('=') || name.contains('\0') {
                    return Err(ProcessError::InvalidRequest(format!(
                        "invalid retained environment variable name: {name:?}"
                    )));
                }
            }
            for (k, v) in set {
                if k.is_empty() || k.contains('=') || k.contains('\0') || v.contains('\0') {
                    return Err(ProcessError::InvalidRequest(format!(
                        "invalid environment override entry: {k:?}"
                    )));
                }
            }
        }
        if let Some(creds) = self.credentials {
            if !creds.clear_supplementary_groups {
                #[cfg(not(unix))]
                return Err(ProcessError::InvalidRequest(
                    "UnixCredentials are only supported on Unix targets".into(),
                ));
            } else {
                return Err(ProcessError::InvalidRequest(
                    "clearing supplementary groups requires explicit privilege-drop support".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Live handle to one spawned streaming subprocess.
pub trait ProcessHandle: Send {
    fn pid(&self) -> u32;
    fn write_stdin(&mut self, bytes: &[u8]) -> Result<(), ProcessError>;
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>>;
    fn close_stdin(&mut self);
    fn try_recv(&mut self) -> Option<(StreamKind, StreamEvent)>;
    fn recv_timeout(&mut self, timeout: Duration) -> Option<(StreamKind, StreamEvent)>;
    fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessError>;
    fn wait_timeout(&mut self, timeout: Duration) -> Result<ExitStatus, ProcessError>;
    fn terminate_and_reap(
        &mut self,
        grace: Duration,
        kill_wait: Duration,
    ) -> Result<bool, ProcessError>;
}

/// Dyn-compatible streaming process-session facade trait.
pub trait ProcessSessionOps: Send + Sync {
    fn spawn(&self, request: StreamSpawnRequest) -> Result<Box<dyn ProcessHandle>, ProcessError>;
}

/// Facade service wrapper delegating [`ProcessSessionOps`] to an inner core.
#[derive(Clone)]
pub struct ProcessSessionService {
    ops: Arc<dyn ProcessSessionOps>,
}

impl std::fmt::Debug for ProcessSessionService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessSessionService")
            .finish_non_exhaustive()
    }
}

impl ProcessSessionService {
    pub fn new(ops: Arc<dyn ProcessSessionOps>) -> Self {
        Self { ops }
    }
}

impl ProcessSessionOps for ProcessSessionService {
    fn spawn(&self, request: StreamSpawnRequest) -> Result<Box<dyn ProcessHandle>, ProcessError> {
        self.ops.spawn(request)
    }
}

/// Production host OS streaming subprocess launcher.
#[derive(Clone, Debug, Default)]
pub struct SystemProcessSession {
    config: ProcessSessionConfig,
}

impl SystemProcessSession {
    pub fn new(config: ProcessSessionConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &ProcessSessionConfig {
        &self.config
    }
}

struct SystemProcessHandle {
    pid: u32,
    child: Child,
    stdin: Option<ChildStdin>,
    events: Receiver<(StreamKind, StreamEvent)>,
}

fn spawn_stream_pump(
    mut pipe: impl Read + Send + 'static,
    kind: StreamKind,
    tx: mpsc::Sender<(StreamKind, StreamEvent)>,
) {
    thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => {
                    let _ = tx.send((kind, StreamEvent::Eof));
                    break;
                }
                Ok(n) => {
                    if tx
                        .send((kind, StreamEvent::Chunk(buf[..n].to_vec())))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });
}

impl ProcessSessionOps for SystemProcessSession {
    fn spawn(&self, request: StreamSpawnRequest) -> Result<Box<dyn ProcessHandle>, ProcessError> {
        request.validate()?;
        let program = request.argv[0].clone();
        let mut cmd = Command::new(&program);
        cmd.args(&request.argv[1..]);
        if let Some(cwd) = &request.cwd {
            cmd.current_dir(cwd);
        }
        apply_env_policy(&mut cmd, &request.env);
        cmd.stdin(if request.piped_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
            if let Some(creds) = request.credentials {
                cmd.uid(creds.uid).gid(creds.gid);
            }
        }

        let mut child = cmd.spawn().map_err(|err| ProcessError::SpawnFailed {
            program,
            message: err.to_string(),
        })?;
        let pid = child.id();
        let stdin = child.stdin.take();
        let (tx, rx) = mpsc::channel();
        if let Some(stdout) = child.stdout.take() {
            spawn_stream_pump(stdout, StreamKind::Stdout, tx.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_stream_pump(stderr, StreamKind::Stderr, tx);
        }

        Ok(Box::new(SystemProcessHandle {
            pid,
            child,
            stdin,
            events: rx,
        }))
    }
}

impl ProcessHandle for SystemProcessHandle {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn write_stdin(&mut self, bytes: &[u8]) -> Result<(), ProcessError> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| ProcessError::Io("stdin is closed".into()))?;
        stdin
            .write_all(bytes)
            .and_then(|()| stdin.flush())
            .map_err(|err| ProcessError::Io(err.to_string()))
    }

    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.stdin
            .take()
            .map(|s| Box::new(s) as Box<dyn Write + Send>)
    }

    fn close_stdin(&mut self) {
        self.stdin = None;
    }

    fn try_recv(&mut self) -> Option<(StreamKind, StreamEvent)> {
        self.events.try_recv().ok()
    }

    fn recv_timeout(&mut self, timeout: Duration) -> Option<(StreamKind, StreamEvent)> {
        self.events.recv_timeout(timeout).ok()
    }

    fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessError> {
        self.child
            .try_wait()
            .map(|opt| opt.map(convert_status))
            .map_err(|err| ProcessError::Io(err.to_string()))
    }

    fn wait_timeout(&mut self, timeout: Duration) -> Result<ExitStatus, ProcessError> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                let cleanup_confirmed = self
                    .terminate_and_reap(Duration::from_secs(2), Duration::from_secs(2))
                    .unwrap_or(false);
                return Err(ProcessError::TimedOut {
                    elapsed: timeout,
                    cleanup_confirmed,
                });
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn terminate_and_reap(
        &mut self,
        grace: Duration,
        kill_wait: Duration,
    ) -> Result<bool, ProcessError> {
        self.stdin = None;
        Ok(teardown_timed_out_child(
            &mut self.child,
            TeardownPolicy::ProcessGroup { grace, kill_wait },
        ))
    }
}

/// Recorded streaming spawn entry captured by [`SpyProcessSession`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSpyEntry {
    pub seq: u64,
    pub request: StreamSpawnRequest,
    pub outcome: Result<u32, ProcessError>,
    pub elapsed: Duration,
}

/// Shared recorder populated by [`SpyProcessSession`].
#[derive(Clone, Default, Debug)]
pub struct SessionSpyRecorder {
    entries: Arc<Mutex<Vec<SessionSpyEntry>>>,
}

impl SessionSpyRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn entries(&self) -> Vec<SessionSpyEntry> {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// Spy decorator wrapping any [`ProcessSessionOps`] core while recording spawn calls.
#[derive(Clone)]
pub struct SpyProcessSession {
    inner: Arc<dyn ProcessSessionOps>,
    recorder: SessionSpyRecorder,
}

impl std::fmt::Debug for SpyProcessSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpyProcessSession").finish_non_exhaustive()
    }
}

impl SpyProcessSession {
    pub fn new(inner: Arc<dyn ProcessSessionOps>, recorder: SessionSpyRecorder) -> Self {
        Self { inner, recorder }
    }
}

impl ProcessSessionOps for SpyProcessSession {
    fn spawn(&self, request: StreamSpawnRequest) -> Result<Box<dyn ProcessHandle>, ProcessError> {
        let started = Instant::now();
        let outcome = self.inner.spawn(request.clone());
        let elapsed = started.elapsed();
        let summary = match &outcome {
            Ok(handle) => Ok(handle.pid()),
            Err(err) => Err(err.clone()),
        };
        let mut guard = self
            .recorder
            .entries
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let seq = guard.len() as u64 + 1;
        guard.push(SessionSpyEntry {
            seq,
            request,
            outcome: summary,
            elapsed,
        });
        outcome
    }
}

#[cfg(any(test, feature = "test-doubles"))]
#[derive(Clone, Debug)]
struct ScriptedSession {
    events: Vec<(StreamKind, StreamEvent)>,
    status: ExitStatus,
}

#[cfg(any(test, feature = "test-doubles"))]
#[derive(Default, Debug)]
struct MemorySessionState {
    queued: VecDeque<Result<ScriptedSession, ProcessError>>,
    recorded_spawns: Vec<StreamSpawnRequest>,
    written_stdin: Vec<Vec<u8>>,
    next_pid: u32,
}

/// In-memory [`ProcessSessionOps`] test double for deterministic streaming tests.
#[cfg(any(test, feature = "test-doubles"))]
#[derive(Clone, Default, Debug)]
pub struct MemoryProcessSession {
    state: Arc<Mutex<MemorySessionState>>,
}

#[cfg(any(test, feature = "test-doubles"))]
impl MemoryProcessSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_session(&self, events: Vec<(StreamKind, StreamEvent)>, status: ExitStatus) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queued
            .push_back(Ok(ScriptedSession { events, status }));
    }

    pub fn push_error(&self, err: ProcessError) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queued
            .push_back(Err(err));
    }

    pub fn recorded_spawns(&self) -> Vec<StreamSpawnRequest> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded_spawns
            .clone()
    }

    pub fn recorded_stdin(&self) -> Vec<Vec<u8>> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .written_stdin
            .clone()
    }
}

#[cfg(any(test, feature = "test-doubles"))]
struct MemoryProcessHandle {
    pid: u32,
    events: VecDeque<(StreamKind, StreamEvent)>,
    status: ExitStatus,
    state: Arc<Mutex<MemorySessionState>>,
    stdin_closed: bool,
    terminated: bool,
}

#[cfg(any(test, feature = "test-doubles"))]
impl ProcessSessionOps for MemoryProcessSession {
    fn spawn(&self, request: StreamSpawnRequest) -> Result<Box<dyn ProcessHandle>, ProcessError> {
        request.validate()?;
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.recorded_spawns.push(request);
        st.next_pid += 1;
        let pid = 10_000 + st.next_pid;
        let scripted = st.queued.pop_front().unwrap_or_else(|| {
            Ok(ScriptedSession {
                events: vec![
                    (StreamKind::Stdout, StreamEvent::Eof),
                    (StreamKind::Stderr, StreamEvent::Eof),
                ],
                status: ExitStatus::Exited(0),
            })
        })?;
        Ok(Box::new(MemoryProcessHandle {
            pid,
            events: VecDeque::from(scripted.events),
            status: scripted.status,
            state: Arc::clone(&self.state),
            stdin_closed: false,
            terminated: false,
        }))
    }
}

#[cfg(any(test, feature = "test-doubles"))]
struct MemoryStdinWriter {
    state: Arc<Mutex<MemorySessionState>>,
}

#[cfg(any(test, feature = "test-doubles"))]
impl Write for MemoryStdinWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .written_stdin
            .push(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(any(test, feature = "test-doubles"))]
impl ProcessHandle for MemoryProcessHandle {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn write_stdin(&mut self, bytes: &[u8]) -> Result<(), ProcessError> {
        if self.stdin_closed {
            return Err(ProcessError::Io("stdin is closed".into()));
        }
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .written_stdin
            .push(bytes.to_vec());
        Ok(())
    }

    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        if self.stdin_closed {
            return None;
        }
        self.stdin_closed = true;
        Some(Box::new(MemoryStdinWriter {
            state: Arc::clone(&self.state),
        }))
    }

    fn close_stdin(&mut self) {
        self.stdin_closed = true;
    }

    fn try_recv(&mut self) -> Option<(StreamKind, StreamEvent)> {
        self.events.pop_front()
    }

    fn recv_timeout(&mut self, _timeout: Duration) -> Option<(StreamKind, StreamEvent)> {
        self.events.pop_front()
    }

    fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessError> {
        if self.events.is_empty() || self.terminated {
            Ok(Some(self.status))
        } else {
            Ok(None)
        }
    }

    fn wait_timeout(&mut self, _timeout: Duration) -> Result<ExitStatus, ProcessError> {
        self.events.clear();
        Ok(self.status)
    }

    fn terminate_and_reap(
        &mut self,
        _grace: Duration,
        _kill_wait: Duration,
    ) -> Result<bool, ProcessError> {
        self.stdin_closed = true;
        self.terminated = true;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "session_test.rs"]
mod tests;

#[cfg(test)]
#[path = "offline_session_tests.rs"]
mod offline_session_tests;
