//! Read-only SQL backend contracts and client facade.

use std::fmt;
use std::sync::Arc;

use forge_core::io_client::IoClient;
use serde_json::Value;

use super::NativeQueryClient;

#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Json(Value),
    Array(Vec<Cell>),
}

#[derive(Debug, Clone)]
pub struct ToolError(pub String);

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ToolError {}

pub struct QueryOutcome {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub has_more: bool,
}

#[derive(Clone)]
pub struct Backend {
    client: Arc<QueryClient>,
}

/// A bound parameter for the internal statements (the client's
/// own statements never take parameters).
#[derive(Debug, Clone)]
pub enum Param {
    Text(Option<String>),
    Int(i64),
}

/// Prepared read-only SQL query at the backend I/O boundary.
#[derive(Clone, Debug)]
pub struct SqlQueryRequest {
    pub sql: String,
    pub params: Vec<Param>,
    pub limit: i64,
    pub offset: i64,
    pub server_side: bool,
}

pub type QueryClient = dyn IoClient<Request = SqlQueryRequest, Response = QueryOutcome, Error = ToolError>
    + Send
    + Sync;

impl Backend {
    pub fn new(dsn: String, statement_timeout_ms: i64) -> Self {
        Self::with_client(Arc::new(NativeQueryClient::new(
            dsn,
            statement_timeout_ms,
            None,
        )))
    }

    pub fn with_client(client: Arc<QueryClient>) -> Self {
        Self { client }
    }

    /// Return columns, rows, and whether there are more rows beyond this page.
    pub fn run(
        &self,
        sql: &str,
        params: &[Param],
        limit: i64,
        offset: i64,
        server_side: bool,
    ) -> Result<QueryOutcome, ToolError> {
        self.client.execute(SqlQueryRequest {
            sql: sql.to_owned(),
            params: params.to_vec(),
            limit,
            offset,
            server_side,
        })
    }
}
