//! Scoped DAO handle over an injected statement client.

use crate::error::AdapterError;
use crate::io_client::{DatabaseRow, Statement, StatementClient, StatementKind, StatementResult};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::types::{FromSqlOwned, ToSql};

// Runtime-only capability identity for guards that must stay in the same transaction.
static NEXT_TRANSACTION_ID: AtomicU64 = AtomicU64::new(1);

pub struct Tx<'t, 'c> {
    statements: &'t mut (dyn StatementClient + 'c),
    identity: u64,
}

impl<'t, 'c> Tx<'t, 'c> {
    /// Binds a client for exactly one transaction.
    pub fn new(statements: &'t mut (dyn StatementClient + 'c)) -> Self {
        let identity = NEXT_TRANSACTION_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .expect("transaction capability identity exhausted");
        Self {
            statements,
            identity,
        }
    }

    pub(crate) fn scope_id(&self) -> u64 {
        self.identity
    }

    pub fn call_scalar<T: FromSqlOwned>(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<T>, AdapterError> {
        match self.statements.execute(Statement {
            sql,
            parameters,
            kind: StatementKind::OptionalRow,
        })? {
            StatementResult::OptionalRow(row) => Ok(row
                .map(|row| row.try_get::<usize, Option<T>>(0))
                .transpose()?
                .flatten()),
            _ => Err(unexpected_result()),
        }
    }

    pub fn call_void(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<(), AdapterError> {
        self.execute_count(sql, parameters).map(|_| ())
    }

    pub fn call_json(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Value>, AdapterError> {
        self.call_scalar(sql, parameters)
    }

    pub fn call_bool(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<bool, AdapterError> {
        self.call_scalar(sql, parameters)
            .map(|value| value.unwrap_or(false))
    }

    pub fn query_rows(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<DatabaseRow>, AdapterError> {
        match self.statements.execute(Statement {
            sql,
            parameters,
            kind: StatementKind::Rows,
        })? {
            StatementResult::Rows(rows) => Ok(rows),
            _ => Err(unexpected_result()),
        }
    }

    pub fn execute_count(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, AdapterError> {
        match self.statements.execute(Statement {
            sql,
            parameters,
            kind: StatementKind::Execute,
        })? {
            StatementResult::Affected(count) => Ok(count),
            _ => Err(unexpected_result()),
        }
    }

    pub fn call_text(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<String>, AdapterError> {
        self.call_scalar(sql, parameters)
    }
}

fn unexpected_result() -> AdapterError {
    AdapterError::Protocol("unexpected transaction statement result".into())
}

impl StatementClient for Tx<'_, '_> {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.statements.execute(statement)
    }
}
