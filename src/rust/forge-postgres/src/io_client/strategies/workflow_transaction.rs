//! Drives prepared DAO requests over one native transaction.

use super::PgSession;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{
    Statement, StatementClient, StatementKind, StatementProvider, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};

pub(crate) struct NativeTransactionClient {
    config: PgConfig,
}

impl NativeTransactionClient {
    pub(crate) fn new(config: PgConfig) -> Self {
        Self { config }
    }
}

impl TransactionClient for NativeTransactionClient {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut session = PgSession::connect(self.config.clone())?;
        match mode {
            TransactionMode::Default => session.in_tx(body),
            TransactionMode::RepeatableRead => session.in_tx_repeatable(body),
        }
    }
}

pub(crate) struct NativeStatements<'a, 'db> {
    pub(crate) tx: &'a tokio_postgres::Transaction<'db>,
    pub(crate) runtime: tokio::runtime::Handle,
}

impl StatementClient for NativeStatements<'_, '_> {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let Statement {
            sql,
            parameters,
            kind,
        } = request;
        self.runtime.block_on(async {
            let response = match kind {
                StatementKind::OptionalRow => StatementResult::OptionalRow(
                    self.tx.query_opt(sql, parameters).await?.map(Into::into),
                ),
                StatementKind::Rows => StatementResult::Rows(
                    self.tx
                        .query(sql, parameters)
                        .await?
                        .into_iter()
                        .map(Into::into)
                        .collect(),
                ),
                StatementKind::Execute => {
                    StatementResult::Affected(self.tx.execute(sql, parameters).await?)
                }
            };
            Ok(response)
        })
    }
}
impl StatementProvider for NativeTransactionClient {
    fn acquire(&self) -> Result<Box<dyn StatementClient>, AdapterError> {
        Ok(Box::new(PgSession::connect(self.config.clone())?))
    }
}
