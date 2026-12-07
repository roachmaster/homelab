//! One `forge-postgres` transaction per Studio operation over `DatabaseSessionFactory`.
//!
//! Gap against `forge-postgres` on `main`: `TransactionMode` exposes only
//! `Default` and `RepeatableRead` (no `ReadOnly` mode), and
//! `NativeSession::transaction` executes `SELECT set_config('forge.coding_owner', ...)`
//! before invoking the callback so `SET TRANSACTION READ ONLY` cannot be issued
//! inside the callback. Read-only `status` operations therefore use
//! `TransactionMode::RepeatableRead` (preserving snapshot isolation) and execute
//! only `SELECT` statements.

use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::io_client::{
    DatabaseRow, Statement, StatementClient, StatementKind, StatementResult, TransactionClient,
    TransactionMode,
};
use forge_postgres::{AdapterError, Tx};
use tokio_postgres::types::ToSql;

use super::error::{StoreError, StoreResult};
use super::strategies::session_factory;

const STUDIO_LOCK_TIMEOUT_SQL: &str = "SET LOCAL lock_timeout = '4000ms'";

#[derive(Clone)]
pub(super) enum SessionSource {
    Dsn(String),
    Factory(DatabaseSessionFactory),
}

pub(super) fn db_error(error: impl std::fmt::Display) -> StoreError {
    StoreError::Db(error.to_string())
}

pub(super) fn run_tx<T>(
    source: &SessionSource,
    repeatable_read: bool,
    body: impl FnOnce(&mut Tx<'_, '_>) -> StoreResult<T>,
) -> StoreResult<T> {
    let owned_factory;
    let factory: &DatabaseSessionFactory = match source {
        SessionSource::Factory(factory) => factory,
        SessionSource::Dsn(dsn) => {
            owned_factory = session_factory(dsn)?;
            &owned_factory
        }
    };
    let mode = if repeatable_read {
        TransactionMode::RepeatableRead
    } else {
        TransactionMode::Default
    };
    let mut action = Some(body);
    let mut outcome: Option<StoreResult<T>> = None;
    let exec_result = factory.execute(mode, &mut |tx| {
        tx.call_void(STUDIO_LOCK_TIMEOUT_SQL, &[])?;
        let run = action.take().ok_or_else(|| {
            AdapterError::Protocol(
                "transaction client must execute its callback exactly once".into(),
            )
        })?;
        match run(tx) {
            Ok(value) => {
                outcome = Some(Ok(value));
                Ok(())
            }
            Err(error) => {
                outcome = Some(Err(error));
                Err(AdapterError::Protocol("studio transaction aborted".into()))
            }
        }
    });
    match (exec_result, outcome) {
        (Ok(()), Some(Ok(value))) => Ok(value),
        (Err(_), Some(Err(error))) | (Ok(()), Some(Err(error))) => Err(error),
        (Err(error), _) => Err(db_error(error)),
        (Ok(()), None) => Err(StoreError::Db(
            "transaction callback did not execute".to_string(),
        )),
    }
}

pub(super) fn execute(
    tx: &mut Tx<'_, '_>,
    sql: &str,
    parameters: &[&(dyn ToSql + Sync)],
) -> StoreResult<u64> {
    tx.execute_count(sql, parameters).map_err(db_error)
}

pub(super) fn query(
    tx: &mut Tx<'_, '_>,
    sql: &str,
    parameters: &[&(dyn ToSql + Sync)],
) -> StoreResult<Vec<DatabaseRow>> {
    tx.query_rows(sql, parameters).map_err(db_error)
}

pub(super) fn query_opt(
    tx: &mut Tx<'_, '_>,
    sql: &str,
    parameters: &[&(dyn ToSql + Sync)],
) -> StoreResult<Option<DatabaseRow>> {
    match tx
        .execute(Statement {
            sql,
            parameters,
            kind: StatementKind::OptionalRow,
        })
        .map_err(db_error)?
    {
        StatementResult::OptionalRow(row) => Ok(row),
        _ => Err(StoreError::Db("unexpected statement result".to_string())),
    }
}

pub(super) fn query_one(
    tx: &mut Tx<'_, '_>,
    sql: &str,
    parameters: &[&(dyn ToSql + Sync)],
) -> StoreResult<DatabaseRow> {
    query_opt(tx, sql, parameters)?
        .ok_or_else(|| StoreError::Db("expected one row, found none".to_string()))
}
