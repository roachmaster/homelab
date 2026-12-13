//! Work admission, with optional native execution and publication components.
pub mod agent_handoff;
pub mod artifact_identity;
pub mod boot;
pub mod branch_guardian;
pub mod branch_publish;
pub mod branch_scope;
pub mod canonical;
pub mod catalog;
pub mod context_recovery;
pub mod control_replay;
pub mod decision_requests;
pub mod defect;
pub mod diagnostic;
pub mod drive_packet;
pub mod event_delivery;
pub mod event_projection;
pub mod execution_policy;
pub mod external_dto;
pub mod external_grants;
pub mod external_identity;
pub mod external_overrides;
pub mod external_recovery;
pub mod external_review;
pub mod external_step;
pub mod external_tx;
pub mod external_workflow;
pub mod feedback;
pub mod flow_config;
pub mod github_ingress;
pub mod handoff_context;
pub mod kernel;
pub mod model_route;
pub mod muse_intake;
pub mod native_ci_completion;
pub mod native_ci_postfix;
pub mod operator_dtos;
pub mod owner_control;
pub mod owner_reverification;
pub mod peer_review;
pub mod pinned_recipe;
pub mod plan_lineage;
pub mod port_admission;
pub mod port_decision;
pub mod port_read;
pub mod quota_diagnostics;
pub mod recovery_contract;
pub mod release_publication;
pub mod release_staging;
pub mod retry_events;
pub mod retry_policy;
pub mod reviewer_correction;
pub mod revival;
pub mod routes_admission;
pub mod routes_decision;
pub mod routes_read;
pub mod strict_json;
pub mod superseding_classify;
pub mod superseding_review;
pub mod validation;
pub mod work_actors;
pub mod work_api;
pub mod work_config;
pub mod work_error;
pub mod work_events;
pub mod work_payload;
pub mod work_queue;
pub mod work_requests;
pub mod work_response;
pub mod work_service;
pub mod work_types;
pub mod workflow;
pub mod workflow_continuation;
pub mod workflow_factory;
pub mod workflow_feedback;
pub mod workflow_ingress;
pub mod workflow_policy;
pub mod workflow_transition;
pub mod workflow_tx;

#[cfg(feature = "worker")]
#[path = "../worker/src/mod.rs"]
pub mod worker;

#[cfg(feature = "publication")]
#[path = "../publication/src/mod.rs"]
pub mod publication;

pub use boot::{register_catalog, WorkCatalogFactory};
pub use catalog::WorkCatalog;
pub use port_admission::WorkAdmissionPort;
pub use port_decision::WorkDecisionPort;
pub use port_read::WorkReadPort;
pub use work_actors::{Actor, ActorKind, Cause};
pub use work_error::WorkError;
pub use work_events::EventKind;
pub use work_payload::{WorkCategory, WorkKind, WorkPayload};
pub use work_response::{WorkContext, WorkResponse};
pub use work_service::{work_bridge, WorkAdmissionPolicy, WorkBridge};
pub use work_types::{ControlOutcome, PolicyIdentity, TaskSummary, TaskView};

#[cfg(test)]
mod external_offline_tests;
#[cfg(test)]
mod external_step_offline_tests;
#[cfg(test)]
mod offline_batch7c_internal_tests;
#[cfg(test)]
mod offline_batch7d_internal_tests;
#[cfg(test)]
mod offline_workflow_coverage_tests;
#[cfg(test)]
mod workflow_offline_tests;
#[cfg(test)]
mod workflow_recovery_offline_tests;
#[cfg(test)]
mod workflow_tx_double;
