//! Finite domain types and strict validation rules for Google Drive packet ingress and settlement.

use super::settlement_types::{DrivePacketClaimInput, DrivePacketSettleInput};
use serde_json::{Map, Value};
use std::fmt;
pub use uuid::Uuid as DrivePacketUuid;
use uuid::Uuid;

pub fn fresh_drive_uuid() -> DrivePacketUuid {
    Uuid::new_v4()
}

pub const DRIVE_PACKET_NOTIFY_DESTINATION: &str = "drive.packet.notify";
pub const DRIVE_PACKET_MEDIA_TYPE: &str = "application/vnd.forge.drive-packet.v1+json";
pub const MAC_DRIVE_INGEST_PROFILE: &str = "mac-drive-ingest";
pub const MAC_DRIVE_INGEST_QUEUE: &str = "mac.drive.ingest";
pub const MAC_DRIVE_INGEST_SUBJECT: &str = "forge.tasks.dispatch.mac-drive-ingest";
pub const MAX_REQUEST_BYTES: usize = 32 * 1024;

/// Registered `/forge/v1/dispatch` destinations owned by the Drive packet capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrivePacketRoute {
    Notify,
    Claim,
    Settle,
}

/// Finite packet classification telling the Mac mini ingest worker which flow to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    pub const fn initial_stage(self) -> &'static str {
        match self {
            Self::Plan => "drive.plan",
            Self::CandidateTest => "drive.candidate_test",
            Self::PullRequest => "drive.pull_request",
        }
    }

    pub const fn terminal_stage(self) -> &'static str {
        match self {
            Self::Plan => "drive.plan_ingested",
            Self::CandidateTest => "drive.candidate_tested",
            Self::PullRequest => "drive.pull_request_pushed",
        }
    }

    pub const fn requires_code_target(self) -> bool {
        matches!(self, Self::CandidateTest | Self::PullRequest)
    }

    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        match raw {
            "plan" => Ok(Self::Plan),
            "candidate_test" => Ok(Self::CandidateTest),
            "pull_request" => Ok(Self::PullRequest),
            _ => Err("packet_kind must be plan, candidate_test, or pull_request"),
        }
    }
}

/// Capability-owned command sum dispatched through `/forge/v1/dispatch`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrivePacketCommand {
    Notify(DrivePacketNotifyInput),
    Claim(DrivePacketClaimInput),
    Settle(DrivePacketSettleInput),
}

/// Validated notification input admitted onto `forge_kernel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketNotifyInput {
    pub request_id: String,
    pub project_alias: String,
    pub packet_kind: DrivePacketKind,
    pub drive_folder_path: String,
    pub drive_folder_id: Option<String>,
    pub patch_file_name: Option<String>,
    pub bundle_file_name: Option<String>,
    pub manifest_file_name: Option<String>,
    pub packet_sha256: String,
    pub base_revision: Option<String>,
    pub target_branch: Option<String>,
    pub summary: String,
    pub idempotency_key: String,
}

/// Content-addressed manifest stored in `forge_kernel.artifacts` for Mac mini consumption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketManifest {
    pub schema_version: u16,
    pub owner_id: String,
    pub project_alias: String,
    pub packet_kind: DrivePacketKind,
    pub drive_folder_path: String,
    pub drive_folder_id: Option<String>,
    pub patch_file_name: Option<String>,
    pub bundle_file_name: Option<String>,
    pub manifest_file_name: Option<String>,
    pub packet_sha256: String,
    pub base_revision: Option<String>,
    pub target_branch: Option<String>,
    pub summary: String,
}

impl DrivePacketManifest {
    /// Select the primary hashed artifact basename verified against `packet_sha256`.
    pub fn primary_file_name(&self) -> Result<&str, DrivePacketError> {
        let selected = match self.packet_kind {
            DrivePacketKind::Plan => self
                .manifest_file_name
                .as_deref()
                .or(self.patch_file_name.as_deref())
                .or(self.bundle_file_name.as_deref()),
            DrivePacketKind::CandidateTest | DrivePacketKind::PullRequest => self
                .patch_file_name
                .as_deref()
                .or(self.bundle_file_name.as_deref()),
        };
        selected.ok_or_else(|| {
            DrivePacketError::invalid("manifest has no primary artifact file basename to verify")
        })
    }

    /// Encode deterministically (BTree-ordered `serde_json::Map` keys) for SHA-256 addressing.
    pub fn to_json_bytes(&self) -> Result<Vec<u8>, DrivePacketError> {
        let mut map = Map::new();
        map.insert(
            "base_revision".into(),
            opt_json_str(self.base_revision.as_deref()),
        );
        map.insert(
            "bundle_file_name".into(),
            opt_json_str(self.bundle_file_name.as_deref()),
        );
        map.insert(
            "drive_folder_id".into(),
            opt_json_str(self.drive_folder_id.as_deref()),
        );
        map.insert(
            "drive_folder_path".into(),
            Value::String(self.drive_folder_path.clone()),
        );
        map.insert(
            "manifest_file_name".into(),
            opt_json_str(self.manifest_file_name.as_deref()),
        );
        map.insert("owner_id".into(), Value::String(self.owner_id.clone()));
        map.insert(
            "packet_kind".into(),
            Value::String(self.packet_kind.as_str().into()),
        );
        map.insert(
            "packet_sha256".into(),
            Value::String(self.packet_sha256.clone()),
        );
        map.insert(
            "patch_file_name".into(),
            opt_json_str(self.patch_file_name.as_deref()),
        );
        map.insert(
            "project_alias".into(),
            Value::String(self.project_alias.clone()),
        );
        map.insert(
            "schema_version".into(),
            Value::Number(u64::from(self.schema_version).into()),
        );
        map.insert("summary".into(), Value::String(self.summary.clone()));
        map.insert(
            "target_branch".into(),
            opt_json_str(self.target_branch.as_deref()),
        );
        serde_json::to_vec(&Value::Object(map))
            .map_err(|e| DrivePacketError::invalid(format!("manifest encoding failed: {e}")))
    }

    pub fn from_json_bytes(raw: &[u8]) -> Result<Self, DrivePacketError> {
        let text = std::str::from_utf8(raw)
            .map_err(|_| DrivePacketError::invalid("manifest is not valid UTF-8"))?;
        let val = crate::strict_json::parse_strict(text)
            .map_err(|_| DrivePacketError::invalid("manifest is not strict JSON"))?;
        Self::from_json_value(&val)
    }

    pub fn from_json_value(val: &Value) -> Result<Self, DrivePacketError> {
        let obj = val
            .as_object()
            .ok_or_else(|| DrivePacketError::invalid("manifest must be a JSON object"))?;
        let expected_keys = [
            "base_revision",
            "bundle_file_name",
            "drive_folder_id",
            "drive_folder_path",
            "manifest_file_name",
            "owner_id",
            "packet_kind",
            "packet_sha256",
            "patch_file_name",
            "project_alias",
            "schema_version",
            "summary",
            "target_branch",
        ];
        if obj.keys().any(|k| !expected_keys.contains(&k.as_str())) {
            return Err(DrivePacketError::invalid(
                "manifest contains unexpected keys",
            ));
        }
        let schema_version = obj
            .get("schema_version")
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| *v == 1)
            .ok_or_else(|| DrivePacketError::invalid("unsupported manifest schema_version"))?;
        let kind_raw = req_manifest_str(obj, "packet_kind")?;
        let packet_kind = DrivePacketKind::parse(&kind_raw).map_err(DrivePacketError::invalid)?;
        Ok(Self {
            schema_version,
            owner_id: req_manifest_str(obj, "owner_id")?,
            project_alias: req_manifest_str(obj, "project_alias")?,
            packet_kind,
            drive_folder_path: req_manifest_str(obj, "drive_folder_path")?,
            drive_folder_id: opt_manifest_str(obj, "drive_folder_id")?,
            patch_file_name: opt_manifest_str(obj, "patch_file_name")?,
            bundle_file_name: opt_manifest_str(obj, "bundle_file_name")?,
            manifest_file_name: opt_manifest_str(obj, "manifest_file_name")?,
            packet_sha256: req_manifest_str(obj, "packet_sha256")?,
            base_revision: opt_manifest_str(obj, "base_revision")?,
            target_branch: opt_manifest_str(obj, "target_branch")?,
            summary: req_manifest_str(obj, "summary")?,
        })
    }
}

/// Durable receipt returned after single-transaction kernel + outbox commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivePacketAccepted {
    pub request_id: String,
    pub correlation_id: Uuid,
    pub sub_event_id: Uuid,
    pub project_alias: String,
    pub packet_kind: DrivePacketKind,
    pub current_stage: String,
    pub assigned_queue: String,
    pub manifest_sha256: String,
    pub status: &'static str,
    pub sequence: u64,
    pub replayed: bool,
}

/// Actionable capability errors translated at the runner HTTP adapter boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrivePacketError {
    Rejected {
        status: u16,
        code: &'static str,
        reason: String,
    },
    Unavailable(String),
}

impl DrivePacketError {
    pub fn rejected(status: u16, code: &'static str, reason: impl Into<String>) -> Self {
        Self::Rejected {
            status,
            code,
            reason: reason.into(),
        }
    }

    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::rejected(400, "invalid_request", reason)
    }
}

impl fmt::Display for DrivePacketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected { code, reason, .. } => write!(f, "{code}: {reason}"),
            Self::Unavailable(reason) => write!(f, "unavailable: {reason}"),
        }
    }
}

impl std::error::Error for DrivePacketError {}

impl DrivePacketNotifyInput {
    /// Normalize hex digests and enforce path, git ref, and packet-kind invariants.
    pub fn normalize_and_validate(mut self) -> Result<Self, DrivePacketError> {
        if self.request_id.trim().is_empty() || self.request_id.len() > 256 {
            return Err(DrivePacketError::invalid(
                "request_id must be 1..=256 bytes",
            ));
        }
        if !valid_alias(&self.project_alias, 64) {
            return Err(DrivePacketError::invalid(
                "project_alias must be 1..=64 ASCII identifier characters",
            ));
        }
        if !valid_relative_drive_path(&self.drive_folder_path) {
            return Err(DrivePacketError::invalid(
                "drive_folder_path must be a relative slash-delimited path without traversal",
            ));
        }
        if let Some(folder_id) = &self.drive_folder_id {
            if !valid_drive_id(folder_id) {
                return Err(DrivePacketError::invalid(
                    "drive_folder_id must be 1..=128 [A-Za-z0-9_-] characters",
                ));
            }
        }
        for (label, file_name) in [
            ("patch_file_name", &self.patch_file_name),
            ("bundle_file_name", &self.bundle_file_name),
            ("manifest_file_name", &self.manifest_file_name),
        ] {
            if let Some(name) = file_name {
                if !valid_file_basename(name) {
                    return Err(DrivePacketError::invalid(format!(
                        "{label} must be a single safe file basename"
                    )));
                }
            }
        }
        self.packet_sha256 = normalize_hex(&self.packet_sha256, 64, "packet_sha256")?;
        self.base_revision = match self.base_revision.take() {
            Some(rev) => Some(normalize_hex(&rev, 40, "base_revision")?),
            None => None,
        };
        if let Some(branch) = &self.target_branch {
            if !valid_git_branch(branch) {
                return Err(DrivePacketError::invalid(
                    "target_branch must be a valid git branch name",
                ));
            }
        }
        if self.packet_kind.requires_code_target() {
            if self.base_revision.is_none() {
                return Err(DrivePacketError::invalid(
                    "base_revision is required for candidate_test and pull_request packets",
                ));
            }
            if self.target_branch.is_none() {
                return Err(DrivePacketError::invalid(
                    "target_branch is required for candidate_test and pull_request packets",
                ));
            }
            if self.patch_file_name.is_none() && self.bundle_file_name.is_none() {
                return Err(DrivePacketError::invalid(
                    "patch_file_name or bundle_file_name is required for code packets",
                ));
            }
        }
        let trimmed_summary = self.summary.trim();
        if trimmed_summary.is_empty()
            || self.summary.len() > 256
            || self.summary.chars().any(char::is_control)
        {
            return Err(DrivePacketError::invalid(
                "summary must be 1..=256 non-blank printable bytes",
            ));
        }
        if !valid_idempotency_key(&self.idempotency_key) {
            return Err(DrivePacketError::invalid(
                "idempotency_key must be 1..=128 [A-Za-z0-9_.:/-] characters",
            ));
        }
        Ok(self)
    }
}

pub(crate) fn opt_json_str(value: Option<&str>) -> Value {
    match value {
        Some(s) => Value::String(s.to_string()),
        None => Value::Null,
    }
}

fn req_manifest_str(obj: &Map<String, Value>, key: &str) -> Result<String, DrivePacketError> {
    obj.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| DrivePacketError::invalid(format!("missing manifest string `{key}`")))
}

fn opt_manifest_str(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, DrivePacketError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
        _ => Err(DrivePacketError::invalid(format!(
            "invalid optional manifest field `{key}`"
        ))),
    }
}

pub(crate) fn valid_alias(value: &str, max_len: usize) -> bool {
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

pub(crate) fn valid_file_basename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 192
        && name != "."
        && name != ".."
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

pub(crate) fn valid_git_branch(branch: &str) -> bool {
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

pub(crate) fn valid_idempotency_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
}

pub(crate) fn normalize_hex(
    raw: &str,
    expected_len: usize,
    field: &str,
) -> Result<String, DrivePacketError> {
    if raw.len() != expected_len || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DrivePacketError::invalid(format!(
            "{field} must be a {expected_len}-character hex digest"
        )));
    }
    Ok(raw.to_ascii_lowercase())
}
