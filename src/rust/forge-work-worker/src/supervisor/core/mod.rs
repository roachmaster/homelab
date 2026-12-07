//! The systemd supervisor core: `SystemdSupervisor` construction
//! (`supervisor`) and its `SupervisorPort` implementation (`port`).

mod port;
mod supervisor;

pub use supervisor::SystemdSupervisor;
