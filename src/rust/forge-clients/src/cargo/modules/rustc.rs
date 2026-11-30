//! Narrow `rustc` surface strictly limited to version queries (`rustc --version` and `-Vv`).

use super::client::CargoPolicy;
use crate::process::{
    spy_process, DynProcessIo, ProcessError, ProcessRequest, ProcessResponse, ProcessSpyIoClient,
    ProcessSpyRecorder, SharedProcessIo, SystemProcessClient, TimeoutPolicy,
};
use crate::tool::build_bounded_request;
use forge_core::io_client::IoClient;
use std::sync::Arc;

/// Object-safe type alias for [`RustcVersionClient`] backed by a dynamic process core.
pub type BoxedRustcVersionClient = RustcVersionClient<SharedProcessIo>;

/// Spy-wrapped [`RustcVersionClient`].
pub type RustcSpyClient<C = SystemProcessClient> = RustcVersionClient<ProcessSpyIoClient<C>>;

/// In-memory scripted [`RustcVersionClient`] double (gated under `test-doubles`).
#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryRustcVersionClient =
    RustcVersionClient<crate::process::boot::memory::MemoryProcessClient>;

/// Dyn-compatible `rustc` facade restricted solely to version queries.
pub trait RustcVersionOps: Send + Sync {
    /// Inspect the active [`CargoPolicy`].
    fn policy(&self) -> &CargoPolicy;

    /// Run `rustc --version` with a caller-supplied bounded timeout policy.
    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    /// Run `rustc -Vv` with a caller-supplied bounded timeout policy.
    fn version_verbose(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;
}

/// Bounded version-query-only `rustc` client. Intentionally omits arbitrary execution methods.
#[derive(Clone, Debug)]
pub struct RustcVersionClient<P = SystemProcessClient> {
    client: P,
    policy: CargoPolicy,
}

impl Default for RustcVersionClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), CargoPolicy::default())
    }
}

impl RustcVersionClient<SharedProcessIo> {
    /// Wrap a shared dynamic process core into a [`RustcVersionClient`].
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: CargoPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> RustcVersionClient<P> {
    pub fn new(client: P, policy: CargoPolicy) -> Self {
        Self { client, policy }
    }

    pub fn policy(&self) -> &CargoPolicy {
        &self.policy
    }

    pub fn build_version_request(&self, timeout: TimeoutPolicy) -> ProcessRequest {
        self.build_query_request(false, timeout)
    }

    pub fn build_version_verbose_request(&self, timeout: TimeoutPolicy) -> ProcessRequest {
        self.build_query_request(true, timeout)
    }

    fn build_query_request(&self, verbose: bool, timeout: TimeoutPolicy) -> ProcessRequest {
        let flag = if verbose { "-Vv" } else { "--version" };
        build_bounded_request(
            vec![self.policy.rustc_program.clone(), flag.to_string()],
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

impl<P> RustcVersionClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_request(timeout);
        self.client.execute(req)
    }

    pub fn version_verbose(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_version_verbose_request(timeout);
        self.client.execute(req)
    }
}

impl<P> RustcVersionOps for RustcVersionClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &CargoPolicy {
        self.policy()
    }

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version(timeout)
    }

    fn version_verbose(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version_verbose(timeout)
    }
}

/// Construct a spy-wrapped [`RustcVersionClient`] delegating to `inner` and recording to `recorder`.
pub fn spy_rustc<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: CargoPolicy,
) -> RustcSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    RustcVersionClient::new(spy_process(inner, recorder), policy)
}

/// Construct an in-memory scripted [`RustcVersionClient`].
#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_rustc(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: CargoPolicy,
) -> MemoryRustcVersionClient {
    RustcVersionClient::new(double, policy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn rustc_submodule_executes_only_version_and_verbose_version_queries() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"rustc 1.97.1\n", b"");
        mem.push_exit(0, b"rustc 1.97.1\nhost: x86_64\n", b"");

        let client = memory_rustc(mem.clone(), CargoPolicy::default());
        let ops: &dyn RustcVersionOps = &client;
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        let v = ops.version(timeout).unwrap();
        assert_eq!(v.stdout, b"rustc 1.97.1\n");
        let vv = ops.version_verbose(timeout).unwrap();
        assert_eq!(vv.stdout, b"rustc 1.97.1\nhost: x86_64\n");

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].argv, vec!["rustc", "--version"]);
        assert_eq!(reqs[1].argv, vec!["rustc", "-Vv"]);
    }
}
