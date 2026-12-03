//! Mission Control read requests and their asynchronous I/O boundary.

use forge_mcp::{McError, McResponse};
use std::{future::Future, pin::Pin};

/// Internal reads delegated by the live Mission Control port.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadRequest {
    Work { task_id: String },
    Workflow { workflow_id: String },
    Events { limit: u32 },
}

pub type ReadFuture<'a> = Pin<Box<dyn Future<Output = Result<McResponse, McError>> + Send + 'a>>;

/// A scoped reader selected by the MCP host before it accepts requests.
pub trait ReadClient: Send + Sync {
    fn execute(&self, request: ReadRequest) -> ReadFuture<'_>;
}
