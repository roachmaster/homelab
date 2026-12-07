//! Post-fix evidence admission and the lock held through workflow recovery.

use forge_work::native_ci_postfix::{PostfixEventLock, PostfixLedgerPort};
use forge_work::WorkError;
use uuid::Uuid;

use crate::boot::compose_postfix_ledger;
use crate::config::PgConfig;
use crate::dao::PostfixLedgerDao;

pub struct PgPostfixLedger {
    dao: PostfixLedgerDao,
}

impl PgPostfixLedger {
    pub fn new(config: PgConfig) -> Self {
        compose_postfix_ledger(config)
    }

    pub(crate) fn with_dao(dao: PostfixLedgerDao) -> Self {
        Self { dao }
    }
}

/// Holds the evidence lock until the workflow transaction finishes.
pub struct PgPostfixEventLock {
    _guard: Box<dyn Send>,
    event_id: Uuid,
    source_digest: String,
}

impl PostfixEventLock for PgPostfixEventLock {
    fn event_id(&self) -> Uuid {
        self.event_id
    }

    fn source_digest(&self) -> &str {
        &self.source_digest
    }
}

impl PostfixLedgerPort for PgPostfixLedger {
    fn acquire(
        &self,
        owner: &str,
        project: &str,
        workflow_id: Uuid,
        review_id: Uuid,
        event_id: Uuid,
    ) -> Result<Box<dyn PostfixEventLock>, WorkError> {
        let observation = self
            .dao
            .acquire(owner, project, workflow_id, review_id, event_id)
            .map_err(WorkError::store)?
            .ok_or_else(|| WorkError::rejected(409, "retry_exhausted"))?;
        Ok(Box::new(PgPostfixEventLock {
            _guard: observation.guard,
            event_id,
            source_digest: observation.value,
        }))
    }
}
