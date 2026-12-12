//! Trusted-delivery action tests, grouped by the action they
//! prove. Shared fixtures live in `support`; each sibling file
//! covers one action family. The `#[path]` workflow suites stay
//! beside this file and share the same fixtures.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::*;
use crate::publication::publication_clients::{
    CommandExecutor, PublicationError, PublicationResult,
};
use crate::publication::trusted_delivery::{DeliveryConfig, DeliveryResult, MemoryCiVerifier};

#[path = "actions_test/support.rs"]
mod support;

use support::{
    cancel_request, lease_ok, merge_request, port_with_head, preparation_request, valid_merge,
    verify_request, CommandStep, DeliveryFixture, ACTION, ADVANCED, BASE, CANCEL, CANDIDATE,
    CORRELATION, PREPARE, REMOTE, TREE,
};

#[path = "actions_test/branch_scope.rs"]
mod branch_scope;
#[path = "actions_test/merge.rs"]
mod merge;
#[path = "actions_test/merge_cleanup.rs"]
mod merge_cleanup;
#[path = "actions_test/preparation.rs"]
mod preparation;
#[path = "actions_test/source_head.rs"]
mod source_head;
#[path = "actions_test/verify.rs"]
mod verify;

#[path = "verification_workflow_tests.rs"]
mod verification_workflow_tests;

#[path = "actions_test/cancellation.rs"]
mod cancellation;

#[path = "candidate_workflow_tests.rs"]
mod candidate_workflow_tests;

#[path = "worker_flow_tests.rs"]
mod worker_flow_tests;

#[path = "release_baseline_tests.rs"]
mod release_baseline;

#[path = "merge_line_coverage_tests.rs"]
mod line_coverage;
