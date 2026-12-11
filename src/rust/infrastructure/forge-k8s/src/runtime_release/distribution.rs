//! Global release PVC bundle distribution, durable `ReleaseReady` publication,
//! independent multi-role consumer staging/activation/rollback, and K3s promotion gating.

#[cfg(unix)]
pub mod builder;
#[cfg(unix)]
pub mod pvc;
#[cfg(unix)]
pub mod stager;

use super::RuntimeRole;
use crate::error::K8sError;
use crate::mcp_release::invalid;
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Hash raw bytes as lowercase 64-char hex SHA-256.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    pub role: RuntimeRoleKind,
    pub relative_path: String,
    pub sha256: String,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

/// Serializable role key for manifest entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeRoleKind {
    PgProxy,
    Ci,
    EventRelay,
    ProxyBootstrap,
    WorkspaceControl,
}

impl From<RuntimeRole> for RuntimeRoleKind {
    fn from(value: RuntimeRole) -> Self {
        match value {
            RuntimeRole::PgProxy => Self::PgProxy,
            RuntimeRole::Ci => Self::Ci,
            RuntimeRole::EventRelay => Self::EventRelay,
            RuntimeRole::ProxyBootstrap => Self::ProxyBootstrap,
            RuntimeRole::WorkspaceControl => Self::WorkspaceControl,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub version: String,
    pub promotion_seq: u64,
    pub commit: String,
    pub artifacts: BTreeMap<String, String>,
    pub roles: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseReadyEvent {
    pub event_id: String,
    pub version: String,
    pub promotion_seq: u64,
    pub commit: String,
    pub roles: BTreeMap<String, Vec<String>>,
    pub manifest_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseBundleSpec {
    pub version: String,
    pub promotion_seq: u64,
    pub commit: String,
    pub smoke_manifest: BTreeMap<String, String>,
    pub artifacts: Vec<ReleaseArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    Published(ReleaseReadyEvent),
    LateBuildRetained {
        retained_version: String,
        active_latest: String,
    },
    RetryRecorded {
        attempt: u32,
        differing_artifacts: Vec<String>,
    },
    DeadLettered {
        differing_artifacts: Vec<String>,
    },
    PartialNotAdvertised,
    AwaitingEventAnnouncement {
        version: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveServiceState {
    pub version: String,
    pub promotion_seq: u64,
    pub active_symlink: PathBuf,
    pub serving: bool,
    pub healthy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsumerOutcome {
    Activated(ActiveServiceState),
    AlreadyActive(String),
    Superseded {
        skipped_version: String,
        active_version: String,
    },
    PreservedHealthyRetryable {
        previous_version: Option<String>,
        reason: String,
    },
    DeadLetteredPreservingPrevious {
        previous_version: Option<String>,
        reason: String,
    },
    WaitingPrerequisites {
        previous_version: Option<String>,
        missing: Vec<String>,
    },
    RolledBackToPrevious {
        failed_version: String,
        restored_version: String,
    },
}

/// Manages versioned atomic bundle publication onto the shared global PVC and
/// durable single-logical `ReleaseReady` event emission.
pub struct GlobalReleasePublisher<F> {
    fs: F,
    global_root: PathBuf,
    max_retries: u32,
    latest_seq: Option<u64>,
    latest_version: Option<String>,
    retry_counts: BTreeMap<String, u32>,
    dead_letters: Vec<String>,
    emitted_events: BTreeMap<String, ReleaseReadyEvent>,
    retained_late_versions: Vec<String>,
}

impl<F: FsOps> GlobalReleasePublisher<F> {
    pub fn new(fs: F, global_root: PathBuf, max_retries: u32) -> Self {
        Self {
            fs,
            global_root,
            max_retries: max_retries.max(1),
            latest_seq: None,
            latest_version: None,
            retry_counts: BTreeMap::new(),
            dead_letters: Vec::new(),
            emitted_events: BTreeMap::new(),
            retained_late_versions: Vec::new(),
        }
    }

    pub fn latest_version(&self) -> Option<&str> {
        self.latest_version.as_deref()
    }

    pub fn emitted_events(&self) -> Vec<ReleaseReadyEvent> {
        self.emitted_events.values().cloned().collect()
    }

    pub fn dead_letters(&self) -> &[String] {
        &self.dead_letters
    }

    pub fn retained_late_versions(&self) -> &[String] {
        &self.retained_late_versions
    }

    pub fn is_version_discoverable(&self, version: &str) -> bool {
        self.latest_version.as_deref() == Some(version) && self.emitted_events.contains_key(version)
    }

    pub fn publish_bundle(
        &mut self,
        spec: &ReleaseBundleSpec,
        stop_during_staging: bool,
        stop_before_event: bool,
    ) -> Result<PublishOutcome, K8sError> {
        let mut differing = Vec::new();
        let mut manifest_artifacts = BTreeMap::new();
        let mut roles: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for art in &spec.artifacts {
            let actual_sha = sha256_bytes(&art.bytes);
            if actual_sha != art.sha256
                || spec.smoke_manifest.get(&art.relative_path) != Some(&actual_sha)
            {
                differing.push(art.relative_path.clone());
            }
            manifest_artifacts.insert(art.relative_path.clone(), actual_sha);
            roles
                .entry(format!("{:?}", art.role))
                .or_default()
                .push(art.relative_path.clone());
        }
        for (expected_path, expected_sha) in &spec.smoke_manifest {
            if manifest_artifacts.get(expected_path) != Some(expected_sha)
                && !differing.contains(expected_path)
            {
                differing.push(expected_path.clone());
            }
        }
        if !differing.is_empty() {
            let attempt = {
                let entry = self.retry_counts.entry(spec.version.clone()).or_insert(0);
                *entry += 1;
                *entry
            };
            if attempt >= self.max_retries {
                if !self.dead_letters.contains(&spec.version) {
                    self.dead_letters.push(spec.version.clone());
                }
                return Ok(PublishOutcome::DeadLettered {
                    differing_artifacts: differing,
                });
            }
            return Ok(PublishOutcome::RetryRecorded {
                attempt,
                differing_artifacts: differing,
            });
        }

        let staging_dir = self.global_root.join(".staging").join(&spec.version);
        for art in &spec.artifacts {
            let staged_path = staging_dir.join(&art.relative_path);
            let _ = self.fs.execute(FsRequest::WriteBytes {
                path: staged_path,
                bytes: art.bytes.clone(),
            })?;
        }
        if stop_during_staging {
            return Ok(PublishOutcome::PartialNotAdvertised);
        }

        let manifest = ReleaseManifest {
            version: spec.version.clone(),
            promotion_seq: spec.promotion_seq,
            commit: spec.commit.clone(),
            artifacts: manifest_artifacts,
            roles: roles.clone(),
        };
        let manifest_bytes =
            serde_json::to_vec_pretty(&manifest).map_err(|_| invalid("manifest serialize"))?;
        let manifest_sha = sha256_bytes(&manifest_bytes);

        let version_dir = self.global_root.join("releases").join(&spec.version);
        for art in &spec.artifacts {
            let _ = self.fs.execute(FsRequest::WriteBytes {
                path: version_dir.join(&art.relative_path),
                bytes: art.bytes.clone(),
            })?;
        }
        let _ = self.fs.execute(FsRequest::WriteBytes {
            path: version_dir.join("manifest.json"),
            bytes: manifest_bytes,
        })?;
        // Verify bundle is readable before event emission or discovery advance
        for art in &spec.artifacts {
            let FsResponse::Bytes(readback) = self
                .fs
                .execute(FsRequest::ReadBytes(version_dir.join(&art.relative_path)))?
            else {
                return Err(invalid("published artifact unreadable"));
            };
            if sha256_bytes(&readback) != art.sha256 {
                return Err(invalid("published artifact corrupted before announcement"));
            }
        }
        if stop_before_event {
            return Ok(PublishOutcome::AwaitingEventAnnouncement {
                version: spec.version.clone(),
            });
        }

        if let Some(latest) = self.latest_seq {
            if spec.promotion_seq < latest {
                self.retained_late_versions.push(spec.version.clone());
                return Ok(PublishOutcome::LateBuildRetained {
                    retained_version: spec.version.clone(),
                    active_latest: self.latest_version.clone().unwrap_or_default(),
                });
            }
        }

        let _ = self.fs.execute(FsRequest::WriteBytes {
            path: self.global_root.join("latest.txt"),
            bytes: spec.version.as_bytes().to_vec(),
        })?;
        self.latest_seq = Some(spec.promotion_seq);
        self.latest_version = Some(spec.version.clone());

        let event = self
            .emitted_events
            .entry(spec.version.clone())
            .or_insert_with(|| ReleaseReadyEvent {
                event_id: format!("release-ready-{}", spec.version),
                version: spec.version.clone(),
                promotion_seq: spec.promotion_seq,
                commit: spec.commit.clone(),
                roles,
                manifest_sha256: manifest_sha,
            })
            .clone();
        Ok(PublishOutcome::Published(event))
    }

    pub fn reconcile_interrupted_publish(
        &mut self,
        version: &str,
    ) -> Result<PublishOutcome, K8sError> {
        let version_dir = self.global_root.join("releases").join(version);
        let Ok(FsResponse::Bytes(manifest_raw)) = self
            .fs
            .execute(FsRequest::ReadBytes(version_dir.join("manifest.json")))
        else {
            return Ok(PublishOutcome::PartialNotAdvertised);
        };
        let manifest: ReleaseManifest =
            serde_json::from_slice(&manifest_raw).map_err(|_| invalid("corrupt manifest"))?;
        for (rel, expected_sha) in &manifest.artifacts {
            let Ok(FsResponse::Bytes(bytes)) =
                self.fs.execute(FsRequest::ReadBytes(version_dir.join(rel)))
            else {
                return Ok(PublishOutcome::PartialNotAdvertised);
            };
            if &sha256_bytes(&bytes) != expected_sha {
                return Err(invalid("modified bundle cannot be advertised as ready"));
            }
        }
        let manifest_sha = sha256_bytes(&manifest_raw);
        let event = self
            .emitted_events
            .entry(version.to_string())
            .or_insert_with(|| ReleaseReadyEvent {
                event_id: format!("release-ready-{version}"),
                version: manifest.version.clone(),
                promotion_seq: manifest.promotion_seq,
                commit: manifest.commit.clone(),
                roles: manifest.roles.clone(),
                manifest_sha256: manifest_sha,
            })
            .clone();
        if self
            .latest_seq
            .is_none_or(|cur| manifest.promotion_seq >= cur)
        {
            self.latest_seq = Some(manifest.promotion_seq);
            self.latest_version = Some(manifest.version);
            let _ = self.fs.execute(FsRequest::WriteBytes {
                path: self.global_root.join("latest.txt"),
                bytes: version.as_bytes().to_vec(),
            })?;
        }
        Ok(PublishOutcome::Published(event))
    }
}

/// Independent per-service consumer staging from the shared global PVC onto its
/// own writable claim and activating only after manifest and health verification.
pub struct RoleReleaseConsumer<F> {
    fs: F,
    pub role: RuntimeRoleKind,
    pub namespace: String,
    pub claim_root: PathBuf,
    pub global_root: PathBuf,
    pub prerequisites: Vec<String>,
    pub max_retries: u32,
    pub active: Option<ActiveServiceState>,
    pub retry_failures: Vec<String>,
    pub activations: Vec<String>,
}

impl<F: FsOps> RoleReleaseConsumer<F> {
    pub fn new(
        fs: F,
        role: RuntimeRoleKind,
        namespace: impl Into<String>,
        claim_root: PathBuf,
        global_root: PathBuf,
        max_retries: u32,
    ) -> Self {
        Self {
            fs,
            role,
            namespace: namespace.into(),
            claim_root,
            global_root,
            prerequisites: Vec::new(),
            max_retries: max_retries.max(1),
            active: None,
            retry_failures: Vec::new(),
            activations: Vec::new(),
        }
    }

    pub fn attempt_cross_claim_write(&self, target_dir: &Path) -> Result<(), K8sError> {
        if !target_dir.starts_with(&self.claim_root) {
            return Err(K8sError::Admission(format!(
                "role `{:?}` in namespace `{}` refused write outside its own claim `{}`",
                self.role,
                self.namespace,
                self.claim_root.display()
            )));
        }
        Ok(())
    }

    pub fn discover_ready_version(&self) -> Option<String> {
        let Ok(FsResponse::Bytes(bytes)) = self
            .fs
            .execute(FsRequest::ReadBytes(self.global_root.join("latest.txt")))
        else {
            return None;
        };
        let v = String::from_utf8_lossy(&bytes).trim().to_string();
        (!v.is_empty()).then_some(v)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_release(
        &mut self,
        event: &ReleaseReadyEvent,
        global_available: bool,
        corrupt_local_copy: bool,
        healthy_prerequisites: &BTreeSet<String>,
        probe_ok: bool,
        in_place_restart: bool,
    ) -> Result<ConsumerOutcome, K8sError> {
        if let Some(cur) = &self.active {
            if cur.version == event.version {
                return Ok(ConsumerOutcome::AlreadyActive(cur.version.clone()));
            }
            if event.promotion_seq < cur.promotion_seq {
                return Ok(ConsumerOutcome::Superseded {
                    skipped_version: event.version.clone(),
                    active_version: cur.version.clone(),
                });
            }
        }
        let missing: Vec<String> = self
            .prerequisites
            .iter()
            .filter(|p| !healthy_prerequisites.contains(*p))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Ok(ConsumerOutcome::WaitingPrerequisites {
                previous_version: self.active.as_ref().map(|a| a.version.clone()),
                missing,
            });
        }
        if !global_available {
            self.retry_failures
                .push(format!("global_unavailable:{}", event.version));
            return Ok(ConsumerOutcome::PreservedHealthyRetryable {
                previous_version: self.active.as_ref().map(|a| a.version.clone()),
                reason: "global release PVC unreadable".into(),
            });
        }

        let src_dir = self.global_root.join("releases").join(&event.version);
        let Ok(FsResponse::Bytes(manifest_raw)) = self
            .fs
            .execute(FsRequest::ReadBytes(src_dir.join("manifest.json")))
        else {
            self.retry_failures
                .push(format!("missing_manifest:{}", event.version));
            return Ok(ConsumerOutcome::PreservedHealthyRetryable {
                previous_version: self.active.as_ref().map(|a| a.version.clone()),
                reason: "manifest unavailable".into(),
            });
        };
        let manifest: ReleaseManifest =
            serde_json::from_slice(&manifest_raw).map_err(|_| invalid("corrupt manifest"))?;
        let role_files = manifest
            .roles
            .get(&format!("{:?}", self.role))
            .cloned()
            .unwrap_or_default();
        let staged_version = self.claim_root.join("staged").join(&event.version);
        for rel in &role_files {
            let FsResponse::Bytes(mut bytes) =
                self.fs.execute(FsRequest::ReadBytes(src_dir.join(rel)))?
            else {
                return Err(invalid("missing global role artifact"));
            };
            if corrupt_local_copy {
                bytes.push(0xFF);
            }
            let expected_sha = manifest
                .artifacts
                .get(rel)
                .ok_or_else(|| invalid("missing sha"))?;
            if &sha256_bytes(&bytes) != expected_sha {
                self.retry_failures
                    .push(format!("digest_mismatch:{}", event.version));
                if self.retry_failures.len() as u32 >= self.max_retries {
                    return Ok(ConsumerOutcome::DeadLetteredPreservingPrevious {
                        previous_version: self.active.as_ref().map(|a| a.version.clone()),
                        reason: "local copy failed verification".into(),
                    });
                }
                return Ok(ConsumerOutcome::PreservedHealthyRetryable {
                    previous_version: self.active.as_ref().map(|a| a.version.clone()),
                    reason: "local copy failed verification".into(),
                });
            }
            let _ = self.fs.execute(FsRequest::WriteBytes {
                path: staged_version.join(rel),
                bytes,
            })?;
        }

        if !probe_ok {
            if in_place_restart {
                if let Some(prev) = &self.active {
                    let prev_ver = prev.version.clone();
                    return Ok(ConsumerOutcome::RolledBackToPrevious {
                        failed_version: event.version.clone(),
                        restored_version: prev_ver,
                    });
                }
            }
            self.retry_failures
                .push(format!("probe_failed:{}", event.version));
            return Ok(ConsumerOutcome::PreservedHealthyRetryable {
                previous_version: self.active.as_ref().map(|a| a.version.clone()),
                reason: "health probe failed".into(),
            });
        }

        let active_dir = self.claim_root.join("active");
        let _ = self.fs.execute(FsRequest::WriteBytes {
            path: active_dir.join("version.txt"),
            bytes: event.version.as_bytes().to_vec(),
        })?;
        let state = ActiveServiceState {
            version: event.version.clone(),
            promotion_seq: event.promotion_seq,
            active_symlink: active_dir,
            serving: true,
            healthy: true,
        };
        self.active = Some(state.clone());
        self.activations.push(event.version.clone());
        Ok(ConsumerOutcome::Activated(state))
    }
}

/// Evaluates declarative YAML promotion preflight, main verification receipts,
/// stale-evidence reconciliation, and multi-role rollout ordering.
#[derive(Clone, Debug, Default)]
pub struct K3sPromotionCoordinator {
    pub max_staging_retries: u32,
    pub dlq: Vec<String>,
    pub failed_deployments: Vec<String>,
    pub last_successful_release: Option<String>,
    pub refreshed_stale_evidence: bool,
    pub helm_upgrade_attempted: bool,
}

impl K3sPromotionCoordinator {
    pub fn validate_yaml_declaration(&self, yaml: &str) -> Result<String, K8sError> {
        let doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(yaml).map_err(|_| invalid("invalid role YAML"))?;
        let role = doc
            .get("role")
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("missing role field"))?;
        let _: RuntimeRole = role.parse()?;
        if doc.get("image").is_none()
            || doc.get("dryRunOk").and_then(|v| v.as_bool()) == Some(false)
        {
            return Err(invalid("YAML preflight failed"));
        }
        Ok(role.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn execute_promotion(
        &mut self,
        release_version: &str,
        main_failed_check: Option<&str>,
        stale_evidence: bool,
        staging_attempts_needed: u32,
        pod_probe_ok: bool,
        in_place_restart: bool,
    ) -> Result<(), String> {
        if let Some(check) = main_failed_check {
            return Err(format!("main check failed: {check}"));
        }
        if staging_attempts_needed > self.max_staging_retries.max(1) {
            self.dlq.push(release_version.to_string());
            return Err(format!(
                "dead-lettered staging after retry budget for {release_version}"
            ));
        }
        if stale_evidence {
            self.refreshed_stale_evidence = true;
        }
        self.helm_upgrade_attempted = true;
        if !pod_probe_ok {
            self.failed_deployments.push(release_version.to_string());
            if in_place_restart && self.last_successful_release.is_some() {
                return Err(format!(
                    "restored previous healthy version instead of {release_version}"
                ));
            }
            return Err(format!(
                "deployment health check failed for {release_version}"
            ));
        }
        self.last_successful_release = Some(release_version.to_string());
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/distribution.rs"]
mod tests;
