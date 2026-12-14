//! Binds verifier output to an authority-stamped Stage-1 request before append.

use forge_ci_common::stage1_evidence::{
    ActionRequest, AppendStage1Evidence, Stage1AppendError, Stage1AppendReceipt,
    Stage1EvidenceAppend, Stage1EvidenceRule, Stage1Report, Stage1RunBinding,
};
use std::sync::Arc;

pub struct Stage1EvidenceDelivery {
    pub rule: Stage1EvidenceRule,
    pub sub_event_id: String,
    pub idempotency_key: String,
    pub locator: String,
    pub report: Stage1Report,
}

#[derive(Clone)]
pub struct Stage1EvidenceRecorder {
    append: Arc<dyn Stage1EvidenceAppend>,
}

impl Stage1EvidenceRecorder {
    pub fn new(append: Arc<dyn Stage1EvidenceAppend>) -> Self {
        Self { append }
    }

    pub fn record(
        &self,
        request: &ActionRequest,
        evidence: Stage1EvidenceDelivery,
    ) -> Result<Stage1AppendReceipt, Stage1AppendError> {
        if request.policy_version.trim().is_empty()
            || request.expected_version < 1
            || request.expected_last_seq < 1
        {
            return Err(Stage1AppendError::MissingBinding);
        }
        if evidence.report.policy_version != request.policy_version
            || evidence.report.candidate_tree_sha != request.candidate_tree_sha
        {
            return Err(Stage1AppendError::BindingMismatch);
        }

        self.append.append(&AppendStage1Evidence {
            binding: Stage1RunBinding {
                action_id: request.action_id.clone(),
                orchestration_correlation_id: request.orchestration_correlation_id.clone(),
                candidate_commit: request.candidate_commit.clone(),
                candidate_tree_sha: request.candidate_tree_sha.clone(),
                policy_version: request.policy_version.clone(),
                expected_version: request.expected_version,
                expected_last_seq: request.expected_last_seq,
                expected_policy_digest: request.expected_policy_digest.clone(),
            },
            rule: evidence.rule,
            sub_event_id: evidence.sub_event_id,
            idempotency_key: evidence.idempotency_key,
            locator: evidence.locator,
            report: evidence.report,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_ci_common::stage1_evidence::Stage1Verdict;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeAppend(Mutex<Vec<AppendStage1Evidence>>);

    impl Stage1EvidenceAppend for FakeAppend {
        fn append(
            &self,
            command: &AppendStage1Evidence,
        ) -> Result<Stage1AppendReceipt, Stage1AppendError> {
            self.0.lock().unwrap().push(command.clone());
            Ok(Stage1AppendReceipt {
                version: 2,
                seq: 2,
                authenticated_verifier: "forge-ci-verifier".into(),
                artifact_sha256: "b".repeat(64),
                frozen_policy_digest: "c".repeat(64),
            })
        }
    }

    #[test]
    fn stage1_admission_requires_the_complete_stamp_before_append() {
        let append = Arc::new(FakeAppend::default());
        let verifier = Stage1EvidenceRecorder::new(append.clone());
        let dispatch = json!({
            "action_id": "b1d1a4eb-1a55-4727-bd2a-3e7d16af1812",
            "orchestration_correlation_id": "d4711328-c156-474e-8e09-2a8d4432d229",
            "candidate_commit": "a".repeat(40),
            "candidate_tree_sha": "b".repeat(40),
            "policy_version": "stage1-1",
            "expected_version": 1,
            "expected_last_seq": 1
        });
        let delivery = || Stage1EvidenceDelivery {
            rule: Stage1EvidenceRule::UnitTestRun,
            sub_event_id: "223c3334-f168-405a-bc4a-70b6dcbd161a".into(),
            idempotency_key: "stage1-unit".into(),
            locator: "stage1/unit".into(),
            report: Stage1Report {
                schema_version: 1,
                policy_version: "stage1-1".into(),
                suite: "unit".into(),
                execution_profile: "stage1".into(),
                candidate_tree_sha: "b".repeat(40),
                result: Stage1Verdict::Passed,
            },
        };
        let admit = |raw| {
            let request =
                serde_json::from_value(raw).map_err(|_| Stage1AppendError::MissingBinding)?;
            verifier.record(&request, delivery())
        };

        for field in ["policy_version", "expected_version", "expected_last_seq"] {
            let mut missing = dispatch.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert_eq!(admit(missing), Err(Stage1AppendError::MissingBinding));
            assert!(append.0.lock().unwrap().is_empty());
        }

        assert_eq!(admit(dispatch).unwrap().version, 2);
        let calls = append.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].binding.policy_version, "stage1-1");
        assert_eq!(calls[0].binding.expected_version, 1);
        assert_eq!(calls[0].binding.expected_last_seq, 1);
        assert_eq!(calls[0].binding.expected_policy_digest, None);
    }
}
