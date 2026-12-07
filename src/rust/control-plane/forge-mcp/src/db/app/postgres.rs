//! Gateway adapter for the configured PostgreSQL CRUD task and existing admin routes.

use super::McpApp;
use crate::db::auth::Principal;
use crate::db::postgres_admin::DispatchReply;
use serde_json::json;
use std::time::Duration;

impl McpApp {
    pub(crate) fn postgres_rows_enabled(&self) -> bool {
        self.postgres_rows.is_some()
    }

    pub(crate) fn postgres_methods(&self) -> &'static str {
        if self.postgres_rows_enabled() {
            "GET, POST, PATCH, DELETE"
        } else {
            "POST"
        }
    }

    pub(crate) fn postgres_dispatch(
        &self,
        principal: &Principal,
        method: &str,
        query: Option<&str>,
        headers: &[(String, String)],
        body: &[u8],
    ) -> DispatchReply {
        if self.config.postgres_admin.is_none() {
            return DispatchReply::local(404, json!({"error": "not_found"}));
        }
        let Some(_slot) = self.slots.acquire(Duration::from_secs(2)) else {
            return DispatchReply::local(
                503,
                json!({"error": "postgres_query_capacity_unavailable"}),
            );
        };
        crate::db::postgres_admin::dispatch(
            crate::db::postgres_admin::Tasks {
                admin: self.postgres_admin.as_ref(),
                rows: self.postgres_rows.as_ref(),
            },
            principal,
            method,
            query,
            headers,
            body,
        )
    }

    /// Installs the ready administration task for a gateway test double.
    #[cfg(any(test, feature = "test-doubles"))]
    pub fn with_postgres_admin(mut self, task: forge_postgres::task::AdminTask) -> Self {
        self.postgres_admin = Some(task);
        self
    }

    /// Installs a ready CRUD task for an independent, authenticated gateway test.
    #[cfg(any(test, feature = "test-doubles"))]
    pub fn with_postgres_rows(mut self, task: forge_postgres::task::CrudTask) -> Self {
        self.postgres_rows = Some(task);
        self
    }
}
