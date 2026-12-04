//! Typed statements available inside a single administration transaction.

use crate::io_client::BoundDelete;
use crate::task::AdminError;
use std::collections::BTreeMap;

/// A transaction-scoped client for the DAO's prepared statements.
pub(crate) trait AdminStatements {
    async fn execute(&self, sql: &str) -> Result<(), AdminError>;

    async fn table_is_safe(&self, sql: &str, target: &str) -> Result<bool, AdminError>;

    async fn primary_key(
        &self,
        sql: &str,
        target: &str,
    ) -> Result<Vec<(String, String)>, AdminError>;

    async fn delete(
        &self,
        statement: BoundDelete,
    ) -> Result<Option<BTreeMap<String, String>>, AdminError>;
}
