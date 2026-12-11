//! Resolve the global pointer once and stage on the same filesystem as local activation.
use super::manifest::{digest, token, Manifest};
use crate::{
    error::K8sError,
    mcp_release::{invalid, small_file},
};
use forge_clients::{
    fs::{FsOps, FsRequest, FsResponse},
    process::ProcessOps,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const MANIFEST: &str = "manifest.json";
const LIMIT: usize = 128 * 1024;
/// Local immutable root selected for this process and an optional refresh warning.
#[derive(Debug)]
pub struct SelectedBundle {
    pub root: PathBuf,
    pub version: String,
    pub degraded: bool,
}
/// One configured agent. Both ports are obtained from the frozen host registry.
pub struct AgentBundle {
    fs: Arc<dyn FsOps>,
    process: Arc<dyn ProcessOps>,
    global: PathBuf,
    local: PathBuf,
    agent: String,
}
impl AgentBundle {
    pub fn new(
        fs: Arc<dyn FsOps>,
        process: Arc<dyn ProcessOps>,
        global: PathBuf,
        local: PathBuf,
        agent: &str,
    ) -> Result<Self, K8sError> {
        if !matches!(agent, "grok" | "codex" | "agy" | "muse")
            || !global.is_absolute()
            || !local.is_absolute()
            || global.starts_with(&local)
            || local.starts_with(&global)
        {
            return Err(invalid("invalid agent or bundle roots"));
        }
        Ok(Self {
            fs,
            process,
            global,
            local,
            agent: agent.to_owned(),
        })
    }
    fn link(&self, path: PathBuf) -> Result<PathBuf, K8sError> {
        match self.fs.execute(FsRequest::ReadLink(path))? {
            FsResponse::Path(p) => Ok(p),
            _ => Err(invalid("expected a symlink")),
        }
    }
    fn plain(&self, path: &Path) -> Result<(), K8sError> {
        if self.fs.execute(FsRequest::IsSymlink(path.into()))? != FsResponse::Bool(false) {
            return Err(invalid("symlink in proxy bundle"));
        }
        Ok(())
    }
    fn temp(&self) -> Result<PathBuf, K8sError> {
        match self.fs.execute(FsRequest::CreateTempDir {
            parent: Some(self.local.clone()),
            prefix: ".staging-".into(),
        })? {
            FsResponse::Path(path) => Ok(path),
            _ => Err(invalid("expected local staging directory")),
        }
    }
    fn read_manifest(&self, root: &Path) -> Result<Vec<u8>, K8sError> {
        self.plain(root)?;
        let path = root.join(MANIFEST);
        self.plain(&path)?;
        small_file(self.fs.as_ref(), &path, LIMIT)
    }
    fn verify_file(&self, path: &Path, expected: &str) -> Result<(), K8sError> {
        let path_str = path
            .to_str()
            .ok_or_else(|| invalid("invalid bundle path"))?;
        #[cfg(target_os = "macos")]
        let output = self
            .process
            .call("/usr/bin/shasum")
            .args(["-a", "256", "--", path_str])
            .bounded_timeout(Duration::from_secs(180))
            .execute()?;
        #[cfg(not(target_os = "macos"))]
        let output = self
            .process
            .call("/usr/bin/sha256sum")
            .arg("--")
            .arg(path_str)
            .bounded_timeout(Duration::from_secs(180))
            .execute()?;
        if !output.status.success()
            || output.timed_out
            || !output.cleanup_confirmed
            || output.stdout_truncated
            || output.stderr_truncated
            || output.stdout.split(|b| *b == b' ').next() != Some(expected.as_bytes())
        {
            return Err(invalid("proxy bundle digest mismatch"));
        }
        Ok(())
    }

    /// A checkout Job uses the agent's selected binary. Compare the local manifest to
    /// the immutable global version and verify the copied bytes in a private pod volume.
    /// No process from the checkout volume runs before this verification completes.
    pub fn stage_writer(&self, destination: &Path) -> Result<String, K8sError> {
        if !destination.is_absolute()
            || [&self.local, &self.global]
                .iter()
                .any(|root| destination.starts_with(root) || root.starts_with(destination))
        {
            return Err(invalid("writer requires a private executable volume"));
        }
        self.plain(destination)?;
        let pointer = self.link(self.local.join("active"))?;
        let name = pointer
            .to_str()
            .filter(|name| digest(name))
            .ok_or_else(|| invalid("invalid selected agent manifest identity"))?;
        let source = self.local.join(name);
        let bytes = self.read_manifest(&source)?;
        if format!("{:x}", Sha256::digest(&bytes)) != name {
            return Err(invalid("selected manifest digest changed"));
        }
        let manifest = Manifest::parse(&bytes, &self.agent)?;
        let global_version = self.global.join(&manifest.version);
        self.plain(&global_version)?;
        if self.read_manifest(&global_version.join(&self.agent))? != bytes {
            return Err(invalid(
                "selected writer manifest differs from protected release",
            ));
        }
        let path = "bin/forge-workspace-job";
        let entry = manifest
            .files
            .iter()
            .find(|e| e.path == path)
            .ok_or_else(|| invalid("missing selected writer"))?;
        self.plain(&source.join("bin"))?;
        self.plain(&source.join(path))?;
        let staging = destination.join("writer.pending");
        let executable = destination.join("forge-workspace-job");
        for candidate in [&staging, &executable] {
            self.plain(candidate)?;
        }
        self.fs.execute(FsRequest::CopyFile {
            from: source.join(path),
            to: staging.clone(),
        })?;
        self.verify_file(&staging, &entry.sha256)?;
        if self.fs.execute(FsRequest::FindExecutable(
            staging.to_string_lossy().into_owned(),
        ))? != FsResponse::OptPath(Some(staging.clone()))
        {
            return Err(invalid("verified writer is not executable"));
        }
        self.fs.execute(FsRequest::Rename {
            from: staging,
            to: executable,
        })?;
        Ok(manifest.version)
    }
    fn check(&self, root: &Path, manifest: &Manifest) -> Result<(), K8sError> {
        let mut expected = BTreeSet::from([PathBuf::from(MANIFEST)]);
        for entry in &manifest.files {
            let relative = Path::new(&entry.path);
            for sub in relative.ancestors().filter(|p| !p.as_os_str().is_empty()) {
                expected.insert(sub.to_path_buf());
                self.plain(&root.join(sub))?;
            }
            let path = root.join(relative);
            if !self.fs.is_file(path.clone())? {
                return Err(invalid("missing bundle file"));
            }
            self.verify_file(&path, &entry.sha256)?;
        }
        // Reject extra files too: vendor programs may discover adjacent plugins or helpers.
        let mut pending = vec![PathBuf::new()];
        while let Some(dir) = pending.pop() {
            for item in self.fs.list_dir(root.join(&dir))? {
                let item = dir.join(item);
                if !expected.contains(&item) {
                    return Err(invalid("unexpected file in local bundle"));
                }
                if self.fs.is_dir(root.join(&item))? {
                    pending.push(item);
                }
            }
        }
        let companion = (self.agent == "codex").then(|| {
            super::manifest::CODEX_COMPANION
                .strip_prefix("bin/")
                .expect("codex companion lives in bin/")
        });
        for exe in [
            "forge-agent-proxy",
            "forge-workspace-job",
            self.agent.as_str(),
        ]
        .into_iter()
        .chain(companion)
        {
            let path = root.join("bin").join(exe);
            if self.fs.execute(FsRequest::FindExecutable(
                path.to_string_lossy().into_owned(),
            ))? != FsResponse::OptPath(Some(path))
            {
                return Err(invalid("proxy bundle binary is not executable"));
            }
        }
        Ok(())
    }
    fn fallback(&self) -> Result<SelectedBundle, K8sError> {
        let pointer = self.link(self.local.join("active"))?;
        let name = pointer
            .to_str()
            .filter(|name| digest(name))
            .ok_or_else(|| invalid("invalid local proxy reference"))?;
        let root = self.local.join(name);
        let bytes = self.read_manifest(&root)?;
        if format!("{:x}", Sha256::digest(&bytes)) != name {
            return Err(invalid("local manifest identity changed"));
        }
        let manifest = Manifest::parse(&bytes, &self.agent)?;
        self.check(&root, &manifest)?;
        Ok(SelectedBundle {
            root,
            version: manifest.version,
            degraded: true,
        })
    }
    /// Select at boot or an admitted refresh boundary. Existing processes retain their immutable directory.
    pub fn refresh(&self) -> Result<SelectedBundle, K8sError> {
        self.plain(&self.local)?;
        self.fs
            .execute(FsRequest::CreateDirAll(self.local.clone()))?;
        let target = match self.link(self.global.join("latest")) {
            Ok(path) => path,
            Err(_) => return self.fallback(),
        };
        let version = target
            .to_str()
            .filter(|v| token(v))
            .ok_or_else(|| invalid("latest must name one immutable version directory"))?;
        let version_root = self.global.join(version);
        self.plain(&version_root)?;
        let source = version_root.join(&self.agent);
        self.plain(&source)?;
        if !self.fs.is_dir(source.clone())? {
            return self.fallback();
        }
        // A present version with an incomplete manifest or corrupt bytes is a failed publication.
        let bytes = self.read_manifest(&source)?;
        let manifest = Manifest::parse(&bytes, &self.agent)?;
        if manifest.version != version {
            return Err(invalid("proxy manifest version differs from latest"));
        }
        let name = format!("{:x}", Sha256::digest(&bytes));
        let root = self.local.join(&name);
        self.plain(&root)?;
        let scratch = self.temp()?;
        let result = (|| {
            if self.fs.exists(root.clone())? {
                if self.read_manifest(&root)? != bytes {
                    return Err(invalid("local version manifest changed"));
                }
                self.check(&root, &manifest)?;
            } else {
                let staged = scratch.join("bundle");
                self.fs.write_bytes(staged.join(MANIFEST), bytes)?;
                for entry in &manifest.files {
                    let from = source.join(&entry.path);
                    for path in Path::new(&entry.path).ancestors() {
                        self.plain(&source.join(path))?;
                    }
                    if !self.fs.is_file(from.clone())? {
                        return Err(invalid("global bundle entry is missing"));
                    }
                    self.fs.execute(FsRequest::CopyFile {
                        from,
                        to: staged.join(&entry.path),
                    })?;
                }
                self.check(&staged, &manifest)?;
                self.fs.execute(FsRequest::Rename {
                    from: staged,
                    to: root.clone(),
                })?;
            }
            let next = scratch.join("next");
            self.fs.execute(FsRequest::SymlinkDir {
                target: PathBuf::from(name),
                link: next.clone(),
            })?;
            self.fs.execute(FsRequest::Rename {
                from: next,
                to: self.local.join("active"),
            })?;
            Ok(SelectedBundle {
                root,
                version: manifest.version,
                degraded: false,
            })
        })();
        let cleanup = self.fs.execute(FsRequest::RemoveDirAll(scratch));
        let selected = result?;
        cleanup?;
        Ok(selected)
    }
}
