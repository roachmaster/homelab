//! In-memory boot clients and registrar for `forge-mcp-host`.

pub use crate::boot::memory::{
    register as register_mission_control, FakePort as MemoryClient, MemorySeed,
};
pub use crate::host::FakePort as AsyncFakePort;
