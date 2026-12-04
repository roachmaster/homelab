//! Exact-row deletion selected by the reviewed resource policy.

use super::super::{crud_strategy::CrudStrategy, CrudPlan, ResourcePolicy};
use crate::task::{CrudAction, CrudError};

#[derive(Clone, Copy)]
pub(in crate::manager) enum Delete {
    Soft,
    Hard,
}

impl CrudStrategy for Delete {
    fn prepare(&self, action: CrudAction, _policy: &ResourcePolicy) -> Result<CrudPlan, CrudError> {
        match action {
            CrudAction::Delete { id } if !id.is_nil() => Ok(CrudPlan::Delete {
                id,
                soft: matches!(self, Self::Soft),
            }),
            _ => Err(CrudError::Invalid),
        }
    }
}
