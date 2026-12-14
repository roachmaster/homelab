//! Per-service owned PVC stager (`forge-service-stager`): verifies the
//! publisher's read-back-verified manifest and ABI contract, copies the role's
//! slice into `/owned/versions/<version>`, atomically rotates `/owned/previous`
//! and `/owned/latest`, and emits `release.service.restart_request@1`.

use super::pvc::{AbiManifest, BundleIdentity, RELEASE_STREAM, RELEASE_SUBJECT};
use super::{sha256_bytes, ReleaseManifest};
use crate::error::K8sError;
use crate::mcp_release::invalid;
use forge_clients::fs::FsOps;
use forge_clients::jetstream::{AcknowledgeClient, JetStreamSession, PullClient, PullRequest};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::{chown, symlink, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

pub const RELEASE_BUNDLE_KIND: &str = "release.bundle.publish@1";
pub const RESTART_REQUEST_DESTINATION: &str = "release.service.restart_request";
pub const ARTIFACT_FETCH_DESTINATION: &str = "release.artifact.fetch";
pub const MAX_FETCH_CHUNK_BYTES: usize = 512 * 1024;
pub const MAX_ARTIFACT_BYTES: usize = 256 * 1024 * 1024;
const OWNED_DIR_MODE: u32 = 0o2775;
pub const ORCHESTRATOR_OWNED_GID: u32 = 10082;
pub const OWNED_RELEASE_ROLES: [&str; 8] = [
    "portal",
    "mcp",
    "source-agent",
    "ci",
    "pg-proxy",
    "event-relay",
    "branch-guardian",
    "github-observer",
];

/// Durable `FORGE_RELEASES` (`forge.releases.ready`) message emitted by sub-slice A.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseReadyAnnouncement {
    pub schema_version: u16,
    pub event_id: String,
    pub kind: String,
    pub version: String,
    pub promotion_seq: u64,
    pub commit: String,
    pub abi_epoch: u32,
    pub manifest_sha256: String,
    pub roles: Vec<String>,
}

impl ReleaseReadyAnnouncement {
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, K8sError> {
        let parsed: Self =
            serde_json::from_slice(bytes).map_err(|e| K8sError::Parse(e.to_string()))?;
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn validate(&self) -> Result<(), K8sError> {
        if self.schema_version != 1
            || self.kind != RELEASE_BUNDLE_KIND
            || self.event_id.is_empty()
            || self.promotion_seq == 0
            || self.abi_epoch == 0
            || !is_hex(&self.commit, 40)
            || !is_hex(&self.manifest_sha256, 64)
            || self.version != format!("{:06}-{}", self.promotion_seq, &self.commit[..8])
            || self.roles.is_empty()
            || self.roles.iter().any(|r| !is_dns_label(r))
        {
            return Err(invalid("invalid FORGE_RELEASES announcement"));
        }
        Ok(())
    }
}

/// Active metadata persisted under `/owned/versions/<version>/active.json` and
/// selected atomically via `/owned/active.json -> latest/active.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedActiveMetadata {
    pub version: String,
    pub promotion_seq: u64,
    pub abi_epoch: u32,
    pub manifest_sha256: String,
}

/// Zero-RBAC restart request payload dispatched to `release.service.restart_request@1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRestartRequest {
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

/// Durable journal written before flipping `/owned/latest` so an interruption
/// between the `latest` and `previous` renames always recovers the rollback target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RotationIntent {
    from_version: Option<String>,
    target_version: String,
}

impl ServiceRestartRequest {
    pub fn request_id(&self) -> String {
        format!(
            "restart-request-{}-{}",
            self.service_role, self.target_version
        )
    }
}

/// Durable confirmation returned by `POST /forge/v1/dispatch` (`202 Accepted`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartRequestReceipt {
    pub event_id: String,
    pub request_id: String,
}

/// Static configuration for one `forge-service-stager` sidecar instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceStagerConfig {
    pub role: String,
    pub namespace: String,
    pub deployment: String,
    pub owned_root: PathBuf,
}

impl ServiceStagerConfig {
    fn validate(&self) -> Result<(), K8sError> {
        if !is_dns_label(&self.role)
            || !is_dns_label(&self.namespace)
            || !is_dns_label(&self.deployment)
        {
            return Err(invalid("invalid service stager identity"));
        }
        Ok(())
    }
}

/// Observable outcome of processing one `FORGE_RELEASES` announcement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StageOutcome {
    StagedAndRestartRequested {
        from_version: Option<String>,
        target_version: String,
        abi_epoch: u32,
        staged_manifest_sha256: String,
        receipt: RestartRequestReceipt,
    },
    AlreadyActive {
        version: String,
        replayed_restart_request: bool,
    },
    Superseded {
        skipped_version: String,
        active_version: String,
    },
    NotTargeted {
        version: String,
    },
}

/// Observable outcome of first-boot owned-tree priming (`--prime-first-boot`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrimeOutcome {
    Primed { version: String },
    AlreadyPrimed { version: String },
}

/// Narrow read-only source of immutable global release bytes (local PVC or `mac-mini` HTTPS fetch).
pub trait ReleaseArtifactSource {
    fn read_manifest(&self, version: &str, manifest_sha256: &str) -> Result<Vec<u8>, K8sError>;

    fn read_artifact(
        &self,
        version: &str,
        role: &str,
        relative_path: &str,
        manifest_sha256: &str,
    ) -> Result<Vec<u8>, K8sError>;

    /// Relative paths of empty directories present in the source release tree.
    fn list_empty_dirs(&self, _version: &str) -> Result<Vec<String>, K8sError> {
        Ok(vec!["lib".into()])
    }

    /// Relative paths of source directories to preserve in the owned tree.
    fn list_directories(&self, version: &str) -> Result<Vec<String>, K8sError> {
        self.list_empty_dirs(version)
    }

    /// Read the active release identity pointer (`latest.json`) for self-priming
    /// an empty owned release tree on first boot.
    fn read_latest_identity(&self) -> Result<Vec<u8>, K8sError> {
        Err(invalid(
            "artifact source does not expose latest release identity",
        ))
    }
}

/// Mission Control read-only `/global-release` PVC source over `FsOps`.
pub struct GlobalPvcArtifactSource<F> {
    fs: F,
    global_root: PathBuf,
}

impl<F: FsOps> GlobalPvcArtifactSource<F> {
    pub fn new(fs: F, global_root: PathBuf) -> Self {
        Self { fs, global_root }
    }
}

impl<F: FsOps> ReleaseArtifactSource for GlobalPvcArtifactSource<F> {
    fn read_manifest(&self, version: &str, _manifest_sha256: &str) -> Result<Vec<u8>, K8sError> {
        validate_version(version)?;
        let path = self
            .global_root
            .join("releases")
            .join(version)
            .join("manifest.json");
        Ok(self.fs.read_bytes(path)?)
    }

    fn read_artifact(
        &self,
        version: &str,
        _role: &str,
        relative_path: &str,
        _manifest_sha256: &str,
    ) -> Result<Vec<u8>, K8sError> {
        validate_version(version)?;
        validate_relative_path(relative_path)?;
        let path = self
            .global_root
            .join("releases")
            .join(version)
            .join(relative_path);
        Ok(self.fs.read_bytes(path)?)
    }

    fn list_empty_dirs(&self, version: &str) -> Result<Vec<String>, K8sError> {
        let directories = self.list_directories(version)?;
        let release_dir = self.global_root.join("releases").join(version);
        let mut empty = Vec::new();
        for relative in directories {
            if io(fs::read_dir(release_dir.join(&relative)))?
                .next()
                .is_none()
            {
                empty.push(relative);
            }
        }
        empty.sort();
        Ok(empty)
    }

    fn list_directories(&self, version: &str) -> Result<Vec<String>, K8sError> {
        validate_version(version)?;
        let release_dir = self.global_root.join("releases").join(version);
        let mut directories = Vec::new();
        collect_release_directories(&release_dir, &release_dir, &mut directories)?;
        Ok(directories)
    }

    fn read_latest_identity(&self) -> Result<Vec<u8>, K8sError> {
        Ok(self.fs.read_bytes(self.global_root.join("latest.json"))?)
    }
}

/// Bounded chunk fetch request matching `release.artifact.fetch@1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactFetchRequest {
    pub version: String,
    pub role: String,
    pub artifact_path: String,
    pub manifest_sha256: String,
    pub offset: u64,
    pub max_bytes: usize,
}

/// Verified chunk response matching `release.artifact.fetch@1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactFetchChunk {
    pub version: String,
    pub role: String,
    pub artifact_path: String,
    pub manifest_sha256: String,
    pub artifact_sha256: String,
    pub offset: u64,
    pub total_bytes: u64,
    pub eof: bool,
    pub chunk_sha256: String,
    pub data_base64: String,
}

/// Cross-node `mac-mini` artifact source streaming verified chunks via `release.artifact.fetch@1`.
pub struct RemoteArtifactFetchSource<C> {
    client: C,
    role: String,
    chunk_size: usize,
}

impl<C> RemoteArtifactFetchSource<C>
where
    C: IoClient<Request = ArtifactFetchRequest, Response = ArtifactFetchChunk, Error = K8sError>,
{
    pub fn new(client: C, role: impl Into<String>, chunk_size: usize) -> Self {
        Self {
            client,
            role: role.into(),
            chunk_size: chunk_size.clamp(1, MAX_FETCH_CHUNK_BYTES),
        }
    }

    fn fetch_full(
        &self,
        version: &str,
        role: &str,
        artifact_path: &str,
        manifest_sha256: &str,
    ) -> Result<Vec<u8>, K8sError> {
        validate_version(version)?;
        if artifact_path != "manifest.json" {
            validate_relative_path(artifact_path)?;
        }
        let mut out = Vec::new();
        let mut offset = 0u64;
        let mut expected_total: Option<u64> = None;
        let mut expected_sha: Option<String> = None;
        loop {
            let chunk = self.client.execute(ArtifactFetchRequest {
                version: version.to_string(),
                role: role.to_string(),
                artifact_path: artifact_path.to_string(),
                manifest_sha256: manifest_sha256.to_string(),
                offset,
                max_bytes: self.chunk_size,
            })?;
            if chunk.version != version
                || chunk.role != role
                || chunk.artifact_path != artifact_path
                || chunk.manifest_sha256 != manifest_sha256
                || chunk.offset != offset
                || !is_hex(&chunk.artifact_sha256, 64)
                || !is_hex(&chunk.chunk_sha256, 64)
                || chunk.total_bytes as usize > MAX_ARTIFACT_BYTES
            {
                return Err(invalid("release.artifact.fetch chunk metadata mismatch"));
            }
            if let Some(total) = expected_total {
                if chunk.total_bytes != total {
                    return Err(invalid("release.artifact.fetch total_bytes drifted"));
                }
            } else {
                expected_total = Some(chunk.total_bytes);
            }
            if let Some(sha) = &expected_sha {
                if &chunk.artifact_sha256 != sha {
                    return Err(invalid("release.artifact.fetch artifact_sha256 drifted"));
                }
            } else {
                expected_sha = Some(chunk.artifact_sha256.clone());
            }
            let decoded = decode_base64(&chunk.data_base64)?;
            if decoded.len() > self.chunk_size || sha256_bytes(&decoded) != chunk.chunk_sha256 {
                return Err(invalid("release.artifact.fetch chunk SHA-256 mismatch"));
            }
            if decoded.is_empty() && !chunk.eof {
                return Err(invalid(
                    "release.artifact.fetch stalled with empty non-EOF chunk",
                ));
            }
            out.extend_from_slice(&decoded);
            offset = offset
                .checked_add(decoded.len() as u64)
                .ok_or_else(|| invalid("release.artifact.fetch offset overflow"))?;
            if out.len() > MAX_ARTIFACT_BYTES || offset > chunk.total_bytes {
                return Err(invalid("release.artifact.fetch exceeded declared size"));
            }
            if chunk.eof {
                if offset != chunk.total_bytes {
                    return Err(invalid("release.artifact.fetch truncated before EOF"));
                }
                if sha256_bytes(&out) != chunk.artifact_sha256 {
                    return Err(invalid(
                        "release.artifact.fetch reassembled SHA-256 mismatch",
                    ));
                }
                return Ok(out);
            }
        }
    }
}

impl<C> ReleaseArtifactSource for RemoteArtifactFetchSource<C>
where
    C: IoClient<Request = ArtifactFetchRequest, Response = ArtifactFetchChunk, Error = K8sError>,
{
    fn read_manifest(&self, version: &str, manifest_sha256: &str) -> Result<Vec<u8>, K8sError> {
        self.fetch_full(version, &self.role, "manifest.json", manifest_sha256)
    }

    fn read_artifact(
        &self,
        version: &str,
        role: &str,
        relative_path: &str,
        manifest_sha256: &str,
    ) -> Result<Vec<u8>, K8sError> {
        self.fetch_full(version, role, relative_path, manifest_sha256)
    }
}

/// Per-service stager managing `/owned/{staged,versions,previous,latest,active.json}`.
pub struct OwnedPvcStager<F> {
    fs: F,
    config: ServiceStagerConfig,
    owned_dir_gid: u32,
}

impl<F: FsOps> OwnedPvcStager<F> {
    pub fn new(fs: F, config: ServiceStagerConfig) -> Self {
        Self {
            fs,
            config,
            owned_dir_gid: ORCHESTRATOR_OWNED_GID,
        }
    }

    /// Override the target group ID applied to `/owned` directories during
    /// creation and repair. Production callers use [`OwnedPvcStager::new`],
    /// which defaults to [`ORCHESTRATOR_OWNED_GID`] (`10082`).
    pub fn with_owned_dir_gid(mut self, gid: u32) -> Self {
        self.owned_dir_gid = gid;
        self
    }

    pub fn owned_dir_gid(&self) -> u32 {
        self.owned_dir_gid
    }

    pub fn config(&self) -> &ServiceStagerConfig {
        &self.config
    }

    /// Self-prime an empty or absent `/owned` tree from the active global
    /// release (`latest.json`) with full stager layout (`versions/<v>/`,
    /// in-version `active.json`, `latest` + `previous` symlinks, root
    /// `active.json` symlink), declared `target_uid:owned_dir_gid` ownership,
    /// and `0o2775` directory modes. When `/owned` is already primed, returns
    /// [`PrimeOutcome::AlreadyPrimed`] as a zero-mutation no-op.
    pub fn prime_first_boot<S: ReleaseArtifactSource>(
        &self,
        source: &S,
        target_uid: Option<u32>,
    ) -> Result<PrimeOutcome, K8sError> {
        self.config.validate()?;
        if !io(self.config.owned_root.try_exists())? {
            io(fs::create_dir_all(&self.config.owned_root))?;
        }
        let owned_root = io(self.config.owned_root.canonicalize())?;

        // Fast no-op path for already-primed trees (second boot touches nothing).
        if let Some((cur_ver, _)) = read_current_active(&self.fs, &owned_root)? {
            let active_link = owned_root.join("active.json");
            if matches!(fs::read_link(&active_link), Ok(ref t) if t == Path::new("latest/active.json"))
            {
                return Ok(PrimeOutcome::AlreadyPrimed { version: cur_ver });
            }
        }

        // Verify the active global release BEFORE mutating /owned beyond locking.
        let identity_bytes = source.read_latest_identity()?;
        let identity: BundleIdentity = decode(&identity_bytes)?;
        let announcement = ReleaseReadyAnnouncement {
            schema_version: 1,
            event_id: format!("first-boot-prime-{}", identity.version),
            kind: RELEASE_BUNDLE_KIND.into(),
            version: identity.version,
            promotion_seq: identity.promotion_seq,
            commit: identity.commit,
            abi_epoch: identity.abi_epoch,
            manifest_sha256: identity.manifest_sha256,
            roles: vec![self.config.role.clone()],
        };
        announcement.validate()?;

        let (manifest_bytes, verified_files, _abi, preserved_dirs) =
            self.verify_release_slice(&announcement, source, None)?;

        // Align root ownership before opening lock so non-root stager owns the lock too.
        ensure_owned_dir_ownership_and_mode(&owned_root, target_uid, self.owned_dir_gid)?;
        let lock = open_stager_lock(&owned_root)?;
        io(lock.lock())?;
        if let Some(uid) = target_uid {
            io(chown(
                owned_root.join(".stager.lock"),
                Some(uid),
                Some(self.owned_dir_gid),
            ))?;
        }
        if let Some((cur_ver, _)) = read_current_active(&self.fs, &owned_root)? {
            ensure_active_metadata_link(&owned_root)?;
            return Ok(PrimeOutcome::AlreadyPrimed { version: cur_ver });
        }

        let version = &announcement.version;
        let version_dir = owned_root.join("versions").join(version);
        let staged_dir = owned_root.join("staged").join(version);
        let active_meta = OwnedActiveMetadata {
            version: version.clone(),
            promotion_seq: announcement.promotion_seq,
            abi_epoch: announcement.abi_epoch,
            manifest_sha256: announcement.manifest_sha256.clone(),
        };
        let active_meta_bytes = json(&active_meta)?;

        if io(version_dir.try_exists())? {
            verify_directory_contents(
                &self.fs,
                &version_dir,
                &verified_files,
                &announcement.manifest_sha256,
                &sha256_bytes(&active_meta_bytes),
            )?;
            for rel_dir in &preserved_dirs {
                create_owned_dir_all(&version_dir, &version_dir.join(rel_dir), self.owned_dir_gid)?;
            }
        } else {
            remove_dir_if_exists(&staged_dir)?;
            create_owned_dir_all(&owned_root, &staged_dir, self.owned_dir_gid)?;
            for (rel, (bytes, _)) in &verified_files {
                let dest = staged_dir.join(rel);
                if let Some(parent) = dest.parent() {
                    create_owned_dir_all(&staged_dir, parent, self.owned_dir_gid)?;
                }
                self.fs.write_bytes(dest.clone(), bytes.clone())?;
                let mode = if rel.starts_with("bin/") {
                    0o755
                } else {
                    0o644
                };
                io(fs::set_permissions(&dest, fs::Permissions::from_mode(mode)))?;
            }
            for rel_dir in &preserved_dirs {
                create_owned_dir_all(&staged_dir, &staged_dir.join(rel_dir), self.owned_dir_gid)?;
            }
            self.fs
                .write_bytes(staged_dir.join("manifest.json"), manifest_bytes)?;
            self.fs
                .write_bytes(staged_dir.join("active.json"), active_meta_bytes.clone())?;
            if let Err(err) = verify_directory_contents(
                &self.fs,
                &staged_dir,
                &verified_files,
                &announcement.manifest_sha256,
                &sha256_bytes(&active_meta_bytes),
            ) {
                let _ = fs::remove_dir_all(&staged_dir);
                return Err(err);
            }
            sync_tree(&staged_dir)?;
            let versions_dir = owned_root.join("versions");
            create_owned_dir_all(&owned_root, &versions_dir, self.owned_dir_gid)?;
            io(fs::rename(&staged_dir, &version_dir))?;
            sync_dir(&versions_dir)?;
        }

        // Create full selector layout: latest, previous, and root active.json.
        let version_rel = Path::new("versions").join(version);
        atomic_symlink(&owned_root, ".latest.next", "latest", &version_rel)?;
        atomic_symlink(&owned_root, ".previous.next", "previous", &version_rel)?;
        ensure_active_metadata_link(&owned_root)?;

        // Align ownership (target_uid:owned_dir_gid) and 0o2775 directory modes across
        // the entire owned tree so the non-root stager sidecar never hits chown EPERM.
        ensure_owned_tree_ownership_and_modes(&owned_root, target_uid, self.owned_dir_gid)?;
        sync_dir(&owned_root)?;
        Ok(PrimeOutcome::Primed {
            version: version.clone(),
        })
    }

    #[allow(clippy::type_complexity)]
    fn verify_release_slice<S: ReleaseArtifactSource>(
        &self,
        announcement: &ReleaseReadyAnnouncement,
        source: &S,
        current_abi_epoch: Option<u32>,
    ) -> Result<
        (
            Vec<u8>,
            BTreeMap<String, (Vec<u8>, String)>,
            AbiManifest,
            Vec<String>,
        ),
        K8sError,
    > {
        let manifest_bytes =
            source.read_manifest(&announcement.version, &announcement.manifest_sha256)?;
        if sha256_bytes(&manifest_bytes) != announcement.manifest_sha256 {
            return Err(invalid(
                "global release manifest SHA-256 disagrees with announcement",
            ));
        }
        let manifest: ReleaseManifest = decode(&manifest_bytes)?;
        if manifest.version != announcement.version
            || manifest.promotion_seq != announcement.promotion_seq
            || manifest.commit != announcement.commit
        {
            return Err(invalid("global release manifest identity mismatch"));
        }
        let Some(role_paths) = manifest.roles.get(&self.config.role) else {
            return Err(invalid("announced role absent from release manifest"));
        };
        if role_paths.is_empty() {
            return Err(invalid("release manifest declares empty role slice"));
        }
        let mut required_paths: Vec<String> = role_paths.clone();
        if !required_paths.iter().any(|p| p == "abi/abi.json") {
            required_paths.push("abi/abi.json".into());
        }
        required_paths.sort();
        required_paths.dedup();

        let mut verified_files: BTreeMap<String, (Vec<u8>, String)> = BTreeMap::new();
        for rel in &required_paths {
            validate_relative_path(rel)?;
            let expected_sha = manifest
                .artifacts
                .get(rel)
                .filter(|sha| is_hex(sha, 64))
                .ok_or_else(|| invalid("manifest missing SHA-256 digest for role artifact"))?;
            let bytes = source.read_artifact(
                &announcement.version,
                &self.config.role,
                rel,
                &announcement.manifest_sha256,
            )?;
            if bytes.is_empty() || &sha256_bytes(&bytes) != expected_sha {
                return Err(invalid(&format!(
                    "global artifact `{rel}` failed manifest SHA-256 verification"
                )));
            }
            verified_files.insert(rel.clone(), (bytes, expected_sha.clone()));
        }

        let (abi_bytes, _) = verified_files
            .get("abi/abi.json")
            .ok_or_else(|| invalid("missing verified abi/abi.json"))?;
        let abi: AbiManifest = decode(abi_bytes)?;
        validate_abi(&abi, announcement, current_abi_epoch)?;

        let mut preserved_dirs = source.list_directories(&announcement.version)?;
        preserved_dirs.push("lib".into());
        for rel_dir in &preserved_dirs {
            validate_relative_dir_path(rel_dir)?;
        }
        preserved_dirs.sort();
        preserved_dirs.dedup();

        Ok((manifest_bytes, verified_files, abi, preserved_dirs))
    }

    /// Recover any interrupted `/owned/latest` + `/owned/previous` rotation
    /// recorded in `.rotation.intent` and repair `/owned` directory modes
    /// (`0o2775`) and orchestrator group ownership before handling deliveries.
    pub fn recover_pending_rotation(&self) -> Result<(), K8sError> {
        self.config.validate()?;
        let owned_root = io(self.config.owned_root.canonicalize())?;
        let lock = open_stager_lock(&owned_root)?;
        io(lock.lock())?;
        recover_rotation(&owned_root)?;
        repair_owned_dir_tree(&owned_root, self.owned_dir_gid)?;
        sync_dir(&owned_root)
    }

    /// Verify the global release against its publisher manifest, stage into
    /// `/owned/versions/<version>`, atomically rotate `/owned/latest` and
    /// `/owned/previous` with crash-safe recovery, and emit `release.service.restart_request@1`.
    pub fn stage_release<S, E>(
        &self,
        announcement: &ReleaseReadyAnnouncement,
        source: &S,
        emitter: &E,
    ) -> Result<StageOutcome, K8sError>
    where
        S: ReleaseArtifactSource,
        E: IoClient<
            Request = ServiceRestartRequest,
            Response = RestartRequestReceipt,
            Error = K8sError,
        >,
    {
        self.stage_release_with_hook(announcement, source, emitter, |_| Ok(()))
    }

    fn stage_release_with_hook<S, E, H>(
        &self,
        announcement: &ReleaseReadyAnnouncement,
        source: &S,
        emitter: &E,
        after_latest_rename: H,
    ) -> Result<StageOutcome, K8sError>
    where
        S: ReleaseArtifactSource,
        E: IoClient<
            Request = ServiceRestartRequest,
            Response = RestartRequestReceipt,
            Error = K8sError,
        >,
        H: FnOnce(&Path) -> Result<(), K8sError>,
    {
        self.config.validate()?;
        announcement.validate()?;
        if !announcement.roles.iter().any(|r| r == &self.config.role) {
            return Ok(StageOutcome::NotTargeted {
                version: announcement.version.clone(),
            });
        }

        let owned_root = io(self.config.owned_root.canonicalize())?;
        let lock = open_stager_lock(&owned_root)?;
        io(lock.lock())?;
        recover_rotation(&owned_root)?;

        let current = read_current_active(&self.fs, &owned_root)?;
        if let Some((ref cur_ver, ref cur_meta)) = current {
            if cur_ver == &announcement.version {
                if cur_meta.manifest_sha256 != announcement.manifest_sha256
                    || cur_meta.abi_epoch != announcement.abi_epoch
                    || cur_meta.promotion_seq != announcement.promotion_seq
                {
                    return Err(invalid(
                        "active owned version disagrees with announced manifest identity",
                    ));
                }
                let version_dir = owned_root.join("versions").join(cur_ver);
                let abi_bytes = self.fs.read_bytes(version_dir.join("abi/abi.json"))?;
                let abi: AbiManifest = decode(&abi_bytes)?;
                validate_abi(&abi, announcement, Some(cur_meta.abi_epoch))?;
                // Repair the init-container contract for releases staged by older versions.
                create_owned_dir_all(&version_dir, &version_dir.join("lib"), self.owned_dir_gid)?;
                sync_dir(&version_dir)?;
                repair_owned_dir_tree(&owned_root, self.owned_dir_gid)?;
                sync_dir(&owned_root)?;
                let prev_ver = read_symlink_version(&owned_root.join("previous"))?;
                let replayed = emit_restart_once(
                    &owned_root,
                    &self.config,
                    self.owned_dir_gid,
                    prev_ver,
                    announcement,
                    abi.coupled_roles,
                    emitter,
                )?
                .is_some();
                return Ok(StageOutcome::AlreadyActive {
                    version: announcement.version.clone(),
                    replayed_restart_request: replayed,
                });
            }
            if cur_meta.promotion_seq > announcement.promotion_seq {
                return Ok(StageOutcome::Superseded {
                    skipped_version: announcement.version.clone(),
                    active_version: cur_ver.clone(),
                });
            }
            if cur_meta.promotion_seq == announcement.promotion_seq {
                return Err(invalid(
                    "conflicting release shares promotion_seq with active owned version",
                ));
            }
        }

        // Phase 1: Verify manifest, ABI, and every role slice artifact BEFORE staging
        // any release files or mutating /owned selectors (only the claim-local
        // .stager.lock file exists prior to verification).
        let (manifest_bytes, verified_files, abi, preserved_dirs) = self.verify_release_slice(
            announcement,
            source,
            current.as_ref().map(|(_, m)| m.abi_epoch),
        )?;

        // Phase 2: Stage into /owned/staged/<version>, read-back verify, promote to /owned/versions/<version>.
        let version = &announcement.version;
        let version_dir = owned_root.join("versions").join(version);
        let staged_dir = owned_root.join("staged").join(version);
        let active_meta = OwnedActiveMetadata {
            version: version.clone(),
            promotion_seq: announcement.promotion_seq,
            abi_epoch: announcement.abi_epoch,
            manifest_sha256: announcement.manifest_sha256.clone(),
        };
        let active_meta_bytes = json(&active_meta)?;

        if io(version_dir.try_exists())? {
            verify_directory_contents(
                &self.fs,
                &version_dir,
                &verified_files,
                &announcement.manifest_sha256,
                &sha256_bytes(&active_meta_bytes),
            )?;
            for rel_dir in &preserved_dirs {
                create_owned_dir_all(&version_dir, &version_dir.join(rel_dir), self.owned_dir_gid)?;
            }
            repair_owned_dir_tree(&owned_root, self.owned_dir_gid)?;
            sync_dir(&owned_root)?;
        } else {
            remove_dir_if_exists(&staged_dir)?;
            create_owned_dir_all(&owned_root, &staged_dir, self.owned_dir_gid)?;
            for (rel, (bytes, _)) in &verified_files {
                let dest = staged_dir.join(rel);
                if let Some(parent) = dest.parent() {
                    create_owned_dir_all(&staged_dir, parent, self.owned_dir_gid)?;
                }
                self.fs.write_bytes(dest.clone(), bytes.clone())?;
                let mode = if rel.starts_with("bin/") {
                    0o755
                } else {
                    0o644
                };
                io(fs::set_permissions(&dest, fs::Permissions::from_mode(mode)))?;
            }
            for rel_dir in &preserved_dirs {
                create_owned_dir_all(&staged_dir, &staged_dir.join(rel_dir), self.owned_dir_gid)?;
            }
            self.fs
                .write_bytes(staged_dir.join("manifest.json"), manifest_bytes)?;
            self.fs
                .write_bytes(staged_dir.join("active.json"), active_meta_bytes.clone())?;

            if let Err(err) = verify_directory_contents(
                &self.fs,
                &staged_dir,
                &verified_files,
                &announcement.manifest_sha256,
                &sha256_bytes(&active_meta_bytes),
            ) {
                let _ = fs::remove_dir_all(&staged_dir);
                return Err(err);
            }
            sync_tree(&staged_dir)?;
            let versions_dir = owned_root.join("versions");
            create_owned_dir_all(&owned_root, &versions_dir, self.owned_dir_gid)?;
            io(fs::rename(&staged_dir, &version_dir))?;
            ensure_owned_dir_tree_modes(&versions_dir, self.owned_dir_gid)?;
            sync_dir(&versions_dir)?;
            sync_dir(&owned_root)?;
        }

        // Phase 3: Rotate /owned/latest first, then /owned/previous, guarded by a
        // durable .rotation.intent journal so an interruption between the renames
        // never persists previous == latest and always recovers the rollback target.
        let prev_version = current.map(|(v, _)| v);
        rotate_selectors_with_hook(
            &owned_root,
            prev_version.as_deref(),
            version,
            after_latest_rename,
        )?;

        // Phase 4: Emit release.service.restart_request@1 AFTER rotation is durable.
        let receipt = emit_restart_once(
            &owned_root,
            &self.config,
            self.owned_dir_gid,
            prev_version.clone(),
            announcement,
            abi.coupled_roles,
            emitter,
        )?
        .ok_or_else(|| invalid("restart request already journaled for freshly staged version"))?;

        Ok(StageOutcome::StagedAndRestartRequested {
            from_version: prev_version,
            target_version: version.clone(),
            abi_epoch: announcement.abi_epoch,
            staged_manifest_sha256: announcement.manifest_sha256.clone(),
            receipt,
        })
    }
}

/// Pull one durable delivery from `FORGE_RELEASES`, stage and emit
/// `release.service.restart_request@1`, and acknowledge ONLY after durable confirmation.
pub fn consume_one_release_delivery<F, S, E>(
    session: &JetStreamSession,
    stager: &OwnedPvcStager<F>,
    source: &S,
    emitter: &E,
    wait: Duration,
) -> Result<Option<StageOutcome>, K8sError>
where
    F: FsOps,
    S: ReleaseArtifactSource,
    E: IoClient<
        Request = ServiceRestartRequest,
        Response = RestartRequestReceipt,
        Error = K8sError,
    >,
{
    let pull = PullClient(session);
    let delivery = pull
        .execute(PullRequest {
            stream: RELEASE_STREAM,
            consumer: stager.config().role.clone(),
            wait,
        })
        .map_err(|e| K8sError::NotReady(e.to_string()))?;
    let Some(delivery) = delivery else {
        return Ok(None);
    };
    if delivery.subject() != RELEASE_SUBJECT {
        return Err(invalid("unexpected FORGE_RELEASES subject"));
    }
    let announcement = ReleaseReadyAnnouncement::from_json_bytes(delivery.payload())?;
    let outcome = stager.stage_release(&announcement, source, emitter)?;
    AcknowledgeClient {
        session,
        delivery: &delivery,
    }
    .execute(())
    .map_err(|e| K8sError::NotReady(e.to_string()))?;
    Ok(Some(outcome))
}

fn open_stager_lock(owned_root: &Path) -> Result<File, K8sError> {
    io(File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(owned_root.join(".stager.lock")))
}

fn write_rotation_intent(owned_root: &Path, intent: &RotationIntent) -> Result<(), K8sError> {
    let tmp = owned_root.join(".rotation.intent.next");
    let final_path = owned_root.join(".rotation.intent");
    io(fs::write(&tmp, json(intent)?))?;
    io(io(File::open(&tmp))?.sync_all())?;
    io(fs::rename(&tmp, &final_path))?;
    sync_dir(owned_root)
}

fn remove_file_if_exists(path: &Path) -> Result<(), K8sError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(K8sError::Io(err.to_string())),
    }
}

fn recover_rotation(owned_root: &Path) -> Result<(), K8sError> {
    let intent_path = owned_root.join(".rotation.intent");
    let raw = match fs::read(&intent_path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(K8sError::Io(err.to_string())),
    };
    let intent: RotationIntent = decode(&raw)?;
    validate_version(&intent.target_version)?;
    if let Some(ref prev) = intent.from_version {
        validate_version(prev)?;
        if prev == &intent.target_version {
            return Err(invalid(
                "rotation intent has identical from and target versions",
            ));
        }
    }
    let current_latest = read_symlink_version(&owned_root.join("latest"))?;
    if current_latest.as_deref() == Some(intent.target_version.as_str()) {
        ensure_active_metadata_link(owned_root)?;
        if let Some(ref prev) = intent.from_version {
            if !io(owned_root.join("versions").join(prev).try_exists())? {
                return Err(invalid(
                    "rotation recovery missing previous version directory",
                ));
            }
            atomic_symlink(
                owned_root,
                ".previous.next",
                "previous",
                &Path::new("versions").join(prev),
            )?;
        }
        remove_file_if_exists(&intent_path)?;
        sync_dir(owned_root)?;
        return Ok(());
    }
    if current_latest == intent.from_version {
        // Interrupted before the `latest` rename took effect; selectors are intact.
        remove_file_if_exists(&intent_path)?;
        sync_dir(owned_root)?;
        return Ok(());
    }
    Err(invalid(
        "rotation intent disagrees with owned latest selector",
    ))
}

fn rotate_selectors_with_hook<H>(
    owned_root: &Path,
    prev_version: Option<&str>,
    target_version: &str,
    after_latest_rename: H,
) -> Result<(), K8sError>
where
    H: FnOnce(&Path) -> Result<(), K8sError>,
{
    ensure_active_metadata_link(owned_root)?;
    write_rotation_intent(
        owned_root,
        &RotationIntent {
            from_version: prev_version.map(str::to_string),
            target_version: target_version.to_string(),
        },
    )?;
    atomic_symlink(
        owned_root,
        ".latest.next",
        "latest",
        &Path::new("versions").join(target_version),
    )?;
    after_latest_rename(owned_root)?;
    if let Some(prev) = prev_version {
        atomic_symlink(
            owned_root,
            ".previous.next",
            "previous",
            &Path::new("versions").join(prev),
        )?;
    }
    remove_file_if_exists(&owned_root.join(".rotation.intent"))?;
    sync_dir(owned_root)
}

fn emit_restart_once<E>(
    owned_root: &Path,
    config: &ServiceStagerConfig,
    owned_dir_gid: u32,
    from_version: Option<String>,
    announcement: &ReleaseReadyAnnouncement,
    coupled_roles: Vec<Vec<String>>,
    emitter: &E,
) -> Result<Option<RestartRequestReceipt>, K8sError>
where
    E: IoClient<
        Request = ServiceRestartRequest,
        Response = RestartRequestReceipt,
        Error = K8sError,
    >,
{
    let journal_dir = owned_root.join(".restart-requested");
    let receipt_path = journal_dir.join(&announcement.version);
    if io(receipt_path.try_exists())? {
        return Ok(None);
    }
    // Guarantee selector and metadata durability on EVERY path (including
    // already-active replays) before submitting a restart request.
    ensure_active_metadata_link(owned_root)?;
    sync_dir(owned_root)?;
    let request = ServiceRestartRequest {
        service_role: config.role.clone(),
        namespace: config.namespace.clone(),
        deployment: config.deployment.clone(),
        from_version,
        target_version: announcement.version.clone(),
        promotion_seq: announcement.promotion_seq,
        abi_epoch: announcement.abi_epoch,
        staged_manifest_sha256: announcement.manifest_sha256.clone(),
        coupled_roles,
    };
    let expected_req_id = request.request_id();
    let receipt = emitter.execute(request)?;
    if receipt.request_id != expected_req_id || receipt.event_id.is_empty() {
        return Err(K8sError::HttpProbe(
            "restart request acceptance did not identify the submitted request".into(),
        ));
    }
    create_owned_dir_all(owned_root, &journal_dir, owned_dir_gid)?;
    io(fs::write(&receipt_path, json(&receipt)?))?;
    io(io(File::open(&receipt_path))?.sync_all())?;
    sync_dir(&journal_dir)?;
    sync_dir(owned_root)?;
    Ok(Some(receipt))
}

fn validate_abi(
    abi: &AbiManifest,
    announcement: &ReleaseReadyAnnouncement,
    current_abi_epoch: Option<u32>,
) -> Result<(), K8sError> {
    if abi.schema_version != 1
        || abi.version != announcement.version
        || abi.promotion_seq != announcement.promotion_seq
        || abi.commit != announcement.commit
        || abi.abi_epoch != announcement.abi_epoch
        || abi.min_compatible_abi_epoch == 0
        || abi.min_compatible_abi_epoch > abi.abi_epoch
        || abi.contracts.forge_envelope_version != 1
        || abi.contracts.forge_dispatch_contract_version != 1
    {
        return Err(invalid(
            "release ABI descriptor failed compatibility validation",
        ));
    }
    if let Some(active_epoch) = current_abi_epoch {
        if abi.abi_epoch < active_epoch {
            return Err(invalid(
                "release ABI epoch cannot regress below active owned epoch",
            ));
        }
    }
    Ok(())
}

fn verify_directory_contents<F: FsOps>(
    fs: &F,
    dir: &Path,
    verified_files: &BTreeMap<String, (Vec<u8>, String)>,
    expected_manifest_sha: &str,
    expected_active_sha: &str,
) -> Result<(), K8sError> {
    for (rel, (_, expected_sha)) in verified_files {
        let actual = fs.read_bytes(dir.join(rel))?;
        if sha256_bytes(&actual) != *expected_sha {
            return Err(invalid(&format!(
                "owned read-back SHA-256 mismatch for {rel}"
            )));
        }
    }
    let manifest_back = fs.read_bytes(dir.join("manifest.json"))?;
    if sha256_bytes(&manifest_back) != expected_manifest_sha {
        return Err(invalid(
            "owned read-back SHA-256 mismatch for manifest.json",
        ));
    }
    let active_back = fs.read_bytes(dir.join("active.json"))?;
    if sha256_bytes(&active_back) != expected_active_sha {
        return Err(invalid("owned read-back SHA-256 mismatch for active.json"));
    }
    Ok(())
}

fn read_current_active<F: FsOps>(
    fs: &F,
    owned_root: &Path,
) -> Result<Option<(String, OwnedActiveMetadata)>, K8sError> {
    let Some(version) = read_symlink_version(&owned_root.join("latest"))? else {
        return Ok(None);
    };
    let meta_bytes = fs.read_bytes(
        owned_root
            .join("versions")
            .join(&version)
            .join("active.json"),
    )?;
    let meta: OwnedActiveMetadata = decode(&meta_bytes)?;
    if meta.version != version {
        return Err(invalid(
            "owned active.json disagrees with latest symlink target",
        ));
    }
    Ok(Some((version, meta)))
}

fn read_symlink_version(link: &Path) -> Result<Option<String>, K8sError> {
    let target = match fs::read_link(link) {
        Ok(target) => target,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(K8sError::Io(err.to_string())),
    };
    let comps: Vec<Component<'_>> = target.components().collect();
    if comps.len() != 2 || comps[0] != Component::Normal("versions".as_ref()) {
        return Err(invalid("unexpected owned release symlink target"));
    }
    let Component::Normal(ver_os) = comps[1] else {
        return Err(invalid("unexpected owned release symlink component"));
    };
    let ver = ver_os
        .to_str()
        .ok_or_else(|| invalid("non-UTF-8 owned version symlink"))?;
    validate_version(ver)?;
    Ok(Some(ver.to_string()))
}

fn ensure_active_metadata_link(owned_root: &Path) -> Result<(), K8sError> {
    let link = owned_root.join("active.json");
    let expected = Path::new("latest/active.json");
    match fs::read_link(&link) {
        Ok(existing) if existing == expected => Ok(()),
        Ok(_) => Err(invalid("unexpected owned active.json symlink")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            io(symlink(expected, &link))?;
            sync_dir(owned_root)
        }
        Err(err) => Err(K8sError::Io(err.to_string())),
    }
}

fn atomic_symlink(
    owned_root: &Path,
    temp_name: &str,
    link_name: &str,
    target: &Path,
) -> Result<(), K8sError> {
    let tmp = owned_root.join(temp_name);
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(K8sError::Io(err.to_string())),
    }
    io(symlink(target, &tmp))?;
    io(fs::rename(&tmp, owned_root.join(link_name)))?;
    sync_dir(owned_root)
}

fn remove_dir_if_exists(path: &Path) -> Result<(), K8sError> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(K8sError::Io(err.to_string())),
    }
}

fn ensure_owned_dir_ownership_and_mode(
    path: &Path,
    uid: Option<u32>,
    gid: u32,
) -> Result<(), K8sError> {
    let meta = io(fs::symlink_metadata(path))?;
    if !meta.file_type().is_dir() {
        return Err(invalid(
            "expected directory when setting owned directory mode",
        ));
    }
    // Align ownership before applying 0o2775 so EPERM fails closed
    // without mutating permissions and Linux preserves S_ISGID on the target GID.
    io(chown(path, uid, Some(gid)))?;
    let current_mode = io(fs::symlink_metadata(path))?.permissions().mode() & 0o7777;
    if current_mode != OWNED_DIR_MODE {
        io(fs::set_permissions(
            path,
            fs::Permissions::from_mode(OWNED_DIR_MODE),
        ))?;
    }
    Ok(())
}

fn ensure_owned_dir_mode(path: &Path, gid: u32) -> Result<(), K8sError> {
    ensure_owned_dir_ownership_and_mode(path, None, gid)
}

fn ensure_owned_tree_ownership_and_modes(
    dir: &Path,
    uid: Option<u32>,
    gid: u32,
) -> Result<(), K8sError> {
    ensure_owned_dir_ownership_and_mode(dir, uid, gid)?;
    for entry in io(fs::read_dir(dir))? {
        let entry = io(entry)?;
        let path = entry.path();
        let kind = io(entry.file_type())?;
        if kind.is_dir() {
            ensure_owned_tree_ownership_and_modes(&path, uid, gid)?;
        } else if kind.is_file() {
            io(chown(&path, uid, Some(gid)))?;
        }
    }
    Ok(())
}

fn create_owned_dir_all(base: &Path, target: &Path, gid: u32) -> Result<(), K8sError> {
    io(fs::create_dir_all(target))?;
    let rel = target
        .strip_prefix(base)
        .map_err(|_| invalid("owned directory path escaped owned root"))?;
    let mut current = base.to_path_buf();
    ensure_owned_dir_mode(&current, gid)?;
    for comp in rel.components() {
        current.push(comp);
        ensure_owned_dir_mode(&current, gid)?;
    }
    Ok(())
}

fn ensure_owned_dir_tree_modes(dir: &Path, gid: u32) -> Result<(), K8sError> {
    ensure_owned_dir_mode(dir, gid)?;
    for entry in io(fs::read_dir(dir))? {
        let entry = io(entry)?;
        if io(entry.file_type())?.is_dir() {
            ensure_owned_dir_tree_modes(&entry.path(), gid)?;
        }
    }
    Ok(())
}

fn repair_owned_dir_tree(owned_root: &Path, gid: u32) -> Result<(), K8sError> {
    ensure_owned_dir_mode(owned_root, gid)?;
    for name in ["versions", "staged", ".restart-requested"] {
        let subdir = owned_root.join(name);
        match fs::symlink_metadata(&subdir) {
            Ok(meta) if meta.file_type().is_dir() => {
                ensure_owned_dir_tree_modes(&subdir, gid)?;
                sync_dir(&subdir)?;
            }
            Ok(_) => {
                return Err(invalid(
                    "expected directory when repairing owned release tree",
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(K8sError::Io(err.to_string())),
        }
    }
    Ok(())
}

fn validate_version(version: &str) -> Result<(), K8sError> {
    let Some((seq, short_commit)) = version.split_once('-') else {
        return Err(invalid("invalid release version format"));
    };
    if seq.len() < 6
        || seq.len() > 20
        || !seq.bytes().all(|b| b.is_ascii_digit())
        || !is_hex(short_commit, 8)
    {
        return Err(invalid("invalid release version format"));
    }
    Ok(())
}

fn validate_relative_dir_path(path: &str) -> Result<(), K8sError> {
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', '\0'])
        || path
            .split('/')
            .any(|seg| seg.is_empty() || matches!(seg, "." | ".."))
    {
        return Err(invalid("invalid release directory path"));
    }
    Ok(())
}

fn collect_release_directories(
    root: &Path,
    dir: &Path,
    out: &mut Vec<String>,
) -> Result<(), K8sError> {
    for entry in io(fs::read_dir(dir))? {
        let entry = io(entry)?;
        if !io(entry.file_type())?.is_dir() {
            continue;
        }
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .map_err(|_| invalid("release directory escaped release root"))?;
        let relative = relative
            .to_str()
            .ok_or_else(|| invalid("non-UTF-8 release directory path"))?;
        validate_relative_dir_path(relative)?;
        out.push(relative.to_string());
        collect_release_directories(root, &path, out)?;
    }
    Ok(())
}

fn validate_relative_path(path: &str) -> Result<(), K8sError> {
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', '\0'])
        || path
            .split('/')
            .any(|seg| seg.is_empty() || matches!(seg, "." | ".."))
    {
        return Err(invalid("invalid release artifact path"));
    }
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["abi", "abi.json"] | ["bin", _] | ["lib", _] | ["web", "portal" | "studio", _, ..] => {
            Ok(())
        }
        _ => Err(invalid("artifact path outside declared release inventory")),
    }
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_dns_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn decode_base64(input: &str) -> Result<Vec<u8>, K8sError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err(invalid("invalid base64 length in artifact chunk"));
    }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some(u32::from(b - b'A')),
            b'a'..=b'z' => Some(u32::from(b - b'a' + 26)),
            b'0'..=b'9' => Some(u32::from(b - b'0' + 52)),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let is_last = (idx + 1) * 4 == bytes.len();
        let a = val(chunk[0]).ok_or_else(|| invalid("bad base64"))?;
        let b = val(chunk[1]).ok_or_else(|| invalid("bad base64"))?;
        match (chunk[2], chunk[3]) {
            (b'=', b'=') if is_last => {
                if (b & 0x0f) != 0 {
                    return Err(invalid("non-canonical base64 padding"));
                }
                out.push(((a << 2) | (b >> 4)) as u8);
            }
            (c_byte, b'=') if is_last => {
                let c = val(c_byte).ok_or_else(|| invalid("bad base64"))?;
                if (c & 0x03) != 0 {
                    return Err(invalid("non-canonical base64 padding"));
                }
                out.push(((a << 2) | (b >> 4)) as u8);
                out.push((((b & 0x0f) << 4) | (c >> 2)) as u8);
            }
            (c_byte, d_byte) => {
                let c = val(c_byte).ok_or_else(|| invalid("bad base64"))?;
                let d = val(d_byte).ok_or_else(|| invalid("bad base64"))?;
                out.push(((a << 2) | (b >> 4)) as u8);
                out.push((((b & 0x0f) << 4) | (c >> 2)) as u8);
                out.push((((c & 0x03) << 6) | d) as u8);
            }
        }
    }
    Ok(out)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, K8sError> {
    serde_json::from_slice(bytes).map_err(|e| K8sError::Parse(e.to_string()))
}

fn json(value: &impl Serialize) -> Result<Vec<u8>, K8sError> {
    serde_json::to_vec_pretty(value).map_err(|e| K8sError::Parse(e.to_string()))
}

fn sync_tree(path: &Path) -> Result<(), K8sError> {
    for entry in io(fs::read_dir(path))? {
        let entry = io(entry)?;
        let kind = io(entry.file_type())?;
        if kind.is_dir() {
            sync_tree(&entry.path())?;
        } else if kind.is_file() {
            io(io(File::open(entry.path()))?.sync_all())?;
        }
    }
    sync_dir(path)
}

fn sync_dir(path: &Path) -> Result<(), K8sError> {
    io(io(File::open(path))?.sync_all())
}

fn io<T>(result: std::io::Result<T>) -> Result<T, K8sError> {
    result.map_err(|e| K8sError::Io(e.to_string()))
}

#[cfg(test)]
#[path = "stager_tests.rs"]
mod tests;
