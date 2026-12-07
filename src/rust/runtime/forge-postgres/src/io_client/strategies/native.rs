//! Executes the DAO's prepared query in a short-lived PostgreSQL transaction.

use super::transaction::{transact, NativeError, TransactionMode};
use crate::io_client::{CrudParameter, CrudQuery};
use crate::task::{CrudError, CrudRow};
use crate::util::FIELD_BYTES;
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use tokio_postgres::{error::SqlState, types::ToSql, Row, Transaction};

pub(crate) struct NativeCrudClient;

impl IoClient for NativeCrudClient {
    type Request = CrudQuery;
    type Response = Vec<CrudRow>;
    type Error = CrudError;

    fn execute(&self, request: CrudQuery) -> Result<Vec<CrudRow>, CrudError> {
        let mode = if request.read_only {
            TransactionMode::ReadOnly
        } else {
            TransactionMode::ReadWrite
        };
        transact(&request.connection, mode, async |tx| {
            execute_query(tx, &request).await
        })
    }
}

async fn execute_query(tx: &Transaction<'_>, query: &CrudQuery) -> Result<Vec<CrudRow>, CrudError> {
    tx.query_one(
        "SELECT pg_catalog.set_config('forge.coding_owner', $1, true)",
        &[&query.owner],
    )
    .await
    .map_err(NativeError::Database)?;
    let params: Vec<&(dyn ToSql + Sync)> = query
        .params
        .iter()
        .map(|value| match value {
            CrudParameter::Id(value) => value as &(dyn ToSql + Sync),
            CrudParameter::Text(value) => value,
            CrudParameter::Number(value) => value,
        })
        .collect();
    tx.query(&query.sql, &params)
        .await
        .map_err(NativeError::Database)?
        .into_iter()
        .map(|row| decode(row, &query.fields))
        .collect()
}

impl From<NativeError> for CrudError {
    fn from(error: NativeError) -> Self {
        match error {
            NativeError::Unavailable => Self::Unavailable,
            NativeError::Denied => Self::Denied,
            NativeError::CommitUncertain => Self::CommitUncertain,
            NativeError::Database(error) => classify(error),
        }
    }
}

fn decode(row: Row, fields: &[String]) -> Result<CrudRow, CrudError> {
    let id = row.try_get(0).map_err(|_| CrudError::Unavailable)?;
    let revision = row.try_get(1).map_err(|_| CrudError::Unavailable)?;
    let mut values = BTreeMap::new();
    for (index, field) in fields.iter().enumerate() {
        let value: String = row.try_get(index + 2).map_err(|_| CrudError::Unavailable)?;
        if value.len() > FIELD_BYTES {
            return Err(CrudError::Unavailable);
        }
        values.insert(field.clone(), value);
    }
    Ok(CrudRow {
        id,
        revision,
        fields: values,
    })
}

fn classify(error: tokio_postgres::Error) -> CrudError {
    match error.code() {
        Some(&SqlState::INSUFFICIENT_PRIVILEGE) => CrudError::Denied,
        Some(
            &SqlState::UNIQUE_VIOLATION
            | &SqlState::CHECK_VIOLATION
            | &SqlState::FOREIGN_KEY_VIOLATION,
        ) => CrudError::Conflict,
        _ => CrudError::Unavailable,
    }
}
