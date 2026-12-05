//! Compose the database transport with the role's migration readiness check.
//! Administrative and project-specific sessions keep their existing contracts.
use crate::io_client::{
    SessionClient, SessionProvider, StatementClient, StatementProvider, TransactionBody,
    TransactionClient, TransactionMode,
};
use crate::{config::PgConfig, dao::schema_admission, error::AdapterError};
use std::sync::Arc;

pub(super) struct RuntimeSessions {
    io: Arc<dyn SessionProvider>,
    managed: bool,
}
impl RuntimeSessions {
    pub(super) fn new(config: &PgConfig, io: Arc<dyn SessionProvider>) -> Self {
        let managed = schema_admission::managed_role(&config.user);
        Self { io, managed }
    }
    fn open(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        let mut session = self.io.acquire()?;
        if self.managed {
            schema_admission::admit(session.as_mut())?;
            return Ok(Box::new(super::admitted_session::AdmittedSession::new(
                session,
            )));
        }
        Ok(session)
    }
}
impl SessionProvider for RuntimeSessions {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        self.open()
    }
}
impl StatementProvider for RuntimeSessions {
    fn acquire(&self) -> Result<Box<dyn StatementClient>, AdapterError> {
        Ok(self.open()?)
    }
}
impl TransactionClient for RuntimeSessions {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        self.open()?.transaction(mode, body)
    }
}

#[cfg(test)]
#[path = "tests/schema_sessions.rs"]
mod tests;
