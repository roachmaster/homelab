use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkPublicationStatus {
    Pending,
    Checking,
    Publishing,
    Published,
    Failed,
}
impl WorkPublicationStatus {
    pub fn is_processing(self) -> bool {
        matches!(self, Self::Pending | Self::Checking | Self::Publishing)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Publication pending",
            Self::Checking => "Checking changes",
            Self::Publishing => "Publishing pull request",
            Self::Published => "Pull request published",
            Self::Failed => "Publication failed",
        }
    }
}

pub fn valid_work_pr_url(value: &str) -> bool {
    if value.len() > 512 {
        return false;
    }
    let Some(path) = value.strip_prefix("https://github.com/") else {
        return false;
    };
    let parts: Vec<_> = path.split('/').collect();
    parts.len() == 4
        && valid_work_name(parts[0], 100)
        && valid_work_name(parts[1], 100)
        && !matches!(parts[0], "." | "..")
        && !matches!(parts[1], "." | "..")
        && parts[2] == "pull"
        && !parts[3].starts_with('0')
        && parts[3].bytes().all(|b| b.is_ascii_digit())
        && parts[3].parse::<u64>().is_ok_and(|n| n > 0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkPublication {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication_id: Option<String>,
    pub status: WorkPublicationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}
impl WorkPublication {
    pub fn is_valid(&self) -> bool {
        self.publication_id.as_deref().is_none_or(valid_chat_id)
            && self
                .branch
                .as_deref()
                .is_none_or(|s| valid_work_label(s, 128))
            && self
                .commit_sha
                .as_deref()
                .is_none_or(|s| valid_work_hex(s, 40))
            && self.pr_url.as_deref().is_none_or(valid_work_pr_url)
            && self
                .summary
                .as_deref()
                .is_none_or(|s| optional_text(s, 4096))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkBackend {
    Antigravity,
    Codex,
    Grok,
    Muse,
}
impl WorkBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Antigravity => "Gemini / Antigravity",
            Self::Codex => "Codex",
            Self::Grok => "Grok",
            Self::Muse => "Muse Code",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkStatus {
    Queued,
    Running,
    CancelRequested,
    AwaitingReview,
    Completed,
    Cancelled,
    Failed,
    QuotaBlocked,
    BlockedAuth,
    BlockedPermission,
    NeedsReconcile,
}

/// Server-side task organization, separate from immutable raw task statuses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkListScope {
    #[default]
    Active,
    Attention,
    History,
    All,
}
impl WorkListScope {
    pub fn value(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Attention => "attention",
            Self::History => "history",
            Self::All => "all",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Attention => "Needs attention",
            Self::History => "History",
            Self::All => "All assignments",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "attention" => Some(Self::Attention),
            "history" => Some(Self::History),
            "all" => Some(Self::All),
            _ => None,
        }
    }
    pub fn accepts(self, task: &WorkTaskSummary) -> bool {
        let group = if let Some(phase) = task.workflow_phase {
            match phase {
                WorkWorkflowPhase::Completed | WorkWorkflowPhase::Cancelled => Self::History,
                WorkWorkflowPhase::Escalated => Self::Attention,
                _ if task.workflow_enabled == Some(false) => Self::Attention,
                _ => Self::Active,
            }
        } else if task.workflow_required == Some(true) {
            Self::Attention
        } else {
            match task.status {
                WorkStatus::Queued | WorkStatus::Running | WorkStatus::CancelRequested => {
                    Self::Active
                }
                WorkStatus::Completed | WorkStatus::Cancelled => Self::History,
                _ => Self::Attention,
            }
        };
        let group = if group == Self::History
            && (task.status == WorkStatus::Completed
                || task.workflow_phase == Some(WorkWorkflowPhase::Completed))
        {
            task.delivery
                .as_ref()
                .map_or(group, WorkDelivery::list_scope)
        } else {
            group
        };
        self == Self::All || self == group
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkListFilter {
    Scope(WorkListScope),
    Status(WorkStatus),
}
impl WorkListFilter {
    pub(super) fn accepts(self, task: &WorkTaskSummary) -> bool {
        match self {
            Self::Scope(scope) => scope.accepts(task),
            Self::Status(status) => status == task.status,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkScopeCounts {
    pub active: u64,
    pub attention: u64,
    pub history: u64,
    pub all: u64,
}
impl WorkScopeCounts {
    pub fn is_valid(&self) -> bool {
        self.all <= MAX_WORK_INTEGER
            && self
                .active
                .checked_add(self.attention)
                .and_then(|n| n.checked_add(self.history))
                == Some(self.all)
    }
    pub fn count(&self, scope: WorkListScope) -> u64 {
        match scope {
            WorkListScope::Active => self.active,
            WorkListScope::Attention => self.attention,
            WorkListScope::History => self.history,
            WorkListScope::All => self.all,
        }
    }
}
impl WorkStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::CancelRequested => "Stopping",
            Self::AwaitingReview => "Ready for review",
            Self::Completed => "Accepted",
            Self::Cancelled => "Cancelled",
            Self::Failed => "Failed",
            Self::QuotaBlocked => "Quota blocked",
            Self::BlockedAuth => "Sign-in required",
            Self::BlockedPermission => "Permission blocked",
            Self::NeedsReconcile => "Reconciliation required",
        }
    }
    pub fn is_processing(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::CancelRequested)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkEventKind {
    Queued,
    Started,
    Checkpoint,
    CancelRequested,
    Cancelled,
    AwaitingReview,
    Completed,
    Failed,
    QuotaBlocked,
    BlockedAuth,
    BlockedPermission,
    NeedsReconcile,
    Resumed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkWorkerStatus {
    Ready,
    Offline,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkAttemptPhase {
    Starting,
    Running,
    Stopping,
    Stopped,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkProject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<WorkDelivery>,
    pub alias: String,
    pub label: String,
    #[serde(deserialize_with = "required_nullable")]
    pub base_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<WorkWorkflowPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_workflow: Option<WorkWorkflowPolicy>,
    /// Additional native authors, each with its own frozen workflow authority.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflow_options: Vec<WorkWorkflowPolicy>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkProfile {
    pub alias: String,
    pub label: String,
    pub backend: WorkBackend,
    pub model: String,
    pub modes: Vec<WorkMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<WorkTransport>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkTransport {
    ExternalDb,
}
impl WorkProfile {
    pub fn is_valid(&self) -> bool {
        valid_work_name(&self.alias, 64)
            && valid_work_label(&self.label, 128)
            && valid_work_label(&self.model, 128)
            && self
                .branch
                .as_deref()
                .is_none_or(|b| valid_work_branch(b) && b != "main")
            && !self.modes.is_empty()
            && self.modes.len() <= 3
            && self
                .modes
                .iter()
                .map(|m| m.label())
                .collect::<BTreeSet<_>>()
                .len()
                == self.modes.len()
    }
}
/// Authenticated MCP connection observations. These never grant execution readiness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpConnectionState {
    Online,
    Stale,
    Never,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConnection {
    pub agent_id: String,
    pub label: String,
    pub state: McpConnectionState,
    #[serde(deserialize_with = "required_nullable")]
    pub last_seen_at: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpPresenceReport {
    pub version: u16,
    pub agents: Vec<McpConnection>,
}
impl McpPresenceReport {
    pub fn is_valid(&self) -> bool {
        self.version == 1
            && self.agents.len() <= 16
            && self.agents.iter().all(|a| {
                valid_work_name(&a.agent_id, 64)
                    && valid_work_label(&a.label, 128)
                    && match (&a.state, &a.last_seen_at) {
                        (McpConnectionState::Never, None) => true,
                        (McpConnectionState::Online | McpConnectionState::Stale, Some(t)) => {
                            t.len() == 20 && valid_work_timestamp(t)
                        }
                        _ => false,
                    }
            })
            && self
                .agents
                .iter()
                .map(|a| &a.agent_id)
                .collect::<BTreeSet<_>>()
                .len()
                == self.agents.len()
    }
}
/// Absent means disabled; unavailable is an observed reader failure, never offline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpPresence {
    Available { report: McpPresenceReport },
    Unavailable,
}
impl McpPresence {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Available { report } => report.is_valid(),
            Self::Unavailable => true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkCatalog {
    pub projects: Vec<WorkProject>,
    pub profiles: Vec<WorkProfile>,
    pub worker_status: WorkWorkerStatus,
    #[serde(deserialize_with = "required_nullable")]
    pub observed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_branches: Vec<AgentBranchState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_presence: Option<McpPresence>,
}
impl WorkCatalog {
    pub fn is_valid(&self) -> bool {
        self.projects.len() <= 64
            && self.profiles.len() <= 64
            && self.mcp_presence.as_ref().is_none_or(McpPresence::is_valid)
            && self.agent_branches.len() <= MAX_AGENT_BRANCHES
            && self.projects.iter().all(|p| {
                p.delivery.as_ref().is_none_or(WorkDelivery::is_valid)
                    && p.workflow.as_ref().is_none_or(WorkWorkflowPolicy::is_valid)
                    && p.external_workflow
                        .as_ref()
                        .is_none_or(WorkWorkflowPolicy::is_valid)
                    && p.workflow_options.len() <= 64
                    && (p.workflow_options.is_empty() || p.workflow.is_some())
                    && p.workflow_options.iter().all(WorkWorkflowPolicy::is_valid)
                    && p.workflow
                        .iter()
                        .chain(&p.workflow_options)
                        .map(|policy| &policy.author_profile)
                        .collect::<BTreeSet<_>>()
                        .len()
                        == usize::from(p.workflow.is_some()) + p.workflow_options.len()
                    && p.workflow
                        .iter()
                        .chain(&p.workflow_options)
                        .map(|policy| &policy.policy_digest)
                        .collect::<BTreeSet<_>>()
                        .len()
                        == usize::from(p.workflow.is_some()) + p.workflow_options.len()
                    && p.workflow
                        .iter()
                        .chain(&p.workflow_options)
                        .filter_map(|policy| policy.policy_id.as_ref())
                        .collect::<BTreeSet<_>>()
                        .len()
                        == p.workflow
                            .iter()
                            .chain(&p.workflow_options)
                            .filter(|policy| policy.policy_id.is_some())
                            .count()
                    && valid_work_name(&p.alias, 64)
                    && valid_work_label(&p.label, 128)
                    && p.base_revision
                        .as_deref()
                        .is_none_or(|s| valid_work_hex(s, 40))
            })
            && self.profiles.iter().all(WorkProfile::is_valid)
            && self.agent_branches.iter().all(AgentBranchState::is_valid)
            && self
                .projects
                .iter()
                .map(|p| &p.alias)
                .collect::<BTreeSet<_>>()
                .len()
                == self.projects.len()
            && self
                .profiles
                .iter()
                .map(|p| &p.alias)
                .collect::<BTreeSet<_>>()
                .len()
                == self.profiles.len()
            && self.observed_at.as_deref().is_none_or(valid_work_timestamp)
    }
}
