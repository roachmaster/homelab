//! Grants exact schema administration privileges to verified subjects.

use super::strategies::prepare_admin;
use crate::dao::AdminDao;
use crate::task::{AdminError, AdminInput, AdminOperation, AdminOutcome, AdminTarget};
use std::collections::BTreeSet;

#[derive(Clone)]
pub struct AdminGrant {
    pub subject: String,
    pub target: AdminTarget,
    pub operations: BTreeSet<AdminOperation>,
}

pub(crate) struct AdminManager {
    grants: Vec<AdminGrant>,
    dao: AdminDao,
}

impl AdminManager {
    pub(crate) fn new(grants: Vec<AdminGrant>, dao: AdminDao) -> Self {
        Self { grants, dao }
    }

    pub(crate) fn admits(&self, subject: &str, operation: AdminOperation) -> bool {
        self.grants
            .iter()
            .any(|grant| grant.subject == subject && grant.operations.contains(&operation))
    }

    pub(crate) fn run(&self, input: AdminInput) -> Result<AdminOutcome, AdminError> {
        let operation = input.request.action.operation();
        if !self.grants.iter().any(|grant| {
            grant.subject == input.subject
                && grant.target == input.request.target
                && grant.operations.contains(&operation)
        }) {
            return Err(AdminError::Denied);
        }
        let plan = prepare_admin(input.request)?;
        self.dao.execute(plan)
    }
}
