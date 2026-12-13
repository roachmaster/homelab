//! Transport-independent contract for publishing committed Forge events.

pub mod consumer;
pub mod delivery_advice;
pub mod max_delivery;
mod retry;

pub use retry::RelayRetry;

#[cfg(test)]
mod tests;

use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt;
use uuid::Uuid;

pub const DELIVERY_SCHEMA_VERSION: u16 = 1;
pub const TASK_STREAM: &str = "FORGE_TASKS";
pub const WORKSPACE_STREAM: &str = "FORGE_WORKSPACES";
pub const WORKSPACE_SUBJECT: &str = "forge.workspaces.wake";
pub const RELEASE_STREAM: &str = "FORGE_RELEASES";
pub const ORCHESTRATOR_STREAM: &str = "FORGE_ORCHESTRATOR";
pub const GUARDIAN_STREAM: &str = "FORGE_GUARDIANS";
pub const TASK_SUBJECT_PREFIX: &str = "forge.tasks.dispatch";
pub const RELEASE_SUBJECT: &str = "forge.releases.ready";
pub const ORCHESTRATOR_RESTART_PREFIX: &str = "forge.orchestrator.restart";
pub const GUARDIAN_MAIN_EVALUATE_SUBJECT: &str = "forge.guardian.main.evaluate";
pub const GUARDIAN_RC_EVALUATE_SUBJECT: &str = "forge.guardian.rc.evaluate";
pub const GUARDIAN_RELEASE_EVALUATE_SUBJECT: &str = "forge.guardian.release.evaluate";
pub const RELEASE_BUILD_REQUESTED_SUBJECT: &str = "forge.guardian.release.build";
pub const RELEASE_OBSERVED_SUBJECT: &str = "forge.guardian.release.observed";
const GUARDIAN_RC_PROMOTED_SUBJECT: &str = "forge.guardian.rc.promoted";
const GUARDIAN_MAIN_EXCISE_SUBJECT: &str = "forge.guardian.main.excise";
pub const MAX_BATCH: usize = 256;
const MAX_PAYLOAD_BYTES: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryEvent {
    pub schema_version: u16,
    pub event_id: Uuid,
    pub kind: DeliveryKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryKind {
    TaskDispatch { task_id: Uuid, profile: String },
    ReleaseReady { version: String, roles: Vec<String> },
    WorkspaceWake { project: String },
    WorkspacePvcReady(WorkspacePvcReady),
    WorkspacePrReady(WorkspacePrReady),
    ReleaseBundlePublished(ReleaseBundleIdentity),
    ServiceRestartRequest(ServiceRestartRequestEvent),
    BranchPublished(BranchPublishedEvent),
    GuardianRcPromoted(GuardianRcPromoted),
    GuardianMainExcise(crate::branch_guardian::ExciseNotice),
    BranchDefectNotice(BranchDefectNotice),
    ReleaseBuildRequested(ReleaseBuildRequested),
}

/// A committed head reported by the proxy for one admitted workspace lease.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePvcReady {
    pub owner: String,
    pub project: String,
    pub agent: String,
    pub namespace: String,
    pub claim: String,
    #[serde(with = "uuid_wire")]
    pub lease: Uuid,
    pub branch: String,
    pub head_sha: String,
}

impl WorkspacePvcReady {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        if !identifier(&self.owner, 128)
            || !identifier(&self.project, 64)
            || !matches!(self.agent.as_str(), "codex" | "agy" | "grok" | "muse")
            || !dns_label(&self.namespace)
            || self.claim != format!("forge-{}-proxy-smoke-workspace", self.agent)
            || self.lease.is_nil()
            || self.branch != format!("feature/{}", self.agent)
            || !valid_git_oid(&self.head_sha)
        {
            return Err(DeliveryError::InvalidEvent("invalid PVC-ready identity"));
        }
        Ok(())
    }
}

/// A locator interpreted by the guardian's trusted evidence resolver.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageOneArtifactRef {
    pub locator: String,
    pub sha256: String,
}

impl StageOneArtifactRef {
    fn is_valid(&self) -> bool {
        !self.locator.is_empty()
            && self.locator.len() <= 512
            && self.locator.bytes().all(|b| b.is_ascii_graphic())
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }
}

/// The PR is scoped to its workspace head and exactly two prescribed artifacts.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePrReady {
    pub workspace: WorkspacePvcReady,
    #[serde(with = "uuid_wire")]
    pub work_item_id: Uuid,
    pub pr_number: u64,
    pub candidate_tree_sha: String,
    pub unit_test_run: StageOneArtifactRef,
    pub component_test_report: StageOneArtifactRef,
}

impl WorkspacePrReady {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        self.validate_candidate()?;
        if self.pr_number == 0 {
            return Err(DeliveryError::InvalidEvent("invalid PR-ready pull request"));
        }
        Ok(())
    }

    pub(crate) fn validate_candidate(&self) -> Result<(), DeliveryError> {
        self.workspace.validate()?;
        if self.work_item_id.is_nil()
            || !valid_git_oid(&self.candidate_tree_sha)
            || !self.unit_test_run.is_valid()
            || !self.component_test_report.is_valid()
            || self.unit_test_run.sha256 == self.component_test_report.sha256
        {
            return Err(DeliveryError::InvalidEvent(
                "invalid PR-ready identity or evidence",
            ));
        }
        Ok(())
    }

    /// Allocate one event identity per work item, workspace lease and candidate.
    /// A durable publisher must compare the full payload on a duplicate ID so
    /// a replay cannot substitute a different PR or evidence.
    pub fn into_event(self) -> Result<DeliveryEvent, DeliveryError> {
        self.validate()?;
        let candidate = format!(
            "workspace.pr-ready:{}:{}:{}",
            self.workspace.lease, self.workspace.head_sha, self.candidate_tree_sha
        );
        Ok(DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: Uuid::new_v5(&self.work_item_id, candidate.as_bytes()),
            kind: DeliveryKind::WorkspacePrReady(self),
        })
    }

    /// The source stream transform adds a dedicated PR-ready route under main.
    pub fn guardian_subject(&self) -> String {
        format!("forge.guardian.main.pr-ready.{}", self.workspace.agent)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardianRcPromoted {
    #[serde(with = "uuid_wire")]
    pub turn_id: Uuid,
    pub candidate_oid: String,
    pub candidate_tree_sha: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchDefectNotice {
    pub tier: String,
    pub target: String,
    #[serde(with = "uuid_wire")]
    pub defect_id: Uuid,
    pub culprit_oid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_tree_sha: Option<String>,
    pub healthy_anchor_oid: String,
    pub source_branch: String,
    pub repro_target: String,
    pub failure_artifact_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_attempts: Option<u16>,
    pub attempt_remaining: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseBuildRequested {
    pub candidate_oid: String,
    pub candidate_tree_sha: String,
    #[serde(with = "uuid_wire")]
    pub receipt_turn_id: Uuid,
}

fn valid_git_oid(oid: &str) -> bool {
    oid.len() == 40
        && oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && oid.bytes().any(|b| b != b'0')
}

/// Canonical `branch.published` event routed onto `FORGE_GUARDIANS`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPublishedEvent {
    pub repository: String,
    pub ref_name: String,
    pub before_oid: String,
    pub after_oid: String,
    pub source: String,
    pub agent: Option<String>,
}

impl BranchPublishedEvent {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        let hex40 = |value: &str| {
            value.len() == 40
                && value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let valid_repo = self.repository.len() <= 128
            && self
                .repository
                .split_once('/')
                .is_some_and(|(owner, name)| {
                    !name.contains('/') && identifier(owner, 64) && identifier(name, 64)
                });
        if !valid_repo
            || !hex40(&self.before_oid)
            || !hex40(&self.after_oid)
            || self.after_oid.bytes().all(|b| b == b'0')
            || !matches!(
                self.source.as_str(),
                "workspace_publish" | "github_observer"
            )
        {
            return Err(DeliveryError::InvalidEvent(
                "invalid branch published event",
            ));
        }
        match self.ref_name.as_str() {
            "refs/heads/feature/agy"
            | "refs/heads/feature/codex"
            | "refs/heads/feature/grok"
            | "refs/heads/feature/muse" => {
                let expected = self
                    .ref_name
                    .strip_prefix("refs/heads/feature/")
                    .unwrap_or_default();
                if self.agent.as_deref() != Some(expected) {
                    return Err(DeliveryError::InvalidEvent(
                        "feature branch published event agent mismatch",
                    ));
                }
            }
            "refs/heads/main" | "refs/heads/rc" | "refs/heads/release" => {
                if self.source == "workspace_publish" || self.agent.is_some() {
                    return Err(DeliveryError::InvalidEvent(
                        "upper branch cannot be published by a workspace agent",
                    ));
                }
            }
            _ => {
                return Err(DeliveryError::InvalidEvent(
                    "unsupported branch published ref_name",
                ));
            }
        }
        Ok(())
    }

    pub fn guardian_subject(&self) -> Option<&'static str> {
        match self.ref_name.as_str() {
            "refs/heads/feature/agy"
            | "refs/heads/feature/codex"
            | "refs/heads/feature/grok"
            | "refs/heads/feature/muse" => Some(GUARDIAN_MAIN_EVALUATE_SUBJECT),
            "refs/heads/main" => Some(GUARDIAN_RC_EVALUATE_SUBJECT),
            "refs/heads/rc" => Some(GUARDIAN_RELEASE_EVALUATE_SUBJECT),
            _ => None,
        }
    }
}

/// Bundle identity required by the release stager to verify its immutable source.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseBundleIdentity {
    pub version: String,
    pub promotion_seq: u64,
    pub commit: String,
    pub abi_epoch: u32,
    pub manifest_sha256: String,
    pub roles: Vec<String>,
}

/// Zero-RBAC restart request emitted by `forge-service-stager` after rotating `/owned/latest`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRestartRequestEvent {
    pub service_role: String,
    pub namespace: String,
    pub deployment: String,
    pub from_version: Option<String>,
    pub target_version: String,
    pub promotion_seq: u64,
    pub abi_epoch: u32,
    pub staged_manifest_sha256: String,
    pub coupled_roles: Vec<Vec<String>>,
}

impl ServiceRestartRequestEvent {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        let hex64 = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let valid_version = |value: &str| {
            let Some((seq, short_commit)) = value.split_once('-') else {
                return false;
            };
            seq.len() >= 6
                && seq.len() <= 20
                && seq.bytes().all(|b| b.is_ascii_digit())
                && short_commit.len() == 8
                && short_commit
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let version_seq = self
            .target_version
            .split_once('-')
            .and_then(|(seq, _)| seq.parse::<u64>().ok());
        let coupled_valid = self.coupled_roles.len() <= 16
            && self.coupled_roles.iter().all(|group| {
                let mut seen = BTreeSet::new();
                group.len() >= 2
                    && group.len() <= 16
                    && group
                        .iter()
                        .all(|role| dns_label(role) && seen.insert(role.as_str()))
            });
        if !dns_label(&self.service_role)
            || !dns_label(&self.namespace)
            || !dns_label(&self.deployment)
            || !valid_version(&self.target_version)
            || self.promotion_seq == 0
            || version_seq != Some(self.promotion_seq)
            || self.abi_epoch == 0
            || !hex64(&self.staged_manifest_sha256)
            || !coupled_valid
            || self
                .from_version
                .as_deref()
                .is_some_and(|prev| !valid_version(prev) || prev == self.target_version)
        {
            return Err(DeliveryError::InvalidEvent(
                "invalid service restart request event",
            ));
        }
        Ok(())
    }

    pub fn orchestrator_subject(&self) -> String {
        format!("{ORCHESTRATOR_RESTART_PREFIX}.{}", self.service_role)
    }
}

impl ReleaseBundleIdentity {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        let hex = |value: &str, len| {
            value.len() == len
                && value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !hex(&self.commit, 40)
            || !hex(&self.manifest_sha256, 64)
            || self.abi_epoch == 0
            || self.promotion_seq == 0
            || self.version != format!("{:06}-{}", self.promotion_seq, &self.commit[..8])
        {
            return Err(DeliveryError::InvalidEvent(
                "invalid release bundle identity",
            ));
        }
        validate_release_roles(&self.version, &self.roles)
    }
}

fn validate_release_roles(version: &str, roles: &[String]) -> Result<(), DeliveryError> {
    if !identifier(version, 128) || roles.is_empty() || roles.len() > 64 {
        return Err(DeliveryError::InvalidEvent("invalid release or role count"));
    }
    let mut seen = BTreeSet::new();
    if roles
        .iter()
        .any(|role| !identifier(role, 64) || !seen.insert(role))
    {
        return Err(DeliveryError::InvalidEvent(
            "invalid or duplicate release role",
        ));
    }
    Ok(())
}

impl DeliveryEvent {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        if self.schema_version != DELIVERY_SCHEMA_VERSION || self.event_id.is_nil() {
            return Err(DeliveryError::InvalidEvent(
                "invalid version or event identity",
            ));
        }
        match &self.kind {
            DeliveryKind::TaskDispatch { task_id, profile } => {
                if task_id.is_nil() || !identifier(profile, 64) {
                    return Err(DeliveryError::InvalidEvent("invalid task or profile"));
                }
            }
            DeliveryKind::WorkspaceWake { project } => {
                if !identifier(project, 64) {
                    return Err(DeliveryError::InvalidEvent("invalid workspace project"));
                }
            }
            DeliveryKind::WorkspacePvcReady(event) => event.validate()?,
            DeliveryKind::WorkspacePrReady(event) => event.validate()?,
            DeliveryKind::ReleaseReady { version, roles } => {
                validate_release_roles(version, roles)?
            }
            DeliveryKind::ReleaseBundlePublished(bundle) => bundle.validate()?,
            DeliveryKind::ServiceRestartRequest(restart) => restart.validate()?,
            DeliveryKind::BranchPublished(branch) => branch.validate()?,
            DeliveryKind::GuardianRcPromoted(event) => validate_candidate(
                &event.candidate_oid,
                &event.candidate_tree_sha,
                event.turn_id,
            )?,
            DeliveryKind::GuardianMainExcise(event) => {
                validate_candidate(
                    &event.rc_healthy_oid,
                    &event.rc_healthy_tree_sha,
                    event.defect_id,
                )?;
                if !valid_git_oid(&event.culprit_oid) || !identifier(&event.author_agent, 64) {
                    return Err(DeliveryError::InvalidEvent("invalid excise notice"));
                }
            }
            DeliveryKind::BranchDefectNotice(event) => {
                if !matches!(event.tier.as_str(), "main" | "rc")
                    || !identifier(&event.target, 64)
                    || event.target.contains('.')
                    || event.defect_id.is_nil()
                {
                    return Err(DeliveryError::InvalidEvent("invalid branch defect notice"));
                }
            }
            DeliveryKind::ReleaseBuildRequested(event) => validate_candidate(
                &event.candidate_oid,
                &event.candidate_tree_sha,
                event.receipt_turn_id,
            )?,
        }
        Ok(())
    }

    pub fn subject(&self) -> String {
        match &self.kind {
            DeliveryKind::TaskDispatch { profile, .. } => {
                format!("{TASK_SUBJECT_PREFIX}.{profile}")
            }
            DeliveryKind::ReleaseReady { .. } | DeliveryKind::ReleaseBundlePublished(_) => {
                RELEASE_SUBJECT.into()
            }
            DeliveryKind::ServiceRestartRequest(restart) => restart.orchestrator_subject(),
            DeliveryKind::WorkspaceWake { .. } => WORKSPACE_SUBJECT.into(),
            DeliveryKind::WorkspacePvcReady(event) => {
                format!("forge.workspaces.pvc-ready.{}", event.agent)
            }
            DeliveryKind::WorkspacePrReady(event) => {
                format!("forge.workspaces.pr-ready.{}", event.workspace.agent)
            }
            DeliveryKind::BranchPublished(branch) => branch
                .guardian_subject()
                .unwrap_or(RELEASE_OBSERVED_SUBJECT)
                .into(),
            DeliveryKind::GuardianRcPromoted(_) => GUARDIAN_RC_PROMOTED_SUBJECT.into(),
            DeliveryKind::GuardianMainExcise(_) => GUARDIAN_MAIN_EXCISE_SUBJECT.into(),
            DeliveryKind::BranchDefectNotice(event) => {
                format!("forge.defects.{}.{}", event.tier, event.target)
            }
            DeliveryKind::ReleaseBuildRequested(_) => RELEASE_BUILD_REQUESTED_SUBJECT.into(),
        }
    }

    pub fn stream(&self) -> &'static str {
        match self.kind {
            DeliveryKind::TaskDispatch { .. } => TASK_STREAM,
            DeliveryKind::ReleaseReady { .. } | DeliveryKind::ReleaseBundlePublished(_) => {
                RELEASE_STREAM
            }
            DeliveryKind::ServiceRestartRequest(_) => ORCHESTRATOR_STREAM,
            DeliveryKind::WorkspaceWake { .. }
            | DeliveryKind::WorkspacePvcReady(_)
            | DeliveryKind::WorkspacePrReady(_) => WORKSPACE_STREAM,
            DeliveryKind::BranchPublished(_)
            | DeliveryKind::GuardianRcPromoted(_)
            | DeliveryKind::GuardianMainExcise(_)
            | DeliveryKind::ReleaseBuildRequested(_) => GUARDIAN_STREAM,
            DeliveryKind::BranchDefectNotice(_) => "FORGE_DEFECTS",
        }
    }

    pub fn to_payload(&self) -> Result<Vec<u8>, DeliveryError> {
        self.validate()?;
        let id = self.event_id.to_string();
        let schema_version = self.schema_version;
        let payload = match &self.kind {
            DeliveryKind::TaskDispatch { task_id, profile } => json!({
                "schema_version": schema_version,
                "event_id": id,
                "kind": "task_dispatch",
                "task_id": task_id.to_string(),
                "profile": profile,
            }),
            DeliveryKind::WorkspaceWake { project } => {
                json!({"schema_version":schema_version,"kind":"workspace_wake","event_id":id,"project":project})
            }
            DeliveryKind::WorkspacePvcReady(event) => {
                self.envelope("workspace.pvc-ready", json!(event))
            }
            DeliveryKind::WorkspacePrReady(event) => {
                self.envelope("workspace.pr-ready", json!(event))
            }
            DeliveryKind::ReleaseBundlePublished(bundle) => {
                let mut payload = json!(bundle);
                payload["schema_version"] = json!(schema_version);
                payload["event_id"] = json!(id);
                payload["kind"] = json!("release.bundle.publish@1");
                payload
            }
            DeliveryKind::ServiceRestartRequest(restart) => {
                let mut payload = json!(restart);
                payload["schema_version"] = json!(schema_version);
                payload["event_id"] = json!(id);
                payload["kind"] = json!("release.service.restart_request@1");
                payload
            }
            DeliveryKind::BranchPublished(branch) => json!({
                "schema_version": schema_version,
                "event_id": id,
                "kind": "branch.published",
                "repository": branch.repository,
                "ref_name": branch.ref_name,
                "before_oid": branch.before_oid,
                "after_oid": branch.after_oid,
                "source": branch.source,
                "agent": branch.agent,
            }),
            DeliveryKind::GuardianRcPromoted(event) => {
                self.envelope("guardian.rc.promoted", json!(event))
            }
            DeliveryKind::GuardianMainExcise(event) => {
                self.envelope("guardian.main.excise", json!(event))
            }
            DeliveryKind::BranchDefectNotice(event) => {
                self.envelope("branch.defect.notice", json!(event))
            }
            DeliveryKind::ReleaseBuildRequested(event) => {
                self.envelope("release.build.requested", json!(event))
            }
            DeliveryKind::ReleaseReady { version, roles } => json!({
                "schema_version": schema_version,
                "event_id": id,
                "kind": "release_ready",
                "version": version,
                "roles": roles,
            }),
        };
        let bytes = serde_json::to_vec(&payload)
            .map_err(|_| DeliveryError::InvalidEvent("cannot encode event payload"))?;
        if bytes.len() > MAX_PAYLOAD_BYTES {
            return Err(DeliveryError::InvalidEvent("event payload too large"));
        }
        Ok(bytes)
    }

    fn envelope(&self, kind: &str, mut body: Value) -> Value {
        body["schema_version"] = json!(self.schema_version);
        body["event_id"] = json!(self.event_id.to_string());
        body["kind"] = json!(kind);
        body
    }

    pub fn from_payload(payload: &[u8]) -> Result<Self, DeliveryError> {
        let invalid = DeliveryError::InvalidEvent("invalid event payload");
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(invalid);
        }
        let text = std::str::from_utf8(payload).map_err(|_| invalid.clone())?;
        let event = crate::strict_json::parse_strict(text).map_err(|_| invalid.clone())?;
        let fields = match event["kind"].as_str() {
            Some("guardian.rc.promoted" | "release.build.requested") => 6,
            Some("guardian.main.excise") => 8,
            Some("branch.defect.notice") => {
                12 + [
                    "candidate_oid",
                    "candidate_tree_sha",
                    "repair_attempts",
                    "status",
                ]
                .iter()
                .filter(|field| event.get(**field).is_some())
                .count()
            }
            Some("workspace_wake") => 4,
            Some("workspace.pvc-ready") => 11,
            Some("workspace.pr-ready") => 9,
            Some("release.bundle.publish@1" | "branch.published") => 9,
            Some("release.service.restart_request@1") => 12,
            _ => 5,
        };
        if event.as_object().map(serde_json::Map::len) != Some(fields) {
            return Err(invalid);
        }
        let schema_version = event["schema_version"]
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| invalid.clone())?;
        let event_id = parse_id(&event["event_id"]).ok_or_else(|| invalid.clone())?;
        let kind = match event["kind"].as_str() {
            Some("task_dispatch") => DeliveryKind::TaskDispatch {
                task_id: parse_id(&event["task_id"]).ok_or_else(|| invalid.clone())?,
                profile: event["profile"].as_str().ok_or(invalid)?.to_owned(),
            },
            Some("workspace_wake") => DeliveryKind::WorkspaceWake {
                project: event["project"].as_str().ok_or(invalid)?.to_owned(),
            },
            Some("workspace.pvc-ready") => DeliveryKind::WorkspacePvcReady(decode_body(&event)?),
            Some("workspace.pr-ready") => DeliveryKind::WorkspacePrReady(decode_body(&event)?),
            Some("release.bundle.publish@1") => {
                let mut identity = event.as_object().cloned().ok_or(invalid.clone())?;
                for field in ["kind", "event_id", "schema_version"] {
                    identity.remove(field);
                }
                DeliveryKind::ReleaseBundlePublished(
                    serde_json::from_value(Value::Object(identity)).map_err(|_| invalid.clone())?,
                )
            }
            Some("release.service.restart_request@1") => {
                let mut body = event.as_object().cloned().ok_or(invalid.clone())?;
                for field in ["kind", "event_id", "schema_version"] {
                    body.remove(field);
                }
                DeliveryKind::ServiceRestartRequest(
                    serde_json::from_value(Value::Object(body)).map_err(|_| invalid.clone())?,
                )
            }
            Some("guardian.rc.promoted") => DeliveryKind::GuardianRcPromoted(decode_body(&event)?),
            Some("guardian.main.excise") => DeliveryKind::GuardianMainExcise(decode_body(&event)?),
            Some("branch.defect.notice") => DeliveryKind::BranchDefectNotice(decode_body(&event)?),
            Some("release.build.requested") => {
                DeliveryKind::ReleaseBuildRequested(decode_body(&event)?)
            }
            Some("branch.published") => {
                let agent = match &event["agent"] {
                    Value::Null => None,
                    Value::String(text) => Some(text.clone()),
                    _ => return Err(invalid),
                };
                DeliveryKind::BranchPublished(BranchPublishedEvent {
                    repository: event["repository"]
                        .as_str()
                        .ok_or_else(|| invalid.clone())?
                        .to_owned(),
                    ref_name: event["ref_name"]
                        .as_str()
                        .ok_or_else(|| invalid.clone())?
                        .to_owned(),
                    before_oid: event["before_oid"]
                        .as_str()
                        .ok_or_else(|| invalid.clone())?
                        .to_owned(),
                    after_oid: event["after_oid"]
                        .as_str()
                        .ok_or_else(|| invalid.clone())?
                        .to_owned(),
                    source: event["source"]
                        .as_str()
                        .ok_or_else(|| invalid.clone())?
                        .to_owned(),
                    agent,
                })
            }
            Some("release_ready") => DeliveryKind::ReleaseReady {
                version: event["version"]
                    .as_str()
                    .ok_or_else(|| invalid.clone())?
                    .to_owned(),
                roles: event["roles"]
                    .as_array()
                    .and_then(|roles| {
                        roles
                            .iter()
                            .map(|role| role.as_str().map(str::to_owned))
                            .collect()
                    })
                    .ok_or(invalid)?,
            },
            _ => return Err(invalid),
        };
        let event = Self {
            schema_version,
            event_id,
            kind,
        };
        event.validate()?;
        Ok(event)
    }
}

pub(crate) mod uuid_wire {
    use serde::{Deserialize, Deserializer, Serializer};
    use uuid::Uuid;

    pub fn serialize<S: Serializer>(id: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(id)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
        let text = String::deserialize(deserializer)?;
        let id = Uuid::parse_str(&text).map_err(serde::de::Error::custom)?;
        if id.to_string() != text {
            return Err(serde::de::Error::custom("UUID must use canonical form"));
        }
        Ok(id)
    }
}

fn decode_body<T: serde::de::DeserializeOwned>(event: &Value) -> Result<T, DeliveryError> {
    let invalid = DeliveryError::InvalidEvent("invalid event payload");
    let mut body = event.as_object().cloned().ok_or(invalid.clone())?;
    for field in ["kind", "event_id", "schema_version"] {
        body.remove(field);
    }
    serde_json::from_value(Value::Object(body)).map_err(|_| invalid)
}

fn validate_candidate(oid: &str, tree: &str, turn: Uuid) -> Result<(), DeliveryError> {
    if !valid_git_oid(oid) || !valid_git_oid(tree) || turn.is_nil() {
        return Err(DeliveryError::InvalidEvent(
            "invalid guardian revision or identity",
        ));
    }
    Ok(())
}

fn dns_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn identifier(value: &str, max_len: usize) -> bool {
    value.len() <= max_len
        && value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

fn parse_id(value: &Value) -> Option<Uuid> {
    let text = value.as_str()?;
    let result = Uuid::parse_str(text).ok()?;
    (result.to_string() == text).then_some(result)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishReceipt {
    pub stream: String,
    pub sequence: u64,
}

/// The store selects committed events still awaiting confirmation. Confirmation
/// applies to one event ID and must be idempotent if the caller retries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxRequest {
    PruneConfirmed {
        limit: usize,
    },
    Pending {
        limit: usize,
    },
    Confirm {
        event_id: Uuid,
        receipt: PublishReceipt,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxResponse {
    Pruned(usize),
    Pending(Vec<DeliveryEvent>),
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryError {
    InvalidEvent(&'static str),
    Contract(&'static str),
    Unavailable(String),
    Store(String),
    Publisher(String),
}

impl fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEvent(reason) => write!(f, "invalid delivery event: {reason}"),
            Self::Contract(reason) => write!(f, "delivery port contract: {reason}"),
            Self::Unavailable(reason) => write!(f, "delivery store unavailable: {reason}"),
            Self::Store(reason) => write!(f, "delivery store: {reason}"),
            Self::Publisher(reason) => write!(f, "delivery publisher: {reason}"),
        }
    }
}

impl std::error::Error for DeliveryError {}

pub struct OutboxRelay<S, P> {
    store: S,
    publisher: P,
}

impl<S, P> OutboxRelay<S, P>
where
    S: IoClient<Request = OutboxRequest, Response = OutboxResponse, Error = DeliveryError>,
    P: IoClient<Request = DeliveryEvent, Response = PublishReceipt, Error = DeliveryError>,
{
    pub fn new(store: S, publisher: P) -> Self {
        Self { store, publisher }
    }

    /// Run one bounded maintenance batch on the same owner-scoped store. No broker
    /// operation is involved and the store may retain unresolved notifications.
    pub fn prune_confirmed(&self, limit: usize) -> Result<usize, DeliveryError> {
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(DeliveryError::Contract("invalid retention batch size"));
        }
        match self
            .store
            .execute(OutboxRequest::PruneConfirmed { limit })?
        {
            OutboxResponse::Pruned(count) if count <= limit => Ok(count),
            _ => Err(DeliveryError::Contract("unexpected retention receipt")),
        }
    }

    /// Returns the number of confirmed publications in a successful turn.
    /// A publish failure defers that stream's remaining events. Independent
    /// streams can advance before the first publish error is returned. The
    /// host schedules retry using the same stored event identities.
    pub fn run_once(&self, limit: usize) -> Result<usize, DeliveryError> {
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(DeliveryError::Contract("invalid outbox batch size"));
        }
        let OutboxResponse::Pending(events) =
            self.store.execute(OutboxRequest::Pending { limit })?
        else {
            return Err(DeliveryError::Contract("expected a pending batch"));
        };
        if events.len() > limit {
            return Err(DeliveryError::Contract(
                "store exceeded the outbox batch size",
            ));
        }
        let mut seen = BTreeSet::new();
        for event in &events {
            event.validate()?;
            if !seen.insert(event.event_id) {
                return Err(DeliveryError::Contract(
                    "store returned duplicate event identities",
                ));
            }
        }
        let count = events.len();
        let mut blocked_streams = BTreeSet::new();
        let mut first_publish_error = None;
        for event in events {
            let event_id = event.event_id;
            let expected_stream = event.stream();
            if blocked_streams.contains(expected_stream) {
                continue;
            }
            let receipt = match self.publisher.execute(event) {
                Ok(receipt) => receipt,
                Err(error @ DeliveryError::Publisher(_)) => {
                    blocked_streams.insert(expected_stream);
                    first_publish_error.get_or_insert(error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            if receipt.stream != expected_stream || receipt.sequence == 0 {
                return Err(DeliveryError::Contract("invalid publish acknowledgment"));
            }
            let confirmation = self
                .store
                .execute(OutboxRequest::Confirm { event_id, receipt })?;
            if confirmation != OutboxResponse::Confirmed {
                return Err(DeliveryError::Contract("expected event confirmation"));
            }
        }
        first_publish_error.map_or(Ok(count), Err)
    }
}

#[cfg(test)]
#[test]
fn guardian_notifications_round_trip() {
    use crate::branch_guardian::ExciseNotice;

    let oid = "a".repeat(40);
    let tree = "b".repeat(40);
    let id = Uuid::from_u128(1);
    let events = [
        DeliveryKind::GuardianRcPromoted(GuardianRcPromoted {
            turn_id: id,
            candidate_oid: oid.clone(),
            candidate_tree_sha: tree.clone(),
        }),
        DeliveryKind::GuardianMainExcise(ExciseNotice {
            defect_id: id,
            culprit_oid: oid.clone(),
            rc_healthy_oid: "c".repeat(40),
            rc_healthy_tree_sha: tree.clone(),
            author_agent: "codex".into(),
        }),
        DeliveryKind::BranchDefectNotice(BranchDefectNotice {
            tier: "rc".into(),
            target: "unclaimed".into(),
            defect_id: id,
            culprit_oid: oid.clone(),
            candidate_oid: Some(oid.clone()),
            candidate_tree_sha: Some(tree.clone()),
            healthy_anchor_oid: "c".repeat(40),
            source_branch: "refs/heads/main".into(),
            repro_target: "rc-smoke".into(),
            failure_artifact_sha256: "d".repeat(64),
            repair_attempts: Some(3),
            attempt_remaining: 0,
            status: Some("unclaimed_pool".into()),
        }),
        DeliveryKind::ReleaseBuildRequested(ReleaseBuildRequested {
            candidate_oid: oid,
            candidate_tree_sha: tree,
            receipt_turn_id: id,
        }),
    ];
    for kind in events {
        let event = DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: Uuid::from_u128(2),
            kind,
        };
        let payload = event.to_payload().unwrap();
        assert_eq!(DeliveryEvent::from_payload(&payload).unwrap(), event);
        let mut invalid: Value = serde_json::from_slice(&payload).unwrap();
        invalid["unexpected"] = json!(true);
        assert!(DeliveryEvent::from_payload(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }
}

#[cfg(test)]
mod workspace_publish_wire_tests {
    use super::*;

    #[test]
    fn workspace_publish_events_round_trip_with_bounded_identity_and_artifacts() {
        let workspace = WorkspacePvcReady {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
            namespace: "cicd".into(),
            claim: "forge-codex-proxy-smoke-workspace".into(),
            lease: Uuid::new_v4(),
            branch: "feature/codex".into(),
            head_sha: "1".repeat(40),
        };
        let event = |kind| DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: Uuid::new_v4(),
            kind,
        };
        let pvc = event(DeliveryKind::WorkspacePvcReady(workspace.clone()));
        assert_eq!(pvc.subject(), "forge.workspaces.pvc-ready.codex");
        assert_eq!(pvc.stream(), WORKSPACE_STREAM);
        assert_eq!(
            DeliveryEvent::from_payload(&pvc.to_payload().unwrap()).unwrap(),
            pvc
        );

        let mut pr = WorkspacePrReady {
            workspace,
            work_item_id: Uuid::new_v4(),
            pr_number: 13,
            candidate_tree_sha: "2".repeat(40),
            unit_test_run: StageOneArtifactRef {
                locator: "unit-run/13".into(),
                sha256: "1".repeat(64),
            },
            component_test_report: StageOneArtifactRef {
                locator: "component-report/13".into(),
                sha256: "2".repeat(64),
            },
        };
        let ready = event(DeliveryKind::WorkspacePrReady(pr.clone()));
        assert_eq!(ready.subject(), "forge.workspaces.pr-ready.codex");
        assert_eq!(ready.stream(), WORKSPACE_STREAM);
        assert_eq!(pr.guardian_subject(), "forge.guardian.main.pr-ready.codex");
        assert_eq!(
            DeliveryEvent::from_payload(&ready.to_payload().unwrap()).unwrap(),
            ready
        );
        pr.workspace.branch = "feature/agy".into();
        assert!(event(DeliveryKind::WorkspacePrReady(pr))
            .to_payload()
            .is_err());
    }
}
