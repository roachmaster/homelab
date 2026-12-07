//! work_owner_control.py: explicit owner admission for one
//! exhausted, source-bound native code turn. This port is
//! never called by the automatic coordinator. It preserves
//! the spent repair ledger and old attempt/repair lineage;
//! the next worker receives genuine native workspace
//! feedback, not a substituted candidate-tree receipt.

use std::rc::Rc;

use crate::reviewer_correction::ReviewerCorrectionProvider;
use crate::workflow::WorkflowStore;

mod helpers;
mod resume;
mod review_decide;

pub use helpers::{
    followup_source_key, owner_source_key, verification_source_key, MAX_OWNER_SOURCE_ACTIONS,
    OWNER_CODE_FOLLOWUP, OWNER_CODE_RESUME, OWNER_VERIFY_RETRY,
};
pub(crate) use helpers::{
    is_hex, is_int, key_set, require_owner_capability, valid_key, verification_failure,
};

/// NativeOwnerControl: the ready narrow owner port. Never
/// called by the automatic coordinator.
pub struct OwnerControlProvider {
    flow: Rc<WorkflowStore>,
    correction: Option<Rc<ReviewerCorrectionProvider>>,
}

#[cfg(test)]
mod tests;
