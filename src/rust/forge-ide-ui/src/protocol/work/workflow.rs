//! Read-only project policy and workflow state. The native service owns transitions.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkWorkflowPolicy {
    pub policy_digest: String,
    /// M44 catalog identity of this policy (dual-written beside the digest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_generation: Option<u32>,
    pub author_profile: String,
    pub reviewer_profile: String,
    pub max_plan_revisions: u32,
    pub max_code_revisions: u32,
    pub auto_merge: bool,
}
impl WorkWorkflowPolicy {
    pub fn is_valid(&self) -> bool {
        valid_work_hex(&self.policy_digest, 64)
            && self.policy_id.is_some() == self.policy_generation.is_some()
            && self.policy_id.as_deref().is_none_or(valid_chat_id)
            && self
                .policy_generation
                .is_none_or(|generation| generation > 0)
            && valid_work_name(&self.author_profile, 64)
            && valid_work_name(&self.reviewer_profile, 64)
            && self.author_profile != self.reviewer_profile
            && self.max_plan_revisions <= MAX_AGENT_RETRIES
            && self.max_code_revisions <= MAX_AGENT_RETRIES
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkWorkflowPhase {
    Plan,
    PlanReview,
    PlanRevision,
    Implement,
    Checks,
    CodeReview,
    Repair,
    Publishing,
    Hosted,
    Merging,
    Completed,
    Cancelled,
    Escalated,
}
impl WorkWorkflowPhase {
    pub fn is_processing(self) -> bool {
        !matches!(self, Self::Completed | Self::Cancelled | Self::Escalated)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Plan => "Authoring plan",
            Self::PlanReview => "Reviewing plan",
            Self::PlanRevision => "Revising plan",
            Self::Implement => "Implementing",
            Self::Checks => "Running checks",
            Self::CodeReview => "Reviewing code",
            Self::Repair => "Repairing",
            Self::Publishing => "Publishing",
            Self::Hosted => "Hosted checks pending",
            Self::Merging => "Merging",
            Self::Completed => "Merged",
            Self::Cancelled => "Cancelled",
            Self::Escalated => "Needs attention",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkWorkflowSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_event: Option<WorkRetryEvent>,
    #[serde(default)]
    pub kind: WorkWorkflowKind,
    pub workflow_id: String,
    pub policy_digest: String,
    pub phase: WorkWorkflowPhase,
    pub author_profile: String,
    pub reviewer_profile: String,
    pub plan_revisions: u32,
    pub max_plan_revisions: u32,
    pub code_revisions: u32,
    pub max_code_revisions: u32,
    #[serde(deserialize_with = "super::required_nullable")]
    pub escalation_reason: Option<String>,
    pub can_cancel: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkWorkflowKind {
    #[default]
    Native,
    ExternalDatabase,
}
impl WorkWorkflowSummary {
    pub fn is_valid(&self) -> bool {
        self.retry_event
            .as_ref()
            .is_none_or(WorkRetryEvent::is_valid)
            && valid_chat_id(&self.workflow_id)
            && self.reviewer_task_id.as_deref().is_none_or(valid_chat_id)
            && self
                .candidate_commit
                .as_deref()
                .is_none_or(|s| valid_work_hex(s, 40))
            && self
                .merge_commit
                .as_deref()
                .is_none_or(|s| valid_work_hex(s, 40))
            && valid_work_hex(&self.policy_digest, 64)
            && valid_work_name(&self.author_profile, 64)
            && valid_work_name(&self.reviewer_profile, 64)
            && self.author_profile != self.reviewer_profile
            && self.max_plan_revisions <= MAX_AGENT_RETRIES
            && self.max_code_revisions <= MAX_AGENT_RETRIES
            && self
                .escalation_reason
                .as_deref()
                .is_none_or(|reason| optional_text(reason, 2048))
            && (!matches!(
                self.phase,
                WorkWorkflowPhase::Completed | WorkWorkflowPhase::Cancelled
            ) || !self.can_cancel)
    }
}

#[cfg(test)]
#[path = "workflow_test.rs"]
mod tests;
