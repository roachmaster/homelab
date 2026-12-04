//! Executes an admitted CRUD command with an injected manager.

use super::{CrudError, CrudInput, CrudOperation, CrudOutcome};
use crate::manager::CrudManager;
use forge_core::task::Task;

pub struct CrudTask {
    manager: CrudManager,
}

impl CrudTask {
    pub(crate) fn new(manager: CrudManager) -> Self {
        Self { manager }
    }

    /// Destination admission before resource-level authorization.
    pub fn admits(&self, subject: &str, operation: CrudOperation) -> bool {
        self.manager.admits(subject, operation)
    }
}

impl Task for CrudTask {
    type Input = CrudInput;
    type Output = CrudOutcome;
    type Error = CrudError;

    fn run(&self, input: CrudInput) -> Result<CrudOutcome, CrudError> {
        self.manager.run(input)
    }
}
