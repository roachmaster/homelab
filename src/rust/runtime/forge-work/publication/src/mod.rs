//! Publication and delivery for Forge work (the S4 slice:
//! work_ci_contract, work_verification, work_publication_*,
//! work_merge, work_post_merge, work_hosted_checks,
//! work_external_delivery, work_jenkins_lifecycle,
//! work_native_jenkins, work_delivery_*).
//!
//! Increment P1 (foundations): artifact/verification identities,
//! the closed v3 CI phase plan, the verification report
//! projection, the PID-1 verification launcher recipe, the
//! content identity contract and the read-only Jenkins observer.

pub mod artifact_identity;
pub mod artifact_source;
pub mod boot;
pub mod ci_contract;
pub mod ci_phases;
pub mod cicd_artifacts;
pub mod delivery_ops;
pub mod delivery_repair;
pub mod delivery_stores;
pub mod delivery_worker;
pub mod durable_files;
pub mod external_delivery;
pub mod external_identity;
pub mod external_verification;
mod historical_ast;
pub mod hosted_checks;
pub mod identity_contract;
pub mod identity_store;
pub mod jenkins_lifecycle;
pub mod jenkins_observer;
pub mod merge;
pub mod native_ci_proofs;
pub mod native_identity_provider;
pub mod native_jenkins;
pub mod native_repair;
pub mod pipeline_projection;
pub mod post_merge;
pub mod post_merge_provider;
#[allow(clippy::module_inception)]
pub mod publication;
pub mod publication_checks;
pub mod publication_clients;
pub mod publication_config;
pub mod source_revision;
pub mod strict_json;
pub mod trusted_delivery;
pub mod trusted_delivery_provider;
pub mod verification;
pub mod verifier_parity;

#[cfg(test)]
mod offline_batch6b_internal_tests;
#[cfg(test)]
mod offline_delivery_clients_tests;
#[cfg(test)]
mod offline_delivery_tests;
#[cfg(test)]
mod offline_jenkins_tests;
#[cfg(test)]
mod offline_native_jenkins_tests;
#[cfg(test)]
mod offline_proofs_tests;
#[cfg(test)]
mod offline_trusted_and_proofs_tests;
