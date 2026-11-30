//! Bounded `pgrep` and `pkill` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `procps` client is enabled in `FacadeConfig`.
pub const PROCPS_BINDING: &str = "forge.clients.procps";
/// Registry group identifier for standalone `procps::register`.
pub const PROCPS_GROUP_ID: &str = "forge.clients.procps";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_procps, MemoryProcpsClient};
pub use modules::boot::{register, register_with, spy_procps, ProcpsFactory, ProcpsSpyClient};
pub use modules::client::{
    PgrepOptions, PkillOptions, ProcpsClient, ProcpsPolicy, ProcpsSignal, DEFAULT_PGREP_PROGRAM,
    DEFAULT_PKILL_PROGRAM,
};
pub use modules::ops::{BoxedProcpsClient, ProcpsOps};
