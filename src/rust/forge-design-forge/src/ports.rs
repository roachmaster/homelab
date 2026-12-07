//! Driven `IoClient` ports for filesystem and local llama-server HTTP access.

mod fs;
mod llm;

pub use fs::{FsError, FsRequest, FsResponse, SystemFsClient};
#[cfg(feature = "http")]
pub use llm::UreqLlmClient;
pub use llm::{LlmError, LlmRequest, LlmResponse};
