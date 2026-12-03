//! In-memory scripted double for `forge-clients::disk`.

use super::client::{DiskError, DiskOperation, DiskRequest, DiskResponse};
use forge_core::io_client::IoClient;
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
struct MemoryDiskState {
    queue: VecDeque<Result<DiskResponse, DiskError>>,
    recorded: Vec<DiskRequest>,
}

/// FIFO scripted in-memory `IoClient` double for `DiskRequest`.
#[derive(Clone, Debug, Default)]
pub struct MemoryDiskClient {
    state: Arc<Mutex<MemoryDiskState>>,
}

impl MemoryDiskClient {
    /// Construct an empty scripted disk double.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a successful `DiskResponse`.
    pub fn push_response(&self, response: DiskResponse) {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .queue
            .push_back(Ok(response));
    }

    /// Enqueue a typed `DiskError`.
    pub fn push_error(&self, error: DiskError) {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .queue
            .push_back(Err(error));
    }

    /// Inspect all requests observed by this double in FIFO order.
    pub fn recorded_requests(&self) -> Vec<DiskRequest> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .recorded
            .clone()
    }

    /// Return the number of unconsumed scripted outcomes remaining.
    pub fn remaining_responses(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .queue
            .len()
    }
}

impl IoClient for MemoryDiskClient {
    type Request = DiskRequest;
    type Response = DiskResponse;
    type Error = DiskError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.recorded.push(request);
        guard.queue.pop_front().ok_or_else(|| DiskError::Io {
            operation: DiskOperation::Initialize,
            path: std::path::PathBuf::from("<memory-disk>"),
            source: io::Error::other("MemoryDiskClient queue exhausted"),
        })?
    }
}
