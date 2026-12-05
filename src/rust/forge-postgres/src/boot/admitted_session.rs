//! Hold schema admission for the complete unit of business work on one connection.
use crate::dao::schema_admission;
use crate::io_client::{
    complete_transaction, SessionClient, Statement, StatementClient, StatementResult,
    TransactionBody, TransactionMode,
};
use crate::{tx::Tx, AdapterError};

pub(super) struct AdmittedSession(Option<Box<dyn SessionClient>>);
impl AdmittedSession {
    pub(super) fn new(session: Box<dyn SessionClient>) -> Self {
        Self(Some(session))
    }
}
impl StatementClient for AdmittedSession {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError> {
        complete_transaction(
            |tx| tx.execute(statement),
            |body| self.transaction(TransactionMode::Default, body),
        )
    }
}
impl SessionClient for AdmittedSession {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut session = self
            .0
            .take()
            .ok_or_else(|| AdapterError::Unavailable("schema gate connection closed".into()))?;
        // Repeatable read selects its snapshot before the first business callback.
        // Acquire ahead of BEGIN so it cannot see an ABI from before a committed migration.
        // On ambiguous acquire/unlock, dropping the physical session releases any residual lock.
        if mode == TransactionMode::RepeatableRead {
            let gate = Tx::new(session.as_mut()).call_bool(
                "SELECT pg_catalog.pg_try_advisory_lock_shared(20261111,1)",
                &[],
            )?;
            if !gate {
                self.0 = Some(session);
                return Err(AdapterError::Unavailable(
                    "schema migration in progress".into(),
                ));
            }
        }
        let outcome = session.transaction(mode, &mut |tx| {
            schema_admission::admit(tx)?;
            body(tx)
        });
        if mode == TransactionMode::RepeatableRead
            && !Tx::new(session.as_mut()).call_bool(
                "SELECT pg_catalog.pg_advisory_unlock_shared(20261111,1)",
                &[],
            )?
        {
            return Err(AdapterError::Unavailable(
                "schema gate ownership lost".into(),
            ));
        }
        self.0 = Some(session);
        outcome
    }
}
