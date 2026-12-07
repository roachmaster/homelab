use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::types::{Invocation, StopProof};

use super::super::supervisor::SystemdSupervisor;

impl SupervisorPort for SystemdSupervisor {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }

    fn argv(&mut self, lease: &Lease, invocation: &Invocation) -> Result<Vec<String>, WorkerError> {
        self.supervisor_argv(lease, invocation)
    }

    fn proof(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        self.supervisor_proof(unit)
    }

    fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        self.supervisor_stop(unit)
    }
}

#[cfg(test)]
#[path = "../../tests.rs"]
mod tests;
