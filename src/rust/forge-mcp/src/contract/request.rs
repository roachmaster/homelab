//! Typed Mission Control MCP request sum and payload DTOs.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Requests the MCP layer can make of Mission Control. One variant per
/// operation; the payload sum is finite and application-owned, so a new
/// operation is a new variant plus a registry entry — never a
/// stringly-typed call or a generic JSON escape hatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McRequest {
    WorkGet {
        task_id: String,
    },
    WorkflowGet {
        workflow_id: String,
    },
    EventsList {
        limit: u32,
    },
    WorkSubmit(Box<WorkSubmit>),
    WorkCancel {
        project_alias: String,
        task_id: String,
        expected_revision: u64,
    },
    Decide(Box<Decide>),
}

/// Submission payload; mirrors the dispatch `work_submit` DTO field for
/// field so the adapter is a translation, not a redesign.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkSubmit {
    pub project_alias: String,
    pub base_revision: String,
    pub agent_profile: String,
    pub prompt: String,
    pub acceptance_criteria: String,
    pub idempotency_key: String,
    pub workflow_policy_digest: String,
}

pub const WORK_SUBMIT_TOOL: &str = "forge.work_submit";
pub const WORK_SUBMIT_DESTINATION: &str = "ide.work.submit";

impl WorkSubmit {
    pub fn dispatch_body(&self, request_id: &str) -> Value {
        json!({
            "kind": "work_submit",
            "request_id": request_id,
            "project_alias": self.project_alias,
            "base_revision": self.base_revision,
            "mode": "plan",
            "agent_profile": self.agent_profile,
            "prompt": self.prompt,
            "acceptance_criteria": self.acceptance_criteria,
            "idempotency_key": self.idempotency_key,
            "workflow_policy_digest": self.workflow_policy_digest,
        })
    }

    pub fn input_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "project_alias": {"type": "string"},
                "base_revision": {"type": "string", "pattern": "^[0-9a-fA-F]{40}$"},
                "agent_profile": {"type": "string"},
                "prompt": {"type": "string", "minLength": 1},
                "acceptance_criteria": {"type": "string", "minLength": 1},
                "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 128},
                "workflow_policy_digest": {"type": "string", "pattern": "^[0-9a-fA-F]{64}$"}
            },
            "required": ["project_alias", "base_revision", "agent_profile", "prompt",
                         "acceptance_criteria", "idempotency_key", "workflow_policy_digest"],
            "additionalProperties": false
        })
    }
}

/// Decision payload for plan decisions; mirrors the dispatch
/// `work_plan_decide` DTO field for field (decision itself is
/// derived: approve -> "resume", otherwise "revise").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    pub project_alias: String,
    pub task_id: String,
    pub expected_revision: u64,
    pub plan_attempt_id: String,
    pub plan_sha256: String,
    pub agent_profile: String,
    pub approve: bool,
    #[serde(default)]
    pub note: String,
    pub idempotency_key: String,
}

impl Decide {
    /// A revision request carries actionable feedback within the runner limit.
    pub fn validate_note(&self) -> Result<(), &'static str> {
        if self.note.len() > 2048
            || (!self.approve && self.note.trim().is_empty())
            || self
                .note
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err("revision requires a nonblank review note of at most 2048 bytes; invalid control characters are refused");
        }
        Ok(())
    }

    /// Project the validated plan identity into the runner's typed decision contract.
    pub fn dispatch_body(&self, request_id: &str) -> Value {
        json!({"kind":"work_plan_decide","request_id":request_id,"project_alias":self.project_alias,
            "task_id":self.task_id,"expected_revision":self.expected_revision,"plan_attempt_id":self.plan_attempt_id,
            "plan_sha256":self.plan_sha256,"decision":if self.approve {"resume"} else {"revise"},
            "agent_profile":self.agent_profile,"idempotency_key":self.idempotency_key,"note":self.note})
    }
}
