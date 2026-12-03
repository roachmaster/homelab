//! Bound queries and response limits for the PostgreSQL proxy.

use crate::proxy::ProxyError;
use serde_json::Value;

pub(crate) type ProxyQueryClient = dyn forge_core::io_client::IoClient<Request = ProxyQuery, Response = ProxyRows, Error = ProxyError>
    + Send
    + Sync;

/// An admitted statement and its bound owner scope. A write includes its audit record.
pub struct ProxyQuery {
    pub role: String,
    pub owner: String,
    pub sql: String,
    pub params: Vec<Option<String>>,
    pub audit: Option<ProxyAudit>,
}

/// Audit identity and redacted arguments for a write in the same transaction.
pub struct ProxyAudit {
    pub actor: String,
    pub caller: String,
    pub operation: String,
    pub args: Value,
}

/// Collects streamed rows within the proxy's response limits.
#[derive(Default)]
pub struct ProxyRows {
    rows: Vec<Value>,
    bytes: usize,
}

impl ProxyRows {
    pub fn push(&mut self, value: Value) -> Result<(), ProxyError> {
        let bytes = self.bytes.saturating_add(value.to_string().len() + 1);
        if bytes > 16 * 1024 * 1024 || self.rows.len() >= 10000 {
            return Err(ProxyError::TooLarge);
        }
        self.bytes = bytes;
        self.rows.push(value);
        Ok(())
    }

    pub(crate) fn into_values(self) -> Vec<Value> {
        self.rows
    }
}
