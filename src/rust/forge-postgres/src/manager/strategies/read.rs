//! Owner-scoped lookup or ordered keyset page.

use super::super::{crud_strategy::CrudStrategy, CrudPlan, ResourcePolicy};
use crate::task::{CrudAction, CrudError};

#[derive(Clone, Copy)]
pub(in crate::manager) enum Read {
    Lookup,
    Page,
}

impl CrudStrategy for Read {
    fn prepare(&self, action: CrudAction, policy: &ResourcePolicy) -> Result<CrudPlan, CrudError> {
        let CrudAction::Read { id, after, limit } = action else {
            return Err(CrudError::Invalid);
        };
        match (self, id, after, limit) {
            (_, Some(id), None, None) if !id.is_nil() => Ok(CrudPlan::Lookup { id }),
            (Self::Page, None, after, limit) => {
                let limit = limit.unwrap_or(policy.max_page_size);
                if !(1..=policy.max_page_size).contains(&limit) {
                    return Err(CrudError::Invalid);
                }
                Ok(CrudPlan::Page { after, limit })
            }
            _ => Err(CrudError::Invalid),
        }
    }
}
