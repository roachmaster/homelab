//! A retry allowance belongs to one unresolved event, never the whole task.
use super::*;
use crate::protocol::valid_chat_id;
use serde::{Deserialize, Serialize};

forge_macros::render_template!(
    "applications/forge-portal-web/resources/work_retry_enums.yaml",
    "applications/forge-portal-web/templates/serde_enums.tmpl",
    "applications/forge-portal-web/resources/serde_enums.schema.yaml",
);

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
