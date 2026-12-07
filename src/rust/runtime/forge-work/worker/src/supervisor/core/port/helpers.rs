use crate::worker::error::WorkerError;

pub(super) fn execution(outcome: &str, summary: &str) -> WorkerError {
    WorkerError::execution(outcome, summary)
}

pub(super) fn failed(summary: &str) -> WorkerError {
    execution("failed", summary)
}
