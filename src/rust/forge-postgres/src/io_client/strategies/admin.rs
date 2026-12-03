//! Executes prepared administration statements in one guarded transaction.

use super::transaction::{transact, NativeError, TransactionMode};
use crate::io_client::{AdminExecution, AdminQuery, ExactDelete};
use crate::task::{AdminError, AdminOutcome};
use forge_core::io_client::IoClient;
use tokio_postgres::{error::SqlState, types::ToSql, Transaction};

pub(crate) struct NativeAdminClient;

impl IoClient for NativeAdminClient {
    type Request = AdminQuery;
    type Response = AdminOutcome;
    type Error = AdminError;

    fn execute(&self, query: AdminQuery) -> Result<AdminOutcome, AdminError> {
        let AdminQuery {
            connection,
            operation,
        } = query;
        transact(
            &connection,
            TransactionMode::ServerDefault,
            async move |tx| match operation {
                AdminExecution::Ddl { sql, outcome } => {
                    tx.execute(&sql, &[]).await.map_err(NativeError::Database)?;
                    Ok(outcome)
                }
                AdminExecution::Delete(plan) => delete(tx, plan).await,
            },
        )
    }
}

async fn delete(tx: &Transaction<'_>, plan: ExactDelete) -> Result<AdminOutcome, AdminError> {
    tx.execute(&plan.lock_sql, &[])
        .await
        .map_err(NativeError::Database)?;
    let safe = tx
        .query_one(plan.safety_sql, &[&plan.target])
        .await
        .map_err(NativeError::Database)?
        .try_get(0)
        .map_err(|_| AdminError::Unavailable)?;
    plan.require_safe(safe)?;
    let columns = tx
        .query(plan.key_sql, &[&plan.target])
        .await
        .map_err(NativeError::Database)?
        .into_iter()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
        .collect::<Result<Vec<_>, tokio_postgres::Error>>()
        .map_err(NativeError::Database)?;
    let bound = plan.bind(columns)?;
    let parameters: Vec<&(dyn ToSql + Sync)> = bound
        .values
        .iter()
        .map(|value| value as &(dyn ToSql + Sync))
        .collect();
    let row = tx
        .query_opt(&bound.sql, &parameters)
        .await
        .map_err(NativeError::Database)?;
    let key = row
        .map(|row| {
            bound
                .names
                .into_iter()
                .enumerate()
                .map(|(index, name)| Ok((name, row.try_get(index)?)))
                .collect::<Result<_, tokio_postgres::Error>>()
        })
        .transpose()
        .map_err(NativeError::Database)?;
    Ok(AdminOutcome::RowDeleted(key))
}

impl From<NativeError> for AdminError {
    fn from(error: NativeError) -> Self {
        match error {
            NativeError::Unavailable => Self::Unavailable,
            NativeError::Denied => Self::Denied,
            NativeError::CommitUncertain => Self::CommitUncertain,
            NativeError::Database(error) => match error.code() {
                Some(
                    &SqlState::INVALID_TEXT_REPRESENTATION | &SqlState::NUMERIC_VALUE_OUT_OF_RANGE,
                ) => Self::Invalid("key value does not match the PostgreSQL column type"),
                Some(&SqlState::INSUFFICIENT_PRIVILEGE) => Self::Denied,
                Some(&SqlState::UNDEFINED_TABLE | &SqlState::INVALID_SCHEMA_NAME) => Self::Unknown,
                Some(_) => Self::Conflict,
                None => Self::Unavailable,
            },
        }
    }
}
