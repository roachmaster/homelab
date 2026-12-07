//! Coordinator-owned, lease-fenced verification of a
//! confirmed main merge (work_post_merge). This does not
//! reopen the completed coding workflow or acquire
//! model/merge authority. The injected provider owns Jenkins
//! transport and submission journals; PostgreSQL owns the
//! action, frozen request, progress and remediation record.

mod evidence;
mod ports;
mod receipts;
mod request;
mod worker;

pub use ports::PostMergeProviderPort;
pub use ports::StageEvidenceContext;
pub use receipts::passed_receipt;
pub use receipts::stopped_receipt;
pub use request::validate_request;
pub use request::verification_action_id;
pub use request::REQUEST_KEYS;
pub use worker::PostMergeWorker;

#[cfg(test)]
use crate::publication::ci_contract::SCOPED_PROFILE;
#[cfg(test)]
use crate::publication::delivery_stores::{PostMergeStorePort, RequireLease};
#[cfg(test)]
use crate::publication::publication_clients::ProviderError;
#[cfg(test)]
use crate::publication::publication_config::PublicationConfig;
#[cfg(test)]
use crate::worker::diagnostic::diagnostic_text;
#[cfg(test)]
use evidence::{failed_check_diagnostic, validate_main_evidence};
#[cfg(test)]
use request::is_gate_contract;
#[cfg(test)]
use serde_json::{json, Value};
#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use uuid::Uuid;

#[cfg(test)]
#[path = "post_merge_test.rs"]
mod tests;

#[cfg(test)]
#[path = "post_merge_runtime_tests.rs"]
mod runtime_tests;
