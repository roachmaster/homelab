//! Verify frozen daemon composition with an injected in-memory append port.

use super::create;
use forge_ci::service::boot::register;
use forge_ci::service::config::ServiceConfig;
use forge_ci::verifier::Stage1EvidenceDelivery;
use forge_ci_common::stage1_evidence::{
    ActionRequest, AppendStage1Evidence, Stage1AppendError, Stage1AppendReceipt,
    Stage1EvidenceAppend, Stage1EvidenceRule, Stage1Report, Stage1Verdict,
};
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::MemoryFsClient;
use forge_clients::process::MemoryProcessSession;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use std::sync::Arc;

struct FakeAppend;

impl Stage1EvidenceAppend for FakeAppend {
    fn append(
        &self,
        command: &AppendStage1Evidence,
    ) -> Result<Stage1AppendReceipt, Stage1AppendError> {
        Ok(Stage1AppendReceipt {
            version: command.binding.expected_version + 1,
            seq: command.binding.expected_last_seq + 1,
            authenticated_verifier: "memory-verifier".into(),
            artifact_sha256: "a".repeat(64),
            frozen_policy_digest: "b".repeat(64),
        })
    }
}

#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let mut config = ServiceConfig::default_for_state_dir("/test/forge-ci", "boot-test-token-1234");
    config.bind_addr.set_port(0);
    let clients = FacadeConfig::empty()
        .with_fs(CoreMode::memory(MemoryFsClient::new()))
        .with_process_session(CoreMode::memory(MemoryProcessSession::new()));
    let frozen = Registry::new()
        .register(register_clients(clients).unwrap())
        .unwrap()
        .register(register(config).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), clients), recipe) = frozen.into_factories();
    let runtime = create(
        recipe,
        clients.create().unwrap(),
        Some(Arc::new(FakeAppend)),
    )
    .unwrap();
    let request = ActionRequest {
        action_id: uuid::Uuid::new_v4().to_string(),
        orchestration_correlation_id: uuid::Uuid::new_v4().to_string(),
        candidate_commit: "c".repeat(40),
        candidate_tree_sha: "d".repeat(40),
        policy_version: "stage1-1".into(),
        expected_version: 3,
        expected_last_seq: 5,
        expected_policy_digest: None,
    };
    let receipt = runtime
        .stage1_evidence()
        .unwrap()
        .record(
            &request,
            Stage1EvidenceDelivery {
                rule: Stage1EvidenceRule::UnitTestRun,
                sub_event_id: uuid::Uuid::new_v4().to_string(),
                idempotency_key: "boot-unit".into(),
                locator: "stage1/unit/boot".into(),
                report: Stage1Report {
                    schema_version: 1,
                    policy_version: request.policy_version.clone(),
                    suite: "unit".into(),
                    execution_profile: "stage1".into(),
                    candidate_tree_sha: request.candidate_tree_sha.clone(),
                    result: Stage1Verdict::Passed,
                },
            },
        )
        .unwrap();
    assert_eq!(receipt.authenticated_verifier, "memory-verifier");
    assert_eq!((receipt.version, receipt.seq), (4, 6));
}
