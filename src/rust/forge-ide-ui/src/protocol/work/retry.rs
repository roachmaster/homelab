//! A retry allowance belongs to one unresolved event, never the whole task.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkRetryKind {
    Compilation,
    Tests,
    Browser,
    Lint,
    Formatting,
    Planning,
    Review,
    Merge,
    Infrastructure,
    Verification,
    FeedbackDelivery,
    ReviewerCorrection,
}
impl WorkRetryKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Compilation => "Compilation",
            Self::Tests => "Tests",
            Self::Browser => "Browser checks",
            Self::Lint => "Lint",
            Self::Formatting => "Formatting",
            Self::Planning => "Plan review",
            Self::Review => "Code review",
            Self::Merge => "Merge",
            Self::Infrastructure => "Infrastructure",
            Self::Verification => "Verification",
            Self::FeedbackDelivery => "Feedback delivery",
            Self::ReviewerCorrection => "Reviewer response",
        }
    }
    pub fn action(self) -> &'static str {
        match self {
            Self::Compilation => "Fixing compilation",
            Self::Tests => "Fixing tests",
            Self::Browser => "Fixing browser checks",
            Self::Lint => "Fixing lint",
            Self::Formatting => "Fixing formatting",
            Self::Planning => "Revising plan",
            Self::Review => "Addressing code review",
            Self::Merge => "Repairing merge",
            Self::Infrastructure => "Retrying infrastructure",
            Self::Verification => "Retrying verification",
            Self::FeedbackDelivery => "Recovering feedback delivery",
            Self::ReviewerCorrection => "Correcting reviewer response",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkRetryStatus {
    Open,
    Resolved,
    Exhausted,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkRetryEvent {
    pub event_id: String,
    pub kind: WorkRetryKind,
    pub used: u32,
    pub limit: u32,
    pub status: WorkRetryStatus,
}
impl WorkRetryEvent {
    pub fn is_valid(&self) -> bool {
        valid_chat_id(&self.event_id)
            && self.limit == MAX_AGENT_RETRIES
            && self.used <= self.limit
            && (self.status != WorkRetryStatus::Exhausted || self.used == self.limit)
    }
    pub fn label(&self) -> String {
        match self.status {
            WorkRetryStatus::Open => format!(
                "{} · Retry {}/{}",
                self.kind.action(),
                self.used,
                self.limit
            ),
            WorkRetryStatus::Exhausted => format!(
                "{} needs attention · Retry {}/{}",
                self.kind.label(),
                self.used,
                self.limit
            ),
            WorkRetryStatus::Resolved => {
                format!("{} resolved · {} retries", self.kind.label(), self.used)
            }
            WorkRetryStatus::Cancelled => {
                format!("{} cancelled · {} retries", self.kind.label(), self.used)
            }
        }
    }
}

#[cfg(test)]
#[path = "retry_test.rs"]
mod tests;
