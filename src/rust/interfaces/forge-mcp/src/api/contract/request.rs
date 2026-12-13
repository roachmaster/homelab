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
    DrivePacketNotify(Box<DrivePacketNotify>),
    DoraMetrics(DoraMetricsQuery),
    TocTelemetry(TocTelemetryQuery),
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

pub const DRIVE_PACKET_NOTIFY_TOOL: &str = "forge_drive_packet_notify";
pub const DRIVE_PACKET_NOTIFY_DESTINATION: &str = "drive.packet.notify";

pub const DORA_METRICS_TOOL: &str = "forge.dora_metrics";
pub const TOC_TELEMETRY_TOOL: &str = "forge.toc_telemetry";

fn default_internal_boundary() -> String {
    "internal".to_owned()
}

fn default_true() -> bool {
    true
}

/// Read-only query payload for `forge.dora_metrics` over `forge_kernel.dora_metrics_v`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoraMetricsQuery {
    pub owner_id: String,
    pub project_alias: String,
    #[serde(default = "default_internal_boundary")]
    pub visibility_boundary: String,
}

impl DoraMetricsQuery {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_owner_id(&self.owner_id) {
            return Err("owner_id must be 1..=128 non-blank printable bytes");
        }
        if !valid_alias(&self.project_alias, 64) {
            return Err("project_alias must be 1..=64 ASCII identifier characters");
        }
        if !matches!(self.visibility_boundary.as_str(), "internal" | "external") {
            return Err("visibility_boundary must be 'internal' or 'external'");
        }
        Ok(())
    }

    pub fn input_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "owner_id": {"type": "string", "minLength": 1, "maxLength": 128},
                "project_alias": {"type": "string", "minLength": 1, "maxLength": 64},
                "visibility_boundary": {
                    "type": "string",
                    "enum": ["internal", "external"],
                    "default": "internal"
                }
            },
            "required": ["owner_id", "project_alias"],
            "additionalProperties": false
        })
    }
}

/// Read-only query payload for `forge.toc_telemetry` over the `0090` TOC & escape views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TocTelemetryQuery {
    pub owner_id: String,
    pub project_alias: String,
    #[serde(default = "default_internal_boundary")]
    pub visibility_boundary: String,
    #[serde(default = "default_true")]
    pub include_resolved_gates: bool,
}

impl TocTelemetryQuery {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_owner_id(&self.owner_id) {
            return Err("owner_id must be 1..=128 non-blank printable bytes");
        }
        if !valid_alias(&self.project_alias, 64) {
            return Err("project_alias must be 1..=64 ASCII identifier characters");
        }
        if !matches!(self.visibility_boundary.as_str(), "internal" | "external") {
            return Err("visibility_boundary must be 'internal' or 'external'");
        }
        Ok(())
    }

    pub fn input_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "owner_id": {"type": "string", "minLength": 1, "maxLength": 128},
                "project_alias": {"type": "string", "minLength": 1, "maxLength": 64},
                "visibility_boundary": {
                    "type": "string",
                    "enum": ["internal", "external"],
                    "default": "internal"
                },
                "include_resolved_gates": {
                    "type": "boolean",
                    "default": true,
                    "description": "When false, returns only currently open authorization_gate block intervals."
                }
            },
            "required": ["owner_id", "project_alias"],
            "additionalProperties": false
        })
    }
}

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

/// Finite classification of staged Google Drive packets for Mac mini execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrivePacketKind {
    Plan,
    CandidateTest,
    PullRequest,
}

impl DrivePacketKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::CandidateTest => "candidate_test",
            Self::PullRequest => "pull_request",
        }
    }

    pub const fn requires_code_target(self) -> bool {
        matches!(self, Self::CandidateTest | Self::PullRequest)
    }
}

/// Notification payload for `forge_drive_packet_notify` projecting 1:1 onto
/// `POST /forge/v1/dispatch` with `Forge-Destination: drive.packet.notify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrivePacketNotify {
    pub project_alias: String,
    pub packet_kind: DrivePacketKind,
    pub drive_folder_path: String,
    #[serde(default)]
    pub drive_folder_id: Option<String>,
    #[serde(default)]
    pub patch_file_name: Option<String>,
    #[serde(default)]
    pub bundle_file_name: Option<String>,
    #[serde(default)]
    pub manifest_file_name: Option<String>,
    pub packet_sha256: String,
    #[serde(default)]
    pub base_revision: Option<String>,
    #[serde(default)]
    pub target_branch: Option<String>,
    pub summary: String,
    pub idempotency_key: String,
}

impl DrivePacketNotify {
    /// Reject malformed paths, digests, git branch refs, and missing code-target fields
    /// before any runner HTTP or database effect.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_alias(&self.project_alias, 64) {
            return Err("project_alias must be 1..=64 ASCII identifier characters");
        }
        if !valid_relative_drive_path(&self.drive_folder_path) {
            return Err(
                "drive_folder_path must be a relative slash-delimited path without traversal",
            );
        }
        if self
            .drive_folder_id
            .as_deref()
            .is_some_and(|id| !valid_drive_id(id))
        {
            return Err("drive_folder_id must be 1..=128 [A-Za-z0-9_-] characters");
        }
        for name in [
            self.patch_file_name.as_deref(),
            self.bundle_file_name.as_deref(),
            self.manifest_file_name.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if !valid_file_basename(name) {
                return Err("packet file names must be single safe basenames");
            }
        }
        if self.packet_sha256.len() != 64
            || !self.packet_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("packet_sha256 must be a 64-character hex digest");
        }
        if let Some(rev) = &self.base_revision {
            if rev.len() != 40 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("base_revision must be a 40-character hex git revision");
            }
        }
        if let Some(branch) = &self.target_branch {
            if !valid_git_branch(branch) {
                return Err("target_branch must be a valid git branch name");
            }
        }
        if self.packet_kind.requires_code_target() {
            if self.base_revision.is_none() || self.target_branch.is_none() {
                return Err("base_revision and target_branch are required for code packets");
            }
            if self.patch_file_name.is_none() && self.bundle_file_name.is_none() {
                return Err("patch_file_name or bundle_file_name is required for code packets");
            }
        }
        if self.summary.trim().is_empty()
            || self.summary.len() > 256
            || self.summary.chars().any(char::is_control)
        {
            return Err("summary must be 1..=256 non-blank printable bytes");
        }
        if self.idempotency_key.is_empty()
            || self.idempotency_key.len() > 128
            || !self
                .idempotency_key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
        {
            return Err("idempotency_key must be 1..=128 [A-Za-z0-9_.:/-] characters");
        }
        Ok(())
    }

    pub fn dispatch_body(&self, request_id: &str) -> Value {
        json!({
            "kind": "drive_packet_notify",
            "request_id": request_id,
            "project_alias": self.project_alias,
            "packet_kind": self.packet_kind.as_str(),
            "drive_folder_path": self.drive_folder_path,
            "drive_folder_id": self.drive_folder_id,
            "patch_file_name": self.patch_file_name,
            "bundle_file_name": self.bundle_file_name,
            "manifest_file_name": self.manifest_file_name,
            "packet_sha256": self.packet_sha256,
            "base_revision": self.base_revision,
            "target_branch": self.target_branch,
            "summary": self.summary,
            "idempotency_key": self.idempotency_key,
        })
    }

    pub fn input_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "project_alias": {"type": "string", "minLength": 1, "maxLength": 64},
                "packet_kind": {
                    "type": "string",
                    "enum": ["plan", "candidate_test", "pull_request"],
                    "description": "Packet kind selecting the Mac mini ingestion flow."
                },
                "drive_folder_path": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 256,
                    "description": "Relative Google Drive folder path (e.g. ide/homelab-slice-a)."
                },
                "drive_folder_id": {"type": "string", "minLength": 1, "maxLength": 128},
                "patch_file_name": {"type": "string", "minLength": 1, "maxLength": 192},
                "bundle_file_name": {"type": "string", "minLength": 1, "maxLength": 192},
                "manifest_file_name": {"type": "string", "minLength": 1, "maxLength": 192},
                "packet_sha256": {"type": "string", "pattern": "^[0-9a-fA-F]{64}$"},
                "base_revision": {"type": "string", "pattern": "^[0-9a-fA-F]{40}$"},
                "target_branch": {"type": "string", "minLength": 1, "maxLength": 128},
                "summary": {"type": "string", "minLength": 1, "maxLength": 256},
                "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 128}
            },
            "required": [
                "project_alias",
                "packet_kind",
                "drive_folder_path",
                "packet_sha256",
                "summary",
                "idempotency_key"
            ],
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

fn valid_owner_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

fn valid_alias(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn valid_drive_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn valid_relative_drive_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 256
        && !path.starts_with('/')
        && !path.ends_with('/')
        && !path.contains('\\')
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment.len() <= 128
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}

fn valid_file_basename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 192
        && name != "."
        && name != ".."
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn valid_git_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 128
        && !branch.starts_with('/')
        && !branch.starts_with('-')
        && !branch.starts_with('.')
        && !branch.ends_with('/')
        && !branch.ends_with('.')
        && !branch.ends_with(".lock")
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch.contains("//")
        && branch
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
        && branch.bytes().all(|b| {
            b.is_ascii_graphic() && !matches!(b, b'\\' | b'~' | b'^' | b':' | b'?' | b'*' | b'[')
        })
}
