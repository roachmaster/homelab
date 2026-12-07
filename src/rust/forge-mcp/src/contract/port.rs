//! Consumer-owned Mission Control port contract.

use super::error::McError;
use super::request::McRequest;
use super::response::McResponse;

/// The consumer-owned port. Implementations: dispatch HTTP (writes),
/// read-only Postgres (reads), in-memory fake (tests).
pub trait MissionControlPort: Send + Sync {
    fn execute(
        &self,
        request: McRequest,
    ) -> impl std::future::Future<Output = Result<McResponse, McError>> + Send;
}
