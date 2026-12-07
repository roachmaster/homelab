//! Partial updates guarded by the caller's expected revision.

use super::super::{crud_strategy::CrudStrategy, CrudPlan, ResourcePolicy};
use crate::task::{CrudAction, CrudError};
use crate::util::valid_fields;

pub(in crate::manager) struct RevisionUpdate;

impl CrudStrategy for RevisionUpdate {
    fn prepare(&self, action: CrudAction, policy: &ResourcePolicy) -> Result<CrudPlan, CrudError> {
        match action {
            CrudAction::Update {
                id,
                expected_revision,
                fields,
            } if !id.is_nil() && expected_revision > 0 && valid_fields(&fields, &policy.fields) => {
                Ok(CrudPlan::Update {
                    id,
                    revision: expected_revision,
                    fields,
                })
            }
            _ => Err(CrudError::Invalid),
        }
    }
}
