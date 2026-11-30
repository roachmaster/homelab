use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkTaskKind {
    #[default]
    Feature,
    Defect,
}
impl WorkTaskKind {
    pub fn value(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Defect => "defect",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "feature" => Some(Self::Feature),
            "defect" => Some(Self::Defect),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkDefectSeverity {
    Low,
    Medium,
    High,
    Critical,
}
impl WorkDefectSeverity {
    pub fn value(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
}
impl std::fmt::Display for WorkDefectSeverity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.value())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkDefectLocation {
    pub repo_path: String,
    pub function: String,
    pub commit: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkDefect {
    pub summary: String,
    pub location: WorkDefectLocation,
    pub observed_behavior: String,
    pub expected_behavior: String,
    pub severity: WorkDefectSeverity,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovering_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovering_workflow_id: Option<String>,
}
impl WorkDefect {
    pub fn is_valid(&self) -> bool {
        let prose = |text: &str, maximum| valid_chat_text(text, maximum) && !text.contains('\r');
        prose(&self.summary, 512)
            && valid_work_label(&self.location.repo_path, 1024)
            && !self.location.repo_path.starts_with('/')
            && !self.location.repo_path.contains('\\')
            && !self
                .location
                .repo_path
                .split('/')
                .any(|s| matches!(s, "" | "." | ".."))
            && valid_work_label(&self.location.function, 512)
            && valid_work_hex(&self.location.commit, 40)
            && prose(&self.observed_behavior, 4096)
            && prose(&self.expected_behavior, 4096)
            && prose(&self.evidence, 8192)
            && self
                .discovering_task_id
                .as_deref()
                .is_none_or(valid_chat_id)
            && self
                .discovering_workflow_id
                .as_deref()
                .is_none_or(valid_chat_id)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkDefectLink {
    pub task_id: String,
    pub title: String,
    pub severity: WorkDefectSeverity,
}
pub(super) fn deserialize_defect_metadata_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u8>, D::Error> {
    let version = u8::deserialize(deserializer)?;
    if version != 1 {
        return Err(serde::de::Error::custom("Unknown defect metadata version"));
    }
    Ok(Some(version))
}

pub(super) fn deserialize_workflow_options_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u8>, D::Error> {
    let version = u8::deserialize(deserializer)?;
    if version != 1 {
        return Err(serde::de::Error::custom("Unknown workflow options version"));
    }
    Ok(Some(version))
}

pub(super) fn valid_defect_metadata(kind: WorkTaskKind, defect: Option<&WorkDefect>) -> bool {
    match (kind, defect) {
        (WorkTaskKind::Feature, None) => true,
        (WorkTaskKind::Defect, Some(defect)) => defect.is_valid(),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkMode {
    Plan,
    Review,
    Implement,
}
impl WorkMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Plan => "Plan",
            Self::Review => "Review",
            Self::Implement => "Implement",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkPlanDecision {
    Resume,
    Revise,
    Cancel,
}
impl WorkPlanDecision {
    pub fn mode(self) -> WorkMode {
        if self == Self::Resume {
            WorkMode::Implement
        } else {
            WorkMode::Plan
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkReviewDecision {
    Approve,
    Repair,
    Escalate,
    RetryInfrastructure,
    Cancel,
}
impl WorkReviewDecision {
    /// Only repair starts a coding CLI. Approval and retries use trusted
    /// verification/publication providers without a model execution grant.
    pub fn begins_execution(self) -> bool {
        self == Self::Repair
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkFindingCategory {
    Source,
    Infrastructure,
    Quota,
    Authentication,
    Permission,
    Scope,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkFindingStatus {
    #[default]
    Open,
    Verified,
}
/// Review evidence is data. Reproduction text never becomes a shell command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkFinding {
    pub finding_id: String,
    pub category: WorkFindingCategory,
    pub summary: String,
    #[serde(default)]
    pub check_id: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub diagnostic_code: String,
    #[serde(default)]
    pub reproduction: String,
    #[serde(default)]
    pub expected: String,
    #[serde(default)]
    pub actual: String,
    #[serde(default)]
    pub evidence_digest: String,
    #[serde(default)]
    pub status: WorkFindingStatus,
}
impl WorkFinding {
    pub fn is_valid(&self) -> bool {
        valid_work_name(&self.finding_id, 64)
            && valid_chat_text(&self.summary, 2048)
            && optional_text(&self.check_id, 128)
            && optional_text(&self.path, 1024)
            && optional_text(&self.diagnostic_code, 128)
            && optional_text(&self.reproduction, 2048)
            && optional_text(&self.expected, 2048)
            && optional_text(&self.actual, 2048)
            && (self.evidence_digest.is_empty() || valid_work_hex(&self.evidence_digest, 64))
    }
}

/// One Jenkins pipeline stage's projected state. The server projection
/// derives these from the frozen gate plan, the run's Jenkins events, and
/// the terminal hosted observation; `unknown` means the records cannot
/// establish the stage's state, never a guess.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineStageState {
    Waiting,
    Running,
    Passed,
    Failed,
    Skipped,
    NotRun,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineAvailability {
    #[default]
    NoRun,
    StageDataUnavailable,
    Partial,
    Available,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelinePhase {
    Preparing,
    Running,
    Finalizing,
    Complete,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineStageStatus {
    pub id: String,
    pub label: String,
    pub status: PipelineStageState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}
impl PipelineStageStatus {
    pub fn is_valid(&self) -> bool {
        valid_work_name(&self.id, 64)
            && valid_work_label(&self.label, 128)
            && self
                .finding_id
                .as_deref()
                .is_none_or(|v| valid_work_name(v, 64))
            && self
                .finding_summary
                .as_deref()
                .is_none_or(|v| valid_chat_text(v, 2048))
            && self.detail.as_deref().is_none_or(|v| optional_text(v, 512))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkReviewSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_event: Option<WorkRetryEvent>,
    #[serde(default)]
    pub auto_repair: bool,
    pub stage: String,
    #[serde(default)]
    pub review_id: Option<String>,
    #[serde(default)]
    pub feedback_id: Option<String>,
    #[serde(default)]
    pub repair_task_id: Option<String>,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    pub round: u32,
    pub max_rounds: u32,
    pub open_findings: u32,
    pub verified_findings: u32,
    #[serde(default)]
    pub latest_check_status: Option<String>,
    #[serde(default)]
    pub toolchain: Option<String>,
    #[serde(default)]
    pub handoff_reason: Option<String>,
    #[serde(default)]
    pub source_attempt_id: Option<String>,
    #[serde(default)]
    pub candidate_commit: Option<String>,
    #[serde(default)]
    pub workspace_digest: Option<String>,
    #[serde(default)]
    pub gate_manifest_sha256: Option<String>,
    pub required_hosted_green: bool,
    pub can_accept: bool,
    pub can_repair: bool,
    pub can_retry: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<WorkFinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipeline_stages: Vec<PipelineStageStatus>,
    #[serde(default)]
    pub pipeline_availability: PipelineAvailability,
    #[serde(default)]
    pub pipeline_phase: PipelinePhase,
}
impl WorkReviewSummary {
    pub fn is_valid(&self) -> bool {
        self.retry_event
            .as_ref()
            .is_none_or(WorkRetryEvent::is_valid)
            && valid_work_name(&self.stage, 64)
            && self.max_rounds <= MAX_AGENT_RETRIES
            && (self.max_rounds != 0 || self.round == 0 || self.retry_event.is_some())
            && self.review_id.as_deref().is_none_or(valid_chat_id)
            && self.feedback_id.as_deref().is_none_or(valid_chat_id)
            && self.repair_task_id.as_deref().is_none_or(valid_chat_id)
            && self.parent_task_id.as_deref().is_none_or(valid_chat_id)
            && self.source_attempt_id.as_deref().is_none_or(valid_chat_id)
            && self
                .candidate_commit
                .as_deref()
                .is_none_or(|v| valid_work_hex(v, 40))
            && self
                .workspace_digest
                .as_deref()
                .is_none_or(|v| valid_work_hex(v, 64))
            && self
                .gate_manifest_sha256
                .as_deref()
                .is_none_or(valid_gate_reference)
            && self
                .latest_check_status
                .as_deref()
                .is_none_or(|v| valid_work_label(v, 128))
            && self
                .toolchain
                .as_deref()
                .is_none_or(|v| valid_work_label(v, 256))
            && self
                .handoff_reason
                .as_deref()
                .is_none_or(|v| optional_text(v, 2048))
            && (!self.can_accept || self.required_hosted_green && self.candidate_commit.is_some())
            && (!self.can_repair || self.candidate_commit.is_some())
            && self.findings.len() <= 32
            && self.findings.iter().all(WorkFinding::is_valid)
            && self.pipeline_stages.len() <= 16
            && self
                .pipeline_stages
                .iter()
                .all(PipelineStageStatus::is_valid)
            && self
                .pipeline_stages
                .iter()
                .map(|s| &s.id)
                .collect::<BTreeSet<_>>()
                .len()
                == self.pipeline_stages.len()
            && self
                .findings
                .iter()
                .map(|f| &f.finding_id)
                .collect::<BTreeSet<_>>()
                .len()
                == self.findings.len()
    }
    pub fn is_processing(&self) -> bool {
        if self.can_accept {
            return false;
        }
        matches!(
            self.stage.as_str(),
            "waiting_for_result"
                | "queued"
                | "pending"
                | "running"
                | "checking"
                | "verifying"
                | "verification_pending"
                | "repair_queued"
                | "repairing"
                | "hosted_pending"
                | "waiting_hosted"
                | "repair"
                | "retry_infrastructure"
                | "approved"
        )
    }
}
