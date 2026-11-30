//! Bounded `kill` signal and liveness-probe client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `kill` client is enabled in `FacadeConfig`.
pub const KILL_BINDING: &str = "forge.clients.kill";
/// Registry group identifier for standalone `kill::register`.
pub const KILL_GROUP_ID: &str = "forge.clients.kill";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_kill, MemoryKillClient};
pub use modules::boot::{register, register_with, spy_kill, KillFactory, KillSpyClient};
pub use modules::client::{KillClient, KillPolicy, Signal, DEFAULT_KILL_PROGRAM};
pub use modules::ops::{BoxedKillClient, KillOps};
