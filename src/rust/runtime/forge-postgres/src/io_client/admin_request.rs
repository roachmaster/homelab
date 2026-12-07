//! A prepared schema operation or the statements for a locked catalog-dependent delete.

use super::CrudConnection;
use crate::task::{AdminError, AdminKeyValue, AdminOutcome};
use forge_core::io_client::IoClient;
use std::{collections::BTreeMap, sync::Arc};

pub(crate) type AdminClient =
    dyn IoClient<Request = AdminQuery, Response = AdminOutcome, Error = AdminError> + Send + Sync;

pub struct AdminQuery {
    pub(crate) connection: Arc<CrudConnection>,
    pub(crate) operation: AdminExecution,
}

pub(crate) enum AdminExecution {
    Ddl { sql: String, outcome: AdminOutcome },
    Delete(ExactDelete),
}

pub(crate) struct ExactDelete {
    pub(crate) lock_sql: String,
    pub(crate) target: String,
    pub(crate) key: BTreeMap<String, AdminKeyValue>,
    pub(crate) safety_sql: &'static str,
    pub(crate) key_sql: &'static str,
}

pub(crate) struct BoundDelete {
    pub(crate) sql: String,
    pub(crate) names: Vec<String>,
    pub(crate) values: Vec<String>,
}

#[cfg(any(test, feature = "test-doubles"))]
impl AdminQuery {
    pub fn statement(&self) -> &str {
        match &self.operation {
            AdminExecution::Ddl { sql, .. } => sql,
            AdminExecution::Delete(plan) => &plan.lock_sql,
        }
    }
}
