//! Corrective action contract for defects and Stage-4 repair intake.

use super::{valid_hex, DlqError, Uuid};
use crate::work_queue::StageFact;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DefectCode {
    #[serde(rename = "REQ-01")]
    Req01,
    #[serde(rename = "REQ-02")]
    Req02,
    #[serde(rename = "REQ-03")]
    Req03,
    #[serde(rename = "REQ-04")]
    Req04,
    #[serde(rename = "REQ-05")]
    Req05,
    #[serde(rename = "CMP-01")]
    Cmp01,
    #[serde(rename = "CMP-02")]
    Cmp02,
    #[serde(rename = "CMP-03")]
    Cmp03,
    #[serde(rename = "PLN-01")]
    Pln01,
    #[serde(rename = "PLN-02")]
    Pln02,
    #[serde(rename = "IMP-01")]
    Imp01,
    #[serde(rename = "IMP-02")]
    Imp02,
    #[serde(rename = "IMP-03")]
    Imp03,
    #[serde(rename = "TST-01")]
    Tst01,
    #[serde(rename = "TST-02")]
    Tst02,
    #[serde(rename = "TST-03")]
    Tst03,
    #[serde(rename = "TST-04")]
    Tst04,
    #[serde(rename = "INT-01")]
    Int01,
    #[serde(rename = "CFG-01")]
    Cfg01,
    #[serde(rename = "ENV-01")]
    Env01,
    #[serde(rename = "GOV-01")]
    Gov01,
    #[serde(rename = "GOV-02")]
    Gov02,
    #[serde(rename = "GOV-03")]
    Gov03,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefectStage {
    #[serde(rename = "stage1_verify", alias = "feature")]
    Feature,
    #[serde(rename = "stage2_main", alias = "main")]
    Main,
    #[serde(rename = "stage3_rc", alias = "rc")]
    Rc,
    #[serde(rename = "stage4_qa", alias = "qa")]
    Qa,
    Governance,
    Production,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectRca {
    pub rca_id: Uuid,
    pub defect_id: Option<Uuid>,
    pub work_item_id: Option<Uuid>,
    pub transition_block_decision_id: Option<Uuid>,
    pub project_alias: String,
    pub candidate_tree_sha: Option<String>,
    pub what_failed: String,
    pub introduced_in: String,
    pub discovery_source: String,
    pub caught_at_stage: DefectStage,
    pub expected_catch_stage: DefectStage,
    pub defect_codes: Vec<DefectCode>,
    pub escape_root_cause: String,
    pub stage_ratchet_test: String,
    pub evidence_artifact_sha256: Option<String>,
    pub created_by: String,
}

impl DefectRca {
    pub fn validate(&self) -> Result<(), DlqError> {
        if self.rca_id.is_nil()
            || self.defect_id.is_some_and(|id| id.is_nil())
            || self.work_item_id.is_some_and(|id| id.is_nil())
            || self
                .transition_block_decision_id
                .is_some_and(|id| id.is_nil())
            || (self.defect_id.is_none() && self.work_item_id.is_none())
            || (self.transition_block_decision_id.is_some()
                && (self.caught_at_stage != DefectStage::Qa
                    || self.work_item_id.is_none()
                    || self.candidate_tree_sha.is_none()))
            || !super::valid_project_alias(&self.project_alias)
            || self
                .candidate_tree_sha
                .as_ref()
                .is_some_and(|sha| !valid_hex(sha, 40))
            || self
                .evidence_artifact_sha256
                .as_ref()
                .is_some_and(|sha| !valid_hex(sha, 64))
        {
            return Err(DlqError::Invalid(
                "invalid RCA identity or evidence digest".into(),
            ));
        }
        for (name, value, limit) in [
            ("what_failed", &self.what_failed, 4096),
            ("introduced_in", &self.introduced_in, 256),
            ("discovery_source", &self.discovery_source, 128),
            ("escape_root_cause", &self.escape_root_cause, 4096),
            ("stage_ratchet_test", &self.stage_ratchet_test, 1024),
            ("created_by", &self.created_by, 128),
        ] {
            if value.trim().is_empty() || value.len() > limit || value.contains('\0') {
                return Err(DlqError::Invalid(format!("invalid RCA {name}")));
            }
        }
        let unique_codes: HashSet<_> = self.defect_codes.iter().collect();
        if unique_codes.is_empty() || unique_codes.len() != self.defect_codes.len() {
            return Err(DlqError::Invalid(
                "RCA requires distinct taxonomy codes".into(),
            ));
        }
        Ok(())
    }
}

/// The repair starts at queue intake and earns these facts on its own candidate.
pub const QA_REPAIR_REQUIRED_FACTS: [StageFact; 3] = [
    StageFact::Merged,
    StageFact::MainEmbeddedPassed,
    StageFact::RcPassed,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taxonomy_rejects_unknown_codes() {
        assert_eq!(
            serde_json::from_str::<DefectCode>(r#""GOV-03""#).unwrap(),
            DefectCode::Gov03
        );
        assert!(serde_json::from_str::<DefectCode>(r#""GOV-04""#).is_err());
    }
}

/// Corrective work for a persisted Stage-4 failure decision on the affected item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QaRepairIntake {
    pub rca: DefectRca,
    pub title: String,
    pub base_rank: i32,
    pub required_capability: String,
    pub touched_files: Vec<String>,
    pub now_unix_ms: i64,
}

impl QaRepairIntake {
    pub fn backlog_input(&self) -> Result<crate::work_queue::BacklogEnqueueInput, DlqError> {
        use crate::kernel::VisibilityBoundary;
        use crate::work_queue::{BacklogEnqueueInput, WorkItemKind};
        use serde_json::json;

        self.rca.validate()?;
        if self.rca.caught_at_stage != DefectStage::Qa
            || self.rca.work_item_id.is_none()
            || self.rca.candidate_tree_sha.is_none()
            || self.rca.transition_block_decision_id.is_none()
        {
            return Err(DlqError::Invalid(
                "QA repair requires an affected candidate and Stage-4 decision".into(),
            ));
        }
        BacklogEnqueueInput {
            work_item_id: Some(self.rca.rca_id),
            project_alias: self.rca.project_alias.clone(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: self.rca.work_item_id,
            work_key: None,
            work_kind: WorkItemKind::Defect,
            title: self.title.clone(),
            base_rank: self.base_rank,
            required_capability: self.required_capability.clone(),
            touched_files: self.touched_files.clone(),
            // The failed item's QA result must never be a prerequisite for its repair.
            explicit_dependencies: Vec::new(),
            policy_digest: None,
            idempotency_key: Some(format!("qa-repair:{}", self.rca.rca_id)),
            metadata: json!({
                "rca_id": self.rca.rca_id,
                "transition_block_decision_id": self.rca.transition_block_decision_id,
                "required_stage_facts": QA_REPAIR_REQUIRED_FACTS.map(StageFact::as_str),
            }),
            now_unix_ms: self.now_unix_ms,
        }
        .normalize_and_validate()
        .map_err(|error| DlqError::Invalid(error.to_string()))
    }
}
