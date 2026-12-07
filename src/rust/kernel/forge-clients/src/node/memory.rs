//! In-memory scripted double for `forge-clients::node`.

use super::client::{NodeError, NodeRequest, NodeResponse};
use forge_core::io_client::IoClient;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
struct MemoryNodeState {
    queue: VecDeque<Result<NodeResponse, NodeError>>,
    recorded: Vec<NodeRequest>,
}

/// FIFO scripted in-memory `IoClient` double for `NodeRequest`.
#[derive(Clone, Debug, Default)]
pub struct MemoryNodeClient {
    state: Arc<Mutex<MemoryNodeState>>,
}

impl MemoryNodeClient {
    /// Construct an empty scripted node double.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a successful `NodeResponse`.
    pub fn push_response(&self, response: NodeResponse) {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .queue
            .push_back(Ok(response));
    }

    /// Enqueue a typed `NodeError`.
    pub fn push_error(&self, error: NodeError) {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .queue
            .push_back(Err(error));
    }

    /// Inspect all requests observed by this double in FIFO order.
    pub fn recorded_requests(&self) -> Vec<NodeRequest> {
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

impl IoClient for MemoryNodeClient {
    type Request = NodeRequest;
    type Response = NodeResponse;
    type Error = NodeError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.recorded.push(request);
        guard
            .queue
            .pop_front()
            .ok_or_else(|| NodeError::Unavailable("MemoryNodeClient queue exhausted".into()))?
    }
}
