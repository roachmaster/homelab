//! The systemd scope supervisor (work_executor.SystemdSupervisor):
//! a trusted parent launches and verifies root-managed
//! per-attempt cgroups. argv() assembles the systemd-run command
//! with its sandbox properties, bind mounts, and environment
//! exactly as the Python; proof()/stop() verify scope teardown
//! through systemctl and cgroup.events.

mod core;
mod identity;
mod staging;
mod time;

pub use core::SystemdSupervisor;
pub use identity::{unit_name, valid_unit};
pub use time::utc_now;
