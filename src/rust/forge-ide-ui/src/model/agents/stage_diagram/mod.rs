//! Bounded monotonic event-stream stage trace and visual diagram projection.
//! Authoritative current state comes from `WorkTaskDetail`; visited stages,
//! loops and timestamps come strictly from provenance-verified `WorkLogEvent`s.

mod helpers;
mod standalone;
mod trace;
mod workflow;

pub(super) use trace::{is_linked_reviewer_task, is_workflow_root_task, StageTrace};
