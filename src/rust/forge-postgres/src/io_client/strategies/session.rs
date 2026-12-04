//! Native PostgreSQL lifetime, owner binding, and statement execution.

use super::workflow_transaction::{execute_statement, NativeStatements};
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{
    SessionClient, Statement, StatementClient, StatementResult, TransactionBody, TransactionMode,
};
use crate::tx::Tx;
use tokio::runtime::{Builder, Runtime};
use tokio_postgres::Client;

pub(super) struct NativeSession {
    owner: String,
    runtime: Runtime,
    client: Client,
}

impl NativeSession {
    pub(super) fn connect(config: PgConfig) -> Result<Self, AdapterError> {
        config.validate()?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| AdapterError::Protocol(error.to_string()))?;
        let (client, connection) = runtime.block_on(super::open(&config.to_tokio_config()))?;
        runtime.spawn(async move {
            let _ = connection.await;
        });
        let timeout = format!(
            "SET statement_timeout = '{}s'",
            config.statement_timeout.as_secs()
        );
        runtime.block_on(client.batch_execute(&timeout))?;
        let mut session = Self {
            owner: config.owner,
            runtime,
            client,
        };
        Tx::new(&mut session).call_scalar::<i32>("SELECT 1", &[])?;
        Ok(session)
    }

    pub(super) fn set_gpu_lock_timeout(&self) -> Result<(), AdapterError> {
        Ok(self
            .runtime
            .block_on(self.client.batch_execute("SET lock_timeout='4s'"))?)
    }

    /// Supplies the connection to the native held-lock strategy.
    pub(super) fn raw(&self) -> (&Client, &Runtime) {
        (&self.client, &self.runtime)
    }
}

impl StatementClient for NativeSession {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let owner = &self.owner;
        let client = &mut self.client;
        self.runtime.block_on(async {
            let tx = client.transaction().await?;
            tx.execute(
                "SELECT set_config('forge.coding_owner', $1, true)",
                &[owner],
            )
            .await?;
            let response = execute_statement(&tx, statement).await?;
            tx.commit().await?;
            Ok(response)
        })
    }
}

impl SessionClient for NativeSession {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let owner = &self.owner;
        let runtime = self.runtime.handle().clone();
        let client = &mut self.client;
        self.runtime.block_on(async {
            let tx = client.transaction().await?;
            if mode == TransactionMode::RepeatableRead {
                tx.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                    .await?;
            }
            tx.execute(
                "SELECT set_config('forge.coding_owner', $1, true)",
                &[owner],
            )
            .await?;
            {
                let mut statements = NativeStatements { tx: &tx, runtime };
                let mut scope = Tx::new(&mut statements);
                tokio::task::block_in_place(|| body(&mut scope))?;
            }
            tx.commit().await?;
            Ok(())
        })
    }
}
