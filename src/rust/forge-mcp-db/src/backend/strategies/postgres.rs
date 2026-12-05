//! Executes bound read-only queries and rolls them back on the native session.

use crate::backend::{row_to_cells, Param, QueryOutcome, SqlQueryRequest, ToolError};
use forge_core::io_client::IoClient;
use std::{path::PathBuf, str::FromStr};
use tokio_postgres::Config as PgConfig;

fn db_error_text(error: &tokio_postgres::Error) -> String {
    if let Some(db) = error.as_db_error() {
        format!("{}: ERROR:  {}", db.code().code(), db.message())
    } else {
        "database is unavailable".to_string()
    }
}

pub(crate) struct NativeQueryClient {
    dsn: String,
    timeout_ms: i64,
    password_file: Option<PathBuf>,
}

impl IoClient for NativeQueryClient {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;

    fn execute(&self, request: SqlQueryRequest) -> Result<QueryOutcome, ToolError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ToolError("database is unavailable".to_string()))?;
        runtime.block_on(self.run_async(request))
    }
}

impl NativeQueryClient {
    pub(crate) fn new(dsn: String, timeout_ms: i64, password_file: Option<PathBuf>) -> Self {
        Self {
            dsn,
            timeout_ms,
            password_file,
        }
    }

    async fn run_async(&self, request: SqlQueryRequest) -> Result<QueryOutcome, ToolError> {
        let mut config = PgConfig::from_str(&self.dsn)
            .map_err(|_| ToolError("database is unavailable".to_string()))?;
        if let Some(path) = &self.password_file {
            let password = crate::credential_file::read(path)
                .map_err(|_| ToolError("database credentials are unavailable".into()))?;
            config.password(password);
        }
        config.connect_timeout(std::time::Duration::from_secs(5));
        config.application_name("homelab-mcp-postgres");
        config.options(format!(
            "-c statement_timeout={} -c lock_timeout={} \
             -c idle_in_transaction_session_timeout={} \
             -c default_transaction_read_only=on",
            self.timeout_ms,
            self.timeout_ms.min(2000),
            self.timeout_ms + 5000
        ));
        let (mut client, connection) = forge_postgres::open_native_session(&config)
            .await
            .map_err(|_| ToolError("database is unavailable".to_string()))?;
        let driver = tokio::spawn(async move {
            let _ = connection.await;
        });
        let outcome = self.run_in_transaction(&mut client, request).await;
        drop(client);
        driver.abort();
        outcome
    }

    async fn run_in_transaction(
        &self,
        client: &mut tokio_postgres::Client,
        request: SqlQueryRequest,
    ) -> Result<QueryOutcome, ToolError> {
        let SqlQueryRequest {
            sql,
            params,
            limit,
            offset,
            server_side,
        } = request;
        let tx = client
            .build_transaction()
            .read_only(true)
            .start()
            .await
            .map_err(|error| ToolError(db_error_text(&error)))?;
        let result = async {
            let statement = tx
                .prepare(sql.as_str())
                .await
                .map_err(|error| ToolError(db_error_text(&error)))?;
            let columns: Vec<String> = statement
                .columns()
                .iter()
                .map(|column| column.name().to_string())
                .collect();
            if columns.is_empty() {
                return Ok(QueryOutcome {
                    columns,
                    rows: Vec::new(),
                    has_more: false,
                });
            }
            if server_side {
                let portal = tx
                    .bind(&statement, &[])
                    .await
                    .map_err(|error| ToolError(db_error_text(&error)))?;
                let mut skipped = 0i64;
                while skipped < offset {
                    let chunk = ((offset - skipped).min(50_000)) as i32;
                    let batch = tx
                        .query_portal(&portal, chunk)
                        .await
                        .map_err(|error| ToolError(db_error_text(&error)))?;
                    if batch.is_empty() {
                        break;
                    }
                    skipped += batch.len() as i64;
                }
                let fetched = tx
                    .query_portal(&portal, (limit + 1) as i32)
                    .await
                    .map_err(|error| ToolError(db_error_text(&error)))?;
                let has_more = fetched.len() as i64 > limit;
                let rows = fetched
                    .iter()
                    .take(limit as usize)
                    .map(row_to_cells)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(QueryOutcome {
                    columns,
                    rows,
                    has_more,
                })
            } else {
                if offset != 0 {
                    return Err(ToolError(
                        "this statement does not support pagination".to_string(),
                    ));
                }
                // The two internal statements take parameters;
                // the client's own statements take none.
                let text_params: Vec<Option<String>> = params
                    .iter()
                    .map(|param| match param {
                        Param::Text(value) => value.clone(),
                        Param::Int(_) => None,
                    })
                    .collect();
                let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params
                    .iter()
                    .enumerate()
                    .map(
                        |(index, param)| -> &(dyn tokio_postgres::types::ToSql + Sync) {
                            match param {
                                Param::Text(_) => &text_params[index],
                                Param::Int(value) => value,
                            }
                        },
                    )
                    .collect();
                let fetched = tx
                    .query(&statement, refs.as_slice())
                    .await
                    .map_err(|error| ToolError(db_error_text(&error)))?;
                let has_more = fetched.len() as i64 > limit;
                let rows = fetched
                    .iter()
                    .take(limit as usize)
                    .map(row_to_cells)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(QueryOutcome {
                    columns,
                    rows,
                    has_more,
                })
            }
        }
        .await;
        finish_read(result, async {
            tx.rollback()
                .await
                .map_err(|error| ToolError(db_error_text(&error)))
        })
        .await
    }
}

/// Return rows only after the server confirms rollback. When both operations
/// fail, retain the statement diagnostic that caused the read to fail.
async fn finish_read<T>(
    result: Result<T, ToolError>,
    rollback: impl std::future::Future<Output = Result<(), ToolError>>,
) -> Result<T, ToolError> {
    let cleanup = rollback.await;
    result.and_then(|rows| cleanup.map(|()| rows))
}

#[cfg(test)]
#[path = "tests/postgres.rs"]
mod tests;
