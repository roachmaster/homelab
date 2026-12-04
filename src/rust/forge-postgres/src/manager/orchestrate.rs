//! Authorizes the exact resource and delegates prepared plans to the DAO.

use super::{crud_strategy::CrudStrategy, strategies, CrudGrant, ResourcePolicy};
use crate::dao::CrudDao;
use crate::task::{CrudAction, CrudError, CrudInput, CrudOperation, CrudOutcome};
use std::collections::BTreeMap;

pub(crate) struct CrudManager {
    resources: BTreeMap<String, ResourcePolicy>,
    grants: Vec<CrudGrant>,
    dao: CrudDao,
}

impl CrudManager {
    pub(crate) fn new(
        resources: BTreeMap<String, ResourcePolicy>,
        grants: Vec<CrudGrant>,
        dao: CrudDao,
    ) -> Self {
        Self {
            resources,
            grants,
            dao,
        }
    }

    pub(crate) fn admits(&self, subject: &str, operation: CrudOperation) -> bool {
        self.grants
            .iter()
            .any(|grant| grant.subject == subject && grant.operations.contains(&operation))
    }

    pub(crate) fn run(&self, input: CrudInput) -> Result<CrudOutcome, CrudError> {
        let operation = input.request.action.operation();
        let grant = self
            .grants
            .iter()
            .find(|grant| {
                grant.subject == input.subject
                    && grant.resource == input.request.resource
                    && grant.operations.contains(&operation)
            })
            .ok_or(CrudError::Denied)?;
        let policy = self
            .resources
            .get(&grant.resource)
            .ok_or(CrudError::Unavailable)?;
        let strategy: &dyn CrudStrategy = match &input.request.action {
            CrudAction::Create { .. } => &strategies::Insert,
            CrudAction::Read { .. } => &policy.read,
            CrudAction::Update { .. } => &strategies::RevisionUpdate,
            CrudAction::Delete { .. } => &policy.delete,
        };
        let plan = strategy.prepare(input.request.action, policy)?;
        self.dao.execute(policy, &grant.owner, plan)
    }
}
