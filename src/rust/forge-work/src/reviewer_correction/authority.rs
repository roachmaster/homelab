use serde_json::Value;
use uuid::Uuid;

use crate::work_error::WorkError;
use crate::workflow::{denied, int_of, text};

use super::support::opt_uuid;

/// BoundReviewerCorrectionAuthority: minted inside the
/// correction transaction after every source binding is
/// rechecked; the decision adapter re-validates it (task
/// binding here, workflow/peer rows there).
#[derive(Debug, Clone, PartialEq)]
pub struct BoundReviewerCorrectionAuthority {
    pub workflow_id: Uuid,
    pub peer_id: Uuid,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
    pub target_sha256: String,
}

impl BoundReviewerCorrectionAuthority {
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if kind != "reviewer_correction"
            || opt_uuid(task, "workflow_id") != Some(self.workflow_id)
            || opt_uuid(task, "workflow_review_id") != Some(self.peer_id)
            || opt_uuid(task, "id") != Some(self.task_id)
            || opt_uuid(task, "latest_attempt_id") != Some(self.attempt_id)
            || int_of(task, "revision") != self.revision
            || text(task, "mode") != "review"
            || text(task, "status") != "awaiting_review"
        {
            return Err(denied());
        }
        Ok(())
    }
}
