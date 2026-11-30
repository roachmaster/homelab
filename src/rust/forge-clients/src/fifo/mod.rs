//! Bounded `mkfifo` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `fifo` client is enabled in `FacadeConfig`.
pub const FIFO_BINDING: &str = "forge.clients.fifo";
/// Registry group identifier for standalone `fifo::register`.
pub const FIFO_GROUP_ID: &str = "forge.clients.fifo";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_fifo, MemoryFifoClient};
pub use modules::boot::{register, register_with, spy_fifo, FifoFactory, FifoSpyClient};
pub use modules::client::{FifoClient, FifoCreateOptions, FifoPolicy, DEFAULT_FIFO_PROGRAM};
pub use modules::ops::{BoxedFifoClient, FifoOps};
