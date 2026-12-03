//! Drives prepared DAO requests over one native transaction.

use super::session::NativeSession;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{
    SessionClient, SessionProvider, Statement, StatementClient, StatementKind, StatementProvider,
    StatementResult, TransactionBody, TransactionClient, TransactionMode,
};

pub(crate) struct NativeTransactionClient {
    config: PgConfig,
    gpu_lock_timeout: bool,
}

impl NativeTransactionClient {
    pub(crate) fn new(config: PgConfig) -> Self {
        Self {
            config,
            gpu_lock_timeout: false,
        }
    }

    pub(crate) fn gpu(config: PgConfig) -> Self {
        Self {
            config,
            gpu_lock_timeout: true,
        }
    }

    fn open(&self) -> Result<NativeSession, AdapterError> {
        let session = NativeSession::connect(self.config.clone())?;
        if self.gpu_lock_timeout {
            session.set_gpu_lock_timeout()?;
        }
        Ok(session)
    }
}

impl TransactionClient for NativeTransactionClient {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        self.open()?.transaction(mode, body)
    }
}

pub(super) struct NativeStatements<'a, 'db> {
    pub(super) tx: &'a tokio_postgres::Transaction<'db>,
    pub(super) runtime: tokio::runtime::Handle,
}

impl StatementClient for NativeStatements<'_, '_> {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.runtime.block_on(execute_statement(self.tx, request))
    }
}

pub(super) async fn execute_statement(
    tx: &tokio_postgres::Transaction<'_>,
    request: Statement<'_>,
) -> Result<StatementResult, AdapterError> {
    Ok(match request.kind {
        StatementKind::OptionalRow => StatementResult::OptionalRow(
            tx.query_opt(request.sql, request.parameters)
                .await?
                .map(Into::into),
        ),
        StatementKind::Rows => StatementResult::Rows(
            tx.query(request.sql, request.parameters)
                .await?
                .into_iter()
                .map(Into::into)
                .collect(),
        ),
        StatementKind::Execute => {
            StatementResult::Affected(tx.execute(request.sql, request.parameters).await?)
        }
    })
}

impl StatementProvider for NativeTransactionClient {
    fn acquire(&self) -> Result<Box<dyn StatementClient>, AdapterError> {
        Ok(Box::new(self.open()?))
    }
}

impl SessionProvider for NativeTransactionClient {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(self.open()?))
    }
}
