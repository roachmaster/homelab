//! Strict insertion using the declared writable fields.

use super::super::{crud_strategy::CrudStrategy, CrudPlan, ResourcePolicy};
use crate::task::{CrudAction, CrudError};
use crate::util::valid_fields;

pub(in crate::manager) struct Insert;

impl CrudStrategy for Insert {
    fn prepare(&self, action: CrudAction, policy: &ResourcePolicy) -> Result<CrudPlan, CrudError> {
        match action {
            CrudAction::Create { id, fields }
                if !id.is_nil() && valid_fields(&fields, &policy.fields) =>
            {
                Ok(CrudPlan::Insert { id, fields })
            }
            _ => Err(CrudError::Invalid),
        }
    }
}
