//! Injects external workflow transactions and binds their owner scope.

use serde_json::Value;
use std::sync::Arc;

use forge_work::external_tx::{ExternalTx, ExternalTxFactory};
use forge_work::work_error::WorkError;

use crate::dao::WorkflowTransactions;
use crate::io_client::{TransactionClient, TransactionMode};
use crate::tx::Tx;
use crate::work_common::work_err;

pub struct PgExternalTxFactory {
    transactions: WorkflowTransactions,
    owner: String,
}

impl PgExternalTxFactory {
    pub fn new(transactions: Arc<dyn TransactionClient>, owner: String) -> Self {
        Self {
            transactions: WorkflowTransactions::new(transactions),
            owner,
        }
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }
}

impl ExternalTxFactory for PgExternalTxFactory {
    fn run(
        &self,
        read_only: bool,
        body: &mut dyn FnMut(&mut dyn ExternalTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let owner = self.owner.clone();
        self.transactions.run_work(TransactionMode::Default, |tx| {
            if read_only {
                tx.call_void("SET TRANSACTION READ ONLY", &[])
                    .map_err(work_err)?;
            }
            // work_external_workflow._transaction's local
            // timeouts (the WorkStore's are 5s; the external
            // store sets 4s).
            tx.call_void("SET LOCAL lock_timeout='4s'", &[])
                .map_err(work_err)?;
            tx.call_void("SET LOCAL statement_timeout='10s'", &[])
                .map_err(work_err)?;
            let mut handle = scoped_external(tx, &owner);
            body(&mut handle)
        })
    }
}

pub(crate) struct ExternalTxImpl<'x, 't, 'c, 'o> {
    pub(super) tx: &'x mut Tx<'t, 'c>,
    pub(super) owner: &'o str,
}

/// Binds external statements to the caller's existing transaction.
pub(crate) fn scoped_external<'x, 't, 'c, 'o>(
    tx: &'x mut Tx<'t, 'c>,
    owner: &'o str,
) -> ExternalTxImpl<'x, 't, 'c, 'o> {
    ExternalTxImpl { tx, owner }
}
