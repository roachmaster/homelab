//! Trusted-delivery action tests, grouped by the action they
//! prove. Shared fixtures live in `support`; each sibling file
//! covers one action family. The `#[path]` workflow suites stay
//! beside this file and share the same fixtures.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::*;
use crate::publication_clients::{CommandExecutor, PublicationError, PublicationResult};
use crate::trusted_delivery::{DeliveryConfig, DeliveryResult, ForgeJenkinsPort};

mod support;

pub use support::{
    cancel_request, lease_ok, merge_request, port_with_head, preparation_request, valid_merge,
    verify_request, CommandStep, DeliveryFixture, ACTION, ADVANCED, BASE, CANCEL, CANDIDATE,
    CORRELATION, PREPARE, REMOTE, TREE,
};

mod merge_cleanup;
mod source_head;
mod preparation;
mod branch_scope;
mod verify;
mod merge;

#[path = "verification_workflow_tests.rs"]
mod verification_workflow_tests;

mod cancellation;

#[path = "candidate_workflow_tests.rs"]
mod candidate_workflow_tests;

#[path = "worker_flow_tests.rs"]
mod worker_flow_tests;

#[path = "release_baseline_tests.rs"]
mod release_baseline;

#[path = "merge_line_coverage_tests.rs"]
mod line_coverage;
