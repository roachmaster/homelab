use crate::publication::publication_config::PublicationConfig;
use crate::worker::review_ports::{ReviewError, ReviewSnapshot, SnapshotFileData, SnapshotPort};
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::*;

/// are a Vec of alias/path pairs).
pub fn project_path(config: &PublicationConfig, alias: &str) -> Option<PathBuf> {
    config
        .worker
        .projects
        .iter()
        .find(|(name, _)| name == alias)
        .map(|(_, path)| path.clone())
}

pub(super) fn git_env() -> Vec<(String, String)> {
    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());
    vec![
        pair("PATH", "/usr/bin:/bin"),
        pair("LANG", "C.UTF-8"),
        pair("GIT_CONFIG_NOSYSTEM", "1"),
        pair("GIT_CONFIG_GLOBAL", "/dev/null"),
        pair("GIT_TERMINAL_PROMPT", "0"),
    ]
}

/// One inspected workspace: the worker lease whose digest()
/// recomputes the workspace digest on every call.
pub struct InspectedWorkspace {
    pub lease: crate::worker::workspace::WorkspaceLease,
}

/// The workspace manager surface the snapshot provider needs
/// (work_executor's WorkspaceProvider.inspect): the host
/// adapts the worker crate's provider. Busy surfaces as
/// ReviewError::Busy, exactly as Python's WorkspaceBusyError.
pub trait SnapshotWorkspacesPort: Send {
    fn inspect(&mut self, job: &Value) -> Result<InspectedWorkspace, ReviewError>;
}

/// WorkspaceSnapshotProvider: the F7 SnapshotPort impl.
pub struct WorkspaceSnapshotProvider {
    pub(super) workspaces: Box<dyn SnapshotWorkspacesPort>,
    pub(super) execute: Box<dyn CommandExecutor>,
}

impl WorkspaceSnapshotProvider {
    pub fn new(
        workspaces: Box<dyn SnapshotWorkspacesPort>,
        execute: Box<dyn CommandExecutor>,
    ) -> WorkspaceSnapshotProvider {
        WorkspaceSnapshotProvider {
            workspaces,
            execute,
        }
    }

    pub(super) fn create_inner(
        &mut self,
        workspace_path: &Path,
        expected_digest: &str,
        snapshot_files: &mut Vec<SnapshotFileData>,
    ) -> PublicationResult<()> {
        let argv: Vec<String> = [
            "/usr/bin/git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-C",
            &workspace_path.to_string_lossy(),
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ]
        .iter()
        .map(|part| part.to_string())
        .collect();
        let raw = self.execute.execute(&argv, &git_env(), None, None, 60.0)?;
        let mut names: Vec<&[u8]> = raw
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .collect();
        names.sort_unstable();
        names.dedup();
        if names.len() > MAX_FILES {
            return Err(PublicationError::new("artifact_resource_limit"));
        }
        let mut total = 0usize;
        for encoded in names {
            let name = match std::str::from_utf8(encoded) {
                Ok(name) => name.to_string(),
                Err(_) => return Err(PublicationError::new("unsafe_artifact_path")),
            };
            let relative = safe_relative(&name)?;
            let source = relative
                .components()
                .fold(workspace_path.to_path_buf(), |path, part| path.join(part));
            // No parent of the file may be a symlink.
            let components: Vec<_> = relative.components().collect();
            let mut parent = PathBuf::new();
            for component in &components[..components.len().saturating_sub(1)] {
                parent.push(component);
                let is_link = workspace_path
                    .join(&parent)
                    .symlink_metadata()
                    .map(|meta| meta.file_type().is_symlink())
                    .unwrap_or(false);
                if is_link {
                    return Err(PublicationError::new("unsafe_artifact_path"));
                }
            }
            let metadata = match source.symlink_metadata() {
                Ok(metadata) => metadata,
                Err(_) => continue, // A tracked deletion is represented by absence.
            };
            let (data, kind) = if metadata.file_type().is_symlink() {
                let target = std::fs::read_link(&source)
                    .map_err(|_| PublicationError::new("unsafe_artifact_path"))?;
                let target_text = target.to_string_lossy().into_owned();
                safe_link(&name, &target_text)?;
                (target_text.into_bytes(), "link")
            } else if metadata.is_file() {
                (
                    read_no_follow(&source, MAX_WORKSPACE_BYTES - total + 1)?,
                    "file",
                )
            } else {
                return Err(PublicationError::new("unsafe_artifact_type"));
            };
            total += data.len();
            if total > MAX_WORKSPACE_BYTES {
                return Err(PublicationError::new("artifact_resource_limit"));
            }
            artifact_guard(&name, &data)?;
            use std::os::unix::fs::PermissionsExt;
            snapshot_files.push(SnapshotFileData {
                path: name,
                kind: kind.to_string(),
                data,
                executable: metadata.permissions().mode() & 0o111 != 0,
            });
        }
        let _ = expected_digest;
        Ok(())
    }
}

impl SnapshotPort for WorkspaceSnapshotProvider {
    fn create(&mut self, job: &Value) -> Result<ReviewSnapshot, ReviewError> {
        let workspace = self.workspaces.inspect(job)?;
        let expected_digest = text_of(job, "workspace_digest").to_string();
        let mut git = crate::worker::ports_runtime::CommandGitRunner::default();
        let digest = workspace
            .lease
            .digest(&mut git)
            .map_err(|error| ReviewError::other(error.to_string()))?;
        if digest != expected_digest {
            return Err(ReviewError::from(PublicationError::new(
                "workspace_changed",
            )));
        }
        let mut files = Vec::new();
        self.create_inner(&workspace.lease.path.clone(), &expected_digest, &mut files)
            .map_err(ReviewError::from)?;
        let digest = workspace
            .lease
            .digest(&mut git)
            .map_err(|error| ReviewError::other(error.to_string()))?;
        if digest != expected_digest {
            return Err(ReviewError::from(PublicationError::new(
                "workspace_changed",
            )));
        }
        Ok(ReviewSnapshot {
            files,
            workspace_digest: expected_digest,
        })
    }
}

/// Read a regular file without following symlinks, bounded.
pub(super) fn read_no_follow(path: &Path, limit: usize) -> PublicationResult<Vec<u8>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(crate::publication::durable_files::O_NOFOLLOW);
    }
    let mut file = options
        .open(path)
        .map_err(|_| PublicationError::new("unsafe_artifact_path"))?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)
        .map_err(|_| PublicationError::new("unsafe_artifact_path"))?;
    if data.len() > limit {
        data.truncate(limit);
    }
    Ok(data)
}

/// An internal provider failure: either a PublicationError
/// (the Python exception the callers branch on) or a raw
/// failure Python would propagate uncaught (KeyError /
/// ValueError / OSError from the file helpers), which the
/// port boundary maps to ReviewError::Other.
#[derive(Debug)]
pub enum ProviderError {
    Publication(PublicationError),
    SourceArtifacts(Box<crate::publication::trusted_delivery::SourceArtifactRejected>),
    Other(String),
}

impl From<PublicationError> for ProviderError {
    fn from(error: PublicationError) -> ProviderError {
        ProviderError::Publication(error)
    }
}

impl From<ProviderError> for ReviewError {
    fn from(error: ProviderError) -> ReviewError {
        match error {
            ProviderError::Publication(error) => ReviewError::from(error),
            ProviderError::Other(message) => ReviewError::other(message),
            ProviderError::SourceArtifacts(error) => ReviewError::other(error.code),
        }
    }
}

pub type ProviderResult<T> = Result<T, ProviderError>;

/// One branch sync record (the keyword arguments of
/// AgentBranchProvider.record_sync).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BranchSyncRecord {
    pub project_alias: String,
    pub agent_profile: String,
    pub branch_name: Option<String>,
    pub sync_status: Option<String>,
    pub fetched_main_sha: Option<String>,
    pub fetched_main_at: Option<String>,
    pub conflict_paths: Option<Vec<String>>,
    pub last_task_id: Option<String>,
    pub last_correlation_id: Option<String>,
}

/// The persistent-branch provider surface the git provider
/// uses (work_agent_branch.AgentBranchProvider).
pub trait PublicationBranchPort: Send {
    fn record_sync(&mut self, record: &BranchSyncRecord) -> ProviderResult<()>;
    fn verify_owner(&mut self, reservation: &Value) -> ProviderResult<()>;
}

/// The pull-request listing surface push() consults.
pub trait PublicationPullRequestsPort: Send {
    fn list_open(&mut self, job: &Value) -> ProviderResult<Vec<Value>>;
}

impl PublicationPullRequestsPort for GitHubPullRequestClient {
    fn list_open(&mut self, job: &Value) -> ProviderResult<Vec<Value>> {
        Ok(GitHubPullRequestClient::list_open(self, job)?)
    }
}
