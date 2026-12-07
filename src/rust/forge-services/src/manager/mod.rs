//! Inventory, unit files, process runner, and systemd unit lifecycle.

mod files;
mod inventory;
mod lifecycle;
mod process;

pub use files::{read_file, write_file};
pub use inventory::{listeners, load_inventory, show_inventory, Service};
pub use lifecycle::{listening_endpoints, ServiceError, ServiceManager, PROPERTIES, RunFn};
pub(crate) use lifecycle::error;
pub use process::{
    subprocess_request, subprocess_run, subprocess_run_with, subprocess_run_with_facade,
};

#[cfg(test)]
#[path = "../manager_test.rs"]
mod tests;
