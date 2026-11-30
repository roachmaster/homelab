//! Composed dyn-compatible [`ProcessOps`] trait and fluent [`ProcessCall`] builder.

use super::types::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy, UnixCredentials,
};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Object-safe bounded process `IoClient` trait object alias.
pub type DynProcessIo = dyn IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
    + Send
    + Sync;

/// Cloneable newtype adapting `Arc<DynProcessIo>` directly to `IoClient`.
#[derive(Clone)]
pub struct SharedProcessIo(Arc<DynProcessIo>);

impl SharedProcessIo {
    /// Wrap a raw trait-object process core.
    pub fn new(io: Arc<DynProcessIo>) -> Self {
        Self(io)
    }

    /// Borrow the underlying shared trait object.
    pub fn as_arc(&self) -> &Arc<DynProcessIo> {
        &self.0
    }

    /// Unwrap into the underlying shared trait object.
    pub fn into_inner(self) -> Arc<DynProcessIo> {
        self.0
    }
}

impl std::fmt::Debug for SharedProcessIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedProcessIo").finish_non_exhaustive()
    }
}

impl IoClient for SharedProcessIo {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.0.execute(request)
    }
}

/// Dyn-compatible domain facade over a boot-selected bounded process core.
pub trait ProcessOps: Send + Sync {
    /// Execute a prepared `ProcessRequest` through the underlying `IoClient` core.
    fn execute(&self, request: ProcessRequest) -> Result<ProcessResponse, ProcessError>;

    /// Access the underlying raw `IoClient` handle.
    fn raw(&self) -> &Arc<DynProcessIo>;
}

impl dyn ProcessOps + '_ {
    /// Begin building a bounded [`ProcessRequest`] fluently for execution through this facade.
    pub fn call(&self, program: impl Into<String>) -> ProcessCall<'_> {
        ProcessCall::new(self, program)
    }
}

/// Standard [`ProcessOps`] implementation backed by `Arc<DynProcessIo>`.
#[derive(Clone)]
pub struct ProcessService {
    io: Arc<DynProcessIo>,
}

impl std::fmt::Debug for ProcessService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessService").finish_non_exhaustive()
    }
}

impl ProcessService {
    /// Wrap any `IoClient` core into a [`ProcessService`].
    pub fn from_io<C>(client: C) -> Self
    where
        C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
            + Send
            + Sync
            + 'static,
    {
        Self {
            io: Arc::new(client),
        }
    }

    /// Construct from an existing `Arc<DynProcessIo>`.
    pub fn new(io: Arc<DynProcessIo>) -> Self {
        Self { io }
    }

    /// Begin building a bounded [`ProcessRequest`] fluently against this service.
    pub fn call(&self, program: impl Into<String>) -> ProcessCall<'_> {
        ProcessCall::new(self, program)
    }
}

impl ProcessOps for ProcessService {
    fn execute(&self, request: ProcessRequest) -> Result<ProcessResponse, ProcessError> {
        self.io.execute(request)
    }

    fn raw(&self) -> &Arc<DynProcessIo> {
        &self.io
    }
}

/// Fluent builder constructing a wire-unchanged [`ProcessRequest`] and executing it over [`ProcessOps`].
pub struct ProcessCall<'a> {
    client: &'a dyn ProcessOps,
    request: ProcessRequest,
}

impl<'a> ProcessCall<'a> {
    /// Default bounded timeout (`30s`) applied unless overridden via `.timeout(...)`.
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

    /// Initialize a fluent call targeting `program` with safe bounded defaults.
    pub fn new(client: &'a dyn ProcessOps, program: impl Into<String>) -> Self {
        Self {
            client,
            request: ProcessRequest {
                argv: vec![program.into()],
                cwd: None,
                env: EnvPolicy::Inherit,
                stdin: StdinPolicy::Null,
                stdio: StdioPolicy::Capture {
                    max_stdout: None,
                    max_stderr: None,
                    discard_stderr: false,
                },
                timeout: TimeoutPolicy::Bounded(Self::DEFAULT_TIMEOUT),
                teardown: TeardownPolicy::KillChild,
                credentials: None,
            },
        }
    }

    /// Append one command-line argument.
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.request.argv.push(arg.into());
        self
    }

    /// Append multiple command-line arguments.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.request.argv.extend(args.into_iter().map(Into::into));
        self
    }

    /// Set the child working directory.
    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.request.cwd = Some(cwd.into());
        self
    }

    /// Set the explicit environment policy.
    pub fn env(mut self, env: EnvPolicy) -> Self {
        self.request.env = env;
        self
    }

    /// Set the explicit stdin policy.
    pub fn stdin(mut self, stdin: StdinPolicy) -> Self {
        self.request.stdin = stdin;
        self
    }

    /// Convenience helper to pipe `bytes` to stdin.
    pub fn stdin_bytes(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.request.stdin = StdinPolicy::Bytes(bytes.into());
        self
    }

    /// Set the explicit stdout/stderr capture policy.
    pub fn stdio(mut self, stdio: StdioPolicy) -> Self {
        self.request.stdio = stdio;
        self
    }

    /// Set the explicit timeout policy (`Bounded` or `Unbounded`).
    pub fn timeout(mut self, timeout: TimeoutPolicy) -> Self {
        self.request.timeout = timeout;
        self
    }

    /// Convenience helper for a bounded timeout duration.
    pub fn bounded_timeout(mut self, limit: Duration) -> Self {
        self.request.timeout = TimeoutPolicy::Bounded(limit);
        self
    }

    /// Set the explicit timeout teardown policy.
    pub fn teardown(mut self, teardown: TeardownPolicy) -> Self {
        self.request.teardown = teardown;
        self
    }

    /// Set explicit Unix credentials (`uid`/`gid`).
    pub fn credentials(mut self, credentials: UnixCredentials) -> Self {
        self.request.credentials = Some(credentials);
        self
    }

    /// Inspect the built [`ProcessRequest`] without executing it.
    pub fn build(&self) -> &ProcessRequest {
        &self.request
    }

    /// Consume the builder and return the assembled [`ProcessRequest`].
    pub fn into_request(self) -> ProcessRequest {
        self.request
    }

    /// Execute the assembled [`ProcessRequest`] on the underlying facade client.
    pub fn execute(self) -> Result<ProcessResponse, ProcessError> {
        self.client.execute(self.request)
    }
}

#[cfg(test)]
#[path = "ops_test.rs"]
mod tests;
