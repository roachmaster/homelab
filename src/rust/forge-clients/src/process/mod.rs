//! Bounded subprocess execution client for `forge-clients`.
//!
//! Acts as this client capability's standalone facade boundary, exporting wire
//! types, [`SystemProcessClient`], [`ProcessOps`] / [`ProcessService`], fluent
//! [`ProcessCall`], unconditional [`ProcessSpyIoClient`] /
//! [`ProcessSpyRecorder`], and [`boot`] registration.

pub mod boot;
mod ops;
#[cfg(feature = "process-streaming")]
pub mod session;
mod spy;
pub mod system;
#[cfg(test)]
mod tests;
pub mod types;

pub use boot::{
    register, register_with, BootError, BoundedProcessFactory, Config, Factories, BOUNDED_BINDING,
    GROUP_ID,
};
pub use ops::{DynProcessIo, ProcessCall, ProcessOps, ProcessService, SharedProcessIo};
#[cfg(all(feature = "process-streaming", any(test, feature = "test-doubles")))]
pub use session::MemoryProcessSession;
#[cfg(feature = "process-streaming")]
pub use session::{
    ProcessHandle, ProcessSessionConfig, ProcessSessionOps, ProcessSessionService, SessionSpyEntry,
    SessionSpyRecorder, SpyProcessSession, StreamEvent, StreamKind, StreamSpawnRequest,
    SystemProcessSession, PROCESS_STREAMING_BINDING,
};
pub use spy::{spy_process, ProcessSpyEntry, ProcessSpyIoClient, ProcessSpyRecorder};
pub use system::SystemProcessClient;
pub use types::{
    EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy, UnixCredentials, PROCESS_BINDING,
};
