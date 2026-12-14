//! Port for recording verifier-produced Stage-1 evidence against admitted orchestration state.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Authority-stamped request for Stage-1 evidence, nested in native verifier packets.
pub const STAGE1_STAMP_FIELD: &str = "stage1_evidence";

/// Dispatch authority read from a single orchestration snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage1Head {
    pub policy_version: String,
    pub expected_version: i64,
    pub expected_last_seq: i64,
    pub expected_policy_digest: String,
}

/// Identity and authority for a Stage-1 evidence delivery.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRequest {
    pub action_id: String,
    pub orchestration_correlation_id: String,
    pub candidate_commit: String,
    pub candidate_tree_sha: String,
    pub policy_version: String,
    pub expected_version: i64,
    pub expected_last_seq: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_policy_digest: Option<String>,
}

impl ActionRequest {
    /// Decode a present wire stamp. An explicit null or incomplete tuple is invalid.
    pub fn decode_stamp(value: serde_json::Value) -> Result<Self, &'static str> {
        let stamp: Self = serde_json::from_value(value).map_err(|_| "invalid_stage1_stamp")?;
        if stamp.policy_version.trim().is_empty()
            || stamp.policy_version.len() > 128
            || stamp.expected_version < 1
            || stamp.expected_last_seq < 1
            || !stamp
                .expected_policy_digest
                .as_deref()
                .is_some_and(|digest| {
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
        {
            return Err("invalid_stage1_stamp");
        }
        Ok(stamp)
    }
}

/// Snapshot issued by the admitting authority for one evidence append.
/// Consumers must obtain this from trusted dispatch state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage1RunBinding {
    pub action_id: String,
    pub orchestration_correlation_id: String,
    pub candidate_commit: String,
    pub candidate_tree_sha: String,
    pub policy_version: String,
    pub expected_version: i64,
    pub expected_last_seq: i64,
    pub expected_policy_digest: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage1EvidenceRule {
    UnitTestRun,
    ComponentTestReport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage1Verdict {
    Passed,
    Failed,
}

/// JSON payload consumed by the branch guardian.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stage1Report {
    pub schema_version: u16,
    pub policy_version: String,
    pub suite: String,
    pub execution_profile: String,
    pub candidate_tree_sha: String,
    pub result: Stage1Verdict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppendStage1Evidence {
    pub binding: Stage1RunBinding,
    pub rule: Stage1EvidenceRule,
    /// Stable across retries of the same evidence delivery.
    pub sub_event_id: String,
    pub idempotency_key: String,
    pub locator: String,
    pub report: Stage1Report,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage1AppendReceipt {
    pub version: i64,
    pub seq: i64,
    pub authenticated_verifier: String,
    pub artifact_sha256: String,
    pub frozen_policy_digest: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage1AppendError {
    Authentication,
    MissingBinding,
    BindingMismatch,
    DuplicateDelivery,
    HeadConflict,
    Transport,
}

impl fmt::Display for Stage1AppendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Authentication => "Stage-1 verifier authentication or authorization failed",
            Self::MissingBinding => "Stage-1 run has no admitted orchestration binding",
            Self::BindingMismatch => "Stage-1 evidence does not match the admitted binding",
            Self::DuplicateDelivery => "Stage-1 evidence delivery was already recorded",
            Self::HeadConflict => "Stage-1 orchestration head has changed",
            Self::Transport => "Stage-1 evidence store could not complete the request",
        })
    }
}

impl std::error::Error for Stage1AppendError {}

pub trait Stage1EvidenceAppend: Send + Sync {
    /// Append with the implementation's authenticated verifier identity.
    /// Reject binding mismatches before changing durable state.
    fn append(
        &self,
        command: &AppendStage1Evidence,
    ) -> Result<Stage1AppendReceipt, Stage1AppendError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_matches_the_guardian_wire_contract() {
        let candidate_tree_sha = "a".repeat(40);
        for (result, expected) in [
            (Stage1Verdict::Passed, "passed"),
            (Stage1Verdict::Failed, "failed"),
        ] {
            let report = Stage1Report {
                schema_version: 1,
                policy_version: "policy-1".into(),
                suite: "stage1-unit".into(),
                execution_profile: "in-memory".into(),
                candidate_tree_sha: candidate_tree_sha.clone(),
                result,
            };
            assert_eq!(
                serde_json::to_value(report).unwrap(),
                json!({
                    "schema_version": 1,
                    "policy_version": "policy-1",
                    "suite": "stage1-unit",
                    "execution_profile": "in-memory",
                    "candidate_tree_sha": candidate_tree_sha,
                    "result": expected
                })
            );
        }
    }
}
