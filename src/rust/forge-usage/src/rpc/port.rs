//! Injected metadata process ports.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::failure::ProviderResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupSignal {
    Term,
    Kill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    Stdout,
    Stderr,
}

#[derive(Debug)]
pub enum StreamEvent {
    Chunk(Vec<u8>),
    Eof,
}

/// One spawned metadata process, owned by the caller.
pub trait MetadataProcess: Send {
    fn pid(&self) -> u32;
    /// Write to the piped stdin; a broken pipe is "unavailable".
    fn write_stdin(&mut self, bytes: &[u8]) -> ProviderResult<()>;
    fn close_stdin(&mut self);
    /// The next stream event, waiting at most `timeout`; None when the
    /// wait elapsed with no event.
    fn next_event(&mut self, timeout: Duration) -> Option<(StreamKind, StreamEvent)>;
    /// Wait for exit for up to `timeout`; the exit code (negative for
    /// signals) or "unavailable" when the wait itself fails.
    fn wait(&mut self, timeout: Duration) -> ProviderResult<i32>;
    fn close_streams(&mut self);
}

/// How a metadata process is to be spawned.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub run_uid: Option<u32>,
    pub run_gid: Option<u32>,
    pub piped_stdin: bool,
}

pub trait MetadataProcessFactory: Send + Sync {
    fn spawn(&self, spec: &SpawnSpec) -> ProviderResult<Box<dyn MetadataProcess>>;
}

/// Host operations the transports need but std does not provide.
pub trait HostSystem: Send + Sync {
    /// Signal a process group; a vanished group is success (Python
    /// ignores ProcessLookupError).
    fn signal_group(&self, pid: u32, signal: GroupSignal) -> ProviderResult<()>;
    /// Signal-0 existence probe for a process group.
    fn group_alive(&self, pid: u32) -> bool;
    fn chown(&self, path: &Path, uid: u32, gid: u32) -> ProviderResult<()>;
}

/// The injected process environment for both metadata transports.
pub struct ProcessPorts {
    pub factory: Arc<dyn MetadataProcessFactory>,
    pub system: Arc<dyn HostSystem>,
    pub sleep: Arc<dyn Fn(Duration) + Send + Sync>,
    pub euid: u32,
    pub egid: u32,
    pub own_pid: u32,
    pub own_pgid: u32,
}

impl ProcessPorts {
    pub fn sleep(&self, duration: Duration) {
        (self.sleep)(duration);
    }
}
