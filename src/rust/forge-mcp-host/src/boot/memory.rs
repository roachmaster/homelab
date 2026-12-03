//! In-memory boot clients and registrar for `forge-mcp-host`.

pub use crate::FakePort as AsyncFakePort;
pub use forge_mcp::boot::memory::{
    register as register_mission_control, FakePort as MemoryClient, MemorySeed,
};
