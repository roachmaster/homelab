//! Admission, owner control, workflow decisions, and workspace strategies.

mod external_workflow;
pub mod work_admission;
pub mod work_admission_ops;
pub mod work_admission_resume;
pub mod work_admission_submit;
pub mod work_control;
pub mod work_control_policy;
pub mod work_decision;
pub mod work_decision_more;
pub mod work_decision_plan;
pub mod work_decision_review;
pub mod work_read;
pub mod work_read_cicd;
pub mod work_read_events;
pub mod work_read_get;
pub mod work_read_list;
pub mod work_read_result;
pub mod workspace_store;

pub mod work_catalog;

#[cfg(test)]
#[path = "tests/work_admission_offline.rs"]
mod work_admission_offline;
#[cfg(test)]
#[path = "tests/work_decision_offline.rs"]
mod work_decision_offline;
#[cfg(test)]
#[path = "tests/work_read_catalog_offline.rs"]
mod work_read_catalog_offline;
