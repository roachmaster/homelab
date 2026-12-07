//! Pure strategy contract and the validated plans consumed by the DAO.

use super::ResourcePolicy;
use crate::task::{CrudAction, CrudError};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(super) trait CrudStrategy {
    fn prepare(&self, action: CrudAction, policy: &ResourcePolicy) -> Result<CrudPlan, CrudError>;
}

pub(crate) enum CrudPlan {
    Insert {
        id: Uuid,
        fields: BTreeMap<String, String>,
    },
    Lookup {
        id: Uuid,
    },
    Page {
        after: Option<Uuid>,
        limit: u32,
    },
    Update {
        id: Uuid,
        revision: i64,
        fields: BTreeMap<String, String>,
    },
    Delete {
        id: Uuid,
        soft: bool,
    },
}
