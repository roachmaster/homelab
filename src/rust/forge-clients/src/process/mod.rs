//! Bounded subprocess execution client for `forge-clients`.
//!
//! Acts as this client capability's standalone facade boundary over private
//! `modules/` internals, exporting wire types, [`SystemProcessClient`],
//! [`ProcessOps`] / [`ProcessService`], fluent [`ProcessCall`], unconditional
//! [`ProcessSpyIoClient`] / [`ProcessSpyRecorder`], and [`boot`] registration.

mod modules;

/// Binding identifier published when the `process` client is enabled in `FacadeConfig`.
pub const PROCESS_BINDING: &str = "forge.clients.process";

pub mod boot {
    //! Boot registration and in-memory doubles for `forge-clients::process`.

    pub use super::modules::boot::{
        register, register_with, BootError, BoundedProcessFactory, Config, Factories,
        BOUNDED_BINDING, GROUP_ID,
    };

    #[cfg(any(test, feature = "test-doubles"))]
    pub mod memory {
        //! In-memory test double for `forge-clients::process`.
        pub use super::super::modules::boot::memory::{register, MemoryProcessClient};
    }
}

pub mod system {
    //! Production host OS bounded process `IoClient`.
    pub use super::modules::system::SystemProcessClient;
}

pub mod types {
    //! Pure request, policy, response, and error contracts for bounded process execution.
    pub use super::modules::types::{
        EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy,
        StdioPolicy, TeardownPolicy, TimeoutPolicy, UnixCredentials,
    };
}

pub use boot::{
    register, register_with, BootError, BoundedProcessFactory, Config, Factories, BOUNDED_BINDING,
    GROUP_ID,
};
pub use modules::ops::{DynProcessIo, ProcessCall, ProcessOps, ProcessService, SharedProcessIo};
pub use modules::spy::{spy_process, ProcessSpyEntry, ProcessSpyIoClient, ProcessSpyRecorder};
pub use system::SystemProcessClient;
pub use types::{
    EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy, UnixCredentials,
};
