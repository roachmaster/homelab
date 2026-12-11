//! Publication of an immutable bundle spanning the binary and web release claims.

use super::{sha256_bytes, GlobalReleasePublisher, ReleaseManifest};
use crate::error::K8sError;
use crate::mcp_release::invalid;
use forge_clients::fs::FsOps;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

pub const PUBLISH_DESTINATION: &str = "release.bundle.publish@1";
pub const RELEASE_STREAM: &str = "FORGE_RELEASES";
pub const RELEASE_SUBJECT: &str = "forge.releases.ready";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbiManifest {
    pub schema_version: u32,
    pub version: String,
    pub promotion_seq: u64,
    pub commit: String,
    pub rustc_version: String,
    pub target_triple: String,
    pub abi_epoch: u32,
    pub min_compatible_abi_epoch: u32,
    pub contracts: WireContracts,
    pub shared_libraries: BTreeMap<String, SharedLibrary>,
    pub coupled_roles: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireContracts {
    pub forge_envelope_version: u32,
    pub forge_dispatch_contract_version: u32,
    pub portal_wasm_protocol_version: u32,
    pub portal_wasm_abi_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLibrary {
    pub soname: String,
    pub exported_symbols_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleIdentity {
    pub version: String,
    pub promotion_seq: u64,
    pub commit: String,
    pub abi_epoch: u32,
    pub manifest_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseBundlePublished {
    pub event_id: String,
    #[serde(flatten)]
    pub identity: BundleIdentity,
    pub roles: BTreeMap<String, Vec<String>>,
}

/// Admit one logical release event, keyed by event_id across retries.
pub trait ReleaseAnnouncement {
    fn announce(&self, event: &ReleaseBundlePublished, manifest: &[u8]) -> Result<(), K8sError>;
}

/// Files selected by the release build, indexed by their logical bundle paths.
#[derive(Serialize, Deserialize)]
pub struct PvcBundle {
    pub abi: AbiManifest,
    pub files: BTreeMap<String, PathBuf>,
    pub roles: BTreeMap<String, Vec<String>>,
}

impl PvcBundle {
    fn validate(&self) -> Result<(), K8sError> {
        let abi = &self.abi;
        if abi.schema_version != 1
            || abi.promotion_seq == 0
            || !hex(&abi.commit, 40)
            || abi.version != format!("{:06}-{}", abi.promotion_seq, &abi.commit[..8])
            || abi.min_compatible_abi_epoch == 0
            || abi.min_compatible_abi_epoch > abi.abi_epoch
            || !hex(&abi.contracts.portal_wasm_abi_sha256, 64)
            || abi.contracts.forge_envelope_version == 0
            || abi.contracts.forge_dispatch_contract_version == 0
            || abi.contracts.portal_wasm_protocol_version == 0
            || abi.rustc_version.is_empty()
            || abi.target_triple.is_empty()
        {
            return Err(invalid("invalid release ABI identity or contracts"));
        }
        let mut libraries = BTreeSet::new();
        for path in self.files.keys() {
            if path
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
                || path.contains(['\\', '\0'])
            {
                return Err(invalid("invalid release artifact path"));
            }
            let parts = path.split('/').collect::<Vec<_>>();
            match parts.as_slice() {
                ["bin", _] => {}
                ["lib", name] => {
                    libraries.insert(*name);
                }
                ["web", "portal" | "studio", _, ..] => {}
                _ => return Err(invalid("artifact outside release inventory")),
            }
        }
        if !self.files.keys().any(|path| path.starts_with("bin/"))
            || libraries != abi.shared_libraries.keys().map(String::as_str).collect()
            || abi.shared_libraries.values().any(|library| {
                library.soname.is_empty() || !hex(&library.exported_symbols_sha256, 64)
            })
            || ![
                "web/portal/manifest.json",
                "web/portal/app.wasm",
                "web/portal/main.js",
                "web/portal/worker.js",
                "web/portal/style.css",
                "web/studio/manifest.json",
                "web/studio/studio.wasm",
                "web/studio/scout-playtest.wasm",
            ]
            .iter()
            .all(|path| self.files.contains_key(*path))
            || self.roles.is_empty()
            || self.roles.values().any(|paths| {
                paths.is_empty() || paths.iter().any(|path| !self.files.contains_key(path))
            })
        {
            return Err(invalid(
                "incomplete release inventory or ABI library descriptors",
            ));
        }
        Ok(())
    }
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl<F: FsOps> GlobalReleasePublisher<F> {
    /// Publish the full release under a claim-local writer lock. Both claims
    /// must be mounted at the same paths for all readers.
    pub fn publish_pvc_bundle(
        &self,
        web_root: &Path,
        bundle: &PvcBundle,
        announcements: &impl ReleaseAnnouncement,
    ) -> Result<ReleaseBundlePublished, K8sError> {
        bundle.validate()?;
        let root = io(self.global_root.canonicalize())?;
        let web_root = io(web_root.canonicalize())?;
        if root == web_root || root.starts_with(&web_root) || web_root.starts_with(&root) {
            return Err(invalid("release claims must have disjoint mount roots"));
        }
        let lock = io(File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(".publisher.lock")))?;
        io(lock.lock())?;

        let version = &bundle.abi.version;
        let version_dir = root.join("releases").join(version);
        let web_version = web_root.join("releases").join(version);
        let staging = root.join(".staging").join(version);
        let web_staging = web_root.join(".staging").join(version);
        let mut manifest = ReleaseManifest {
            version: version.clone(),
            promotion_seq: bundle.abi.promotion_seq,
            commit: bundle.abi.commit.clone(),
            artifacts: BTreeMap::new(),
            roles: bundle.roles.clone(),
        };
        for paths in manifest.roles.values_mut() {
            paths.push("abi/abi.json".into());
            paths.sort();
            paths.dedup();
        }
        for (rel, source) in &bundle.files {
            let metadata = io(fs::symlink_metadata(source))?;
            if !metadata.is_file()
                || metadata.len() == 0
                || (rel.starts_with("bin/") && metadata.permissions().mode() & 0o111 == 0)
            {
                return Err(invalid(
                    "release requires nonempty regular artifacts and executable bin files",
                ));
            }
            manifest.artifacts.insert(
                rel.clone(),
                sha256_bytes(&self.fs.read_bytes(source.clone())?),
            );
        }
        let abi = json(&bundle.abi)?;
        manifest
            .artifacts
            .insert("abi/abi.json".into(), sha256_bytes(&abi));
        let manifest_bytes = json(&manifest)?;
        let identity = BundleIdentity {
            version: version.clone(),
            promotion_seq: manifest.promotion_seq,
            commit: manifest.commit.clone(),
            abi_epoch: bundle.abi.abi_epoch,
            manifest_sha256: sha256_bytes(&manifest_bytes),
        };
        let metadata = json(&identity)?;
        let target = Path::new("releases").join(version);
        let latest = root.join("latest");
        let prior = if let Some(current) = current_target(&latest)? {
            if current.components().count() != 2
                || !current.starts_with("releases")
                || !matches!(
                    current.components().nth(1),
                    Some(std::path::Component::Normal(_))
                )
            {
                return Err(invalid("unexpected release selector target"));
            }
            let selected = self
                .fs
                .read_bytes(root.join(&current).join("latest.json"))?;
            let selected: BundleIdentity = decode(&selected)?;
            if Path::new("releases").join(&selected.version) != current {
                return Err(invalid(
                    "release selector metadata disagrees with its target",
                ));
            }
            if selected.promotion_seq > identity.promotion_seq
                || (selected.promotion_seq == identity.promotion_seq && selected != identity)
            {
                return Err(invalid(
                    "release promotion would supersede a newer or conflicting release",
                ));
            }
            (current != target).then_some((current, selected))
        } else {
            None
        };

        let write_web = prepare(&web_staging, &web_version, &["web"])?;
        let write_native = prepare(&staging, &version_dir, &["bin", "lib", "abi"])?;
        for (rel, source) in &bundle.files {
            let is_web = rel.starts_with("web/");
            if (is_web && write_web) || (!is_web && write_native) {
                let destination = if is_web { &web_staging } else { &staging }.join(rel);
                io(fs::create_dir_all(destination.parent().unwrap()))?;
                io(fs::copy(source, destination))?;
            }
        }
        if write_web {
            publish_directory(&web_staging, &web_version)?;
        }
        if write_native {
            self.fs.write_bytes(staging.join("abi/abi.json"), abi)?;
            self.fs
                .write_bytes(staging.join("manifest.json"), manifest_bytes.clone())?;
            self.fs
                .write_bytes(staging.join("latest.json"), metadata.clone())?;
            io(symlink(web_version.join("web"), staging.join("web")))?;
            publish_directory(&staging, &version_dir)?;
        }
        for (path, expected) in &manifest.artifacts {
            self.verify_file(&version_dir.join(path), expected)?;
        }
        self.verify_file(
            &version_dir.join("manifest.json"),
            &identity.manifest_sha256,
        )?;
        self.verify_file(&version_dir.join("latest.json"), &sha256_bytes(&metadata))?;

        // A later publication may resume the preceding announcement after a
        // lost response. Send it while that release is still the selection.
        if let Some((current, selected)) = prior {
            let manifest = self
                .fs
                .read_bytes(root.join(current).join("manifest.json"))?;
            if sha256_bytes(&manifest) != selected.manifest_sha256 {
                return Err(invalid(
                    "current manifest changed before announcement replay",
                ));
            }
            let manifest_data: ReleaseManifest = decode(&manifest)?;
            announce_once(
                &root,
                selected,
                manifest_data.roles,
                &manifest,
                announcements,
            )?;
        }

        // Metadata is reached through the same selector as artifacts. One rename
        // commits both views, including the web tree via the immutable version link.
        let metadata_link = root.join("latest.json");
        let metadata_target = Path::new("latest/latest.json");
        match current_target(&metadata_link)? {
            Some(existing) if existing == metadata_target => {}
            Some(_) => return Err(invalid("unexpected release metadata link")),
            None => io(symlink(metadata_target, &metadata_link))?,
        }
        let next = root.join(".latest.next");
        match fs::remove_file(&next) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(K8sError::Io(err.to_string())),
        }
        io(symlink(target, &next))?;
        io(fs::rename(next, latest))?;
        sync_dir(&root)?;

        announce_once(
            &root,
            identity,
            manifest.roles,
            &manifest_bytes,
            announcements,
        )
    }

    fn verify_file(&self, path: &Path, expected: &str) -> Result<(), K8sError> {
        if sha256_bytes(&self.fs.read_bytes(path.to_path_buf())?) != expected {
            return Err(invalid(&format!(
                "read-back SHA-256 mismatch for {}",
                path.display()
            )));
        }
        Ok(())
    }
}

fn announce_once(
    root: &Path,
    identity: BundleIdentity,
    roles: BTreeMap<String, Vec<String>>,
    manifest: &[u8],
    announcements: &impl ReleaseAnnouncement,
) -> Result<ReleaseBundlePublished, K8sError> {
    let event = ReleaseBundlePublished {
        event_id: format!("release-ready-{}", identity.version),
        identity,
        roles,
    };
    let journal = root.join(".announced");
    let receipt = journal.join(&event.identity.version);
    if !io(receipt.try_exists())? {
        announcements.announce(&event, manifest)?;
        io(fs::create_dir_all(&journal))?;
        io(io(File::create(receipt))?.sync_all())?;
        sync_dir(&journal)?;
        sync_dir(root)?;
    }
    Ok(event)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, K8sError> {
    serde_json::from_slice(bytes).map_err(|e| K8sError::Parse(e.to_string()))
}

fn current_target(path: &Path) -> Result<Option<PathBuf>, K8sError> {
    match fs::read_link(path) {
        Ok(target) => Ok(Some(target)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(K8sError::Io(err.to_string())),
    }
}

fn prepare(staging: &Path, release: &Path, dirs: &[&str]) -> Result<bool, K8sError> {
    if io(release.try_exists())? {
        return Ok(false);
    }
    match fs::remove_dir_all(staging) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(K8sError::Io(err.to_string())),
    }
    for dir in dirs {
        io(fs::create_dir_all(staging.join(dir)))?;
    }
    Ok(true)
}

fn publish_directory(staging: &Path, release: &Path) -> Result<(), K8sError> {
    sync_tree(staging)?;
    io(fs::create_dir_all(release.parent().unwrap()))?;
    io(fs::rename(staging, release))?;
    sync_dir(staging.parent().unwrap())?;
    sync_dir(release.parent().unwrap())?;
    sync_dir(release.parent().unwrap().parent().unwrap())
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

fn json(value: &impl Serialize) -> Result<Vec<u8>, K8sError> {
    serde_json::to_vec_pretty(value).map_err(|e| K8sError::Parse(e.to_string()))
}
