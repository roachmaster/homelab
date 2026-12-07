//! An authorized operation on a validated, quoted target.

use crate::task::AdminAction;

pub(crate) struct AdminPlan {
    pub(crate) target: String,
    pub(crate) action: AdminAction,
}
