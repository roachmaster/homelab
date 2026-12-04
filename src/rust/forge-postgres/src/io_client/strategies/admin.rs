//! Executes prepared administration statements in one guarded transaction.

use super::transaction::{transact, NativeError, TransactionMode};
use crate::dao::{execute_admin, AdminStatements};
use crate::io_client::{AdminQuery, BoundDelete};
use crate::task::{AdminError, AdminOutcome};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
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
            async move |tx| execute_admin(&PostgresStatements(tx), operation).await,
        )
    }
}

struct PostgresStatements<'a, 'db>(&'a Transaction<'db>);

impl AdminStatements for PostgresStatements<'_, '_> {
    async fn execute(&self, sql: &str) -> Result<(), AdminError> {
        self.0
            .execute(sql, &[])
            .await
            .map_err(NativeError::Database)?;
        Ok(())
    }

    async fn table_is_safe(&self, sql: &str, target: &str) -> Result<bool, AdminError> {
        self.0
            .query_one(sql, &[&target])
            .await
            .map_err(NativeError::Database)?
            .try_get(0)
            .map_err(|_| AdminError::Unavailable)
    }

    async fn primary_key(
        &self,
        sql: &str,
        target: &str,
    ) -> Result<Vec<(String, String)>, AdminError> {
        Ok(self
            .0
            .query(sql, &[&target])
            .await
            .map_err(NativeError::Database)?
            .into_iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
            .collect::<Result<_, tokio_postgres::Error>>()
            .map_err(NativeError::Database)?)
    }

    async fn delete(
        &self,
        statement: BoundDelete,
    ) -> Result<Option<BTreeMap<String, String>>, AdminError> {
        let parameters: Vec<&(dyn ToSql + Sync)> = statement
            .values
            .iter()
            .map(|value| value as &(dyn ToSql + Sync))
            .collect();
        let row = self
            .0
            .query_opt(&statement.sql, &parameters)
            .await
            .map_err(NativeError::Database)?;
        Ok(row
            .map(|row| {
                statement
                    .names
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| Ok((name, row.try_get(index)?)))
                    .collect::<Result<_, tokio_postgres::Error>>()
            })
            .transpose()
            .map_err(NativeError::Database)?)
    }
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
