use crate::publication::publication_config::PublicationConfig;
use crate::worker::review_ports::ReviewSnapshot;
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::snapshot::*;
use super::*;

pub type RemoteUrlFactory = Box<dyn Fn(&str) -> String + Send>;

pub struct GitRepositoryProvider {
    pub(super) config: PublicationConfig,
    pub(super) execute: Box<dyn CommandExecutor>,
    pub(super) remote_url_factory: RemoteUrlFactory,
    pub(super) branch_provider: Option<Box<dyn PublicationBranchPort>>,
}

impl GitRepositoryProvider {
    pub fn new(
        config: PublicationConfig,
        execute: Box<dyn CommandExecutor>,
        remote_url_factory: Option<RemoteUrlFactory>,
        branch_provider: Option<Box<dyn PublicationBranchPort>>,
    ) -> GitRepositoryProvider {
        let fallback_config = config.clone();
        GitRepositoryProvider {
            config,
            execute,
            remote_url_factory: remote_url_factory.unwrap_or_else(|| {
                Box::new(move |alias: &str| {
                    format!(
                        "https://github.com/{}.git",
                        fallback_config
                            .repositories
                            .get(alias)
                            .cloned()
                            .unwrap_or_default()
                    )
                })
            }),
            branch_provider,
        }
    }

    pub fn remote_url(&self, project_alias: &str) -> String {
        (self.remote_url_factory)(project_alias)
    }

    /// _git: the fixed-flag git invocation through the
    /// bounded command port.
    pub fn git(
        &mut self,
        repository: Option<&Path>,
        args: &[&str],
        network: bool,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        let mut argv: Vec<String> = [
            "/usr/bin/git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "credential.helper=",
        ]
        .iter()
        .map(|part| part.to_string())
        .collect();
        if network {
            argv.push("-c".to_string());
            argv.push("credential.helper=/usr/bin/gh auth git-credential".to_string());
        }
        if let Some(repository) = repository {
            argv.push("-C".to_string());
            argv.push(repository.to_string_lossy().into_owned());
        }
        argv.extend(args.iter().map(|arg| arg.to_string()));
        self.execute.execute(
            &argv,
            &parent_environment(&self.config),
            None,
            None,
            timeout_seconds,
        )
    }

    pub fn git_text(
        &mut self,
        repository: Option<&Path>,
        args: &[&str],
        network: bool,
        timeout_seconds: f64,
    ) -> PublicationResult<String> {
        let raw = self.git(repository, args, network, timeout_seconds)?;
        Ok(String::from_utf8_lossy(&raw).trim().to_string())
    }

    pub(super) fn agent_cache_dir(
        &self,
        project_alias: &str,
        agent_profile: &str,
    ) -> ProviderResult<PathBuf> {
        let slug = crate::worker::config_profile::canonical_profile_slug(agent_profile)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let root = self
            .config
            .state_root()
            .join("agent-branches")
            .join(project_alias)
            .join(slug);
        std::fs::create_dir_all(&root).map_err(|error| ProviderError::Other(error.to_string()))?;
        if is_symlink(&root) || root.parent().map(is_symlink).unwrap_or(false) {
            return Err(PublicationError::new("publication_state_changed").into());
        }
        Ok(root)
    }

    /// Abort any crashed in-progress rebase or merge inside
    /// an owned cached clone.
    pub(super) fn recover_dirty_git_state(&mut self, clone_dir: &Path) {
        let git_dir = clone_dir.join(".git");
        if !git_dir.is_dir() {
            return;
        }
        if (git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists())
            && self
                .git(Some(clone_dir), &["rebase", "--abort"], false, 60.0)
                .is_err()
        {
            let _ = std::fs::remove_dir_all(git_dir.join("rebase-merge"));
            let _ = std::fs::remove_dir_all(git_dir.join("rebase-apply"));
        }
        if git_dir.join("MERGE_HEAD").exists()
            && self
                .git(Some(clone_dir), &["merge", "--abort"], false, 60.0)
                .is_err()
        {
            let _ = std::fs::remove_file(git_dir.join("MERGE_HEAD"));
        }
        let _ = self.git(Some(clone_dir), &["reset", "--hard", "HEAD"], false, 60.0);
        let _ = self.git(Some(clone_dir), &["clean", "-fd"], false, 60.0);
    }

    /// Maintain a file-locked per-agent cached clone tracking
    /// remote main and the branch ref.
    pub fn sync_agent_cache_clone(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch: &str,
        remote: &str,
        candidate_commit: Option<&str>,
        candidate_repo: Option<&Path>,
    ) -> ProviderResult<String> {
        let cache_root = self.agent_cache_dir(project_alias, agent_profile)?;
        let lock_path = cache_root.join("clone.lock");
        let clone_dir = cache_root.join("repo");
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(O_NOFOLLOW_FLAG).mode(0o600);
        }
        let lock_file = options
            .open(&lock_path)
            .map_err(|error| ProviderError::Other(error.to_string()))?;
        lock_file
            .lock()
            .map_err(|error| ProviderError::Other(error.to_string()))?;
        let result = self.sync_agent_cache_clone_locked(
            project_alias,
            branch,
            remote,
            &clone_dir,
            candidate_commit,
            candidate_repo,
        );
        let _ = lock_file.unlock();
        result
    }

    pub(super) fn sync_agent_cache_clone_locked(
        &mut self,
        project_alias: &str,
        branch: &str,
        remote: &str,
        clone_dir: &Path,
        candidate_commit: Option<&str>,
        candidate_repo: Option<&Path>,
    ) -> ProviderResult<String> {
        if is_symlink(clone_dir) {
            return Err(PublicationError::new("publication_state_changed").into());
        }
        if !clone_dir.join(".git").is_dir() {
            if clone_dir.exists() {
                std::fs::remove_dir_all(clone_dir)
                    .map_err(|error| ProviderError::Other(error.to_string()))?;
            }
            let canonical = project_path(&self.config, project_alias)
                .ok_or_else(|| ProviderError::Other(format!("unknown project {project_alias}")))?;
            self.git(
                None,
                &[
                    "clone",
                    "--quiet",
                    "--no-local",
                    "--no-checkout",
                    "--",
                    &canonical.to_string_lossy(),
                    &clone_dir.to_string_lossy(),
                ],
                false,
                60.0,
            )?;
        } else {
            self.recover_dirty_git_state(clone_dir);
        }
        self.git(
            Some(clone_dir),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--",
                remote,
                "+refs/heads/main:refs/remotes/origin/main",
            ],
            true,
            120.0,
        )?;
        let fetched_main = self.git_text(
            Some(clone_dir),
            &["rev-parse", "refs/remotes/origin/main"],
            false,
            60.0,
        )?;
        if let (Some(candidate_repo), Some(candidate_commit)) = (candidate_repo, candidate_commit) {
            self.git(
                Some(clone_dir),
                &[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-recurse-submodules",
                    "--",
                    &candidate_repo.to_string_lossy(),
                    candidate_commit,
                ],
                false,
                60.0,
            )?;
            self.git(
                Some(clone_dir),
                &[
                    "update-ref",
                    &format!("refs/heads/{branch}"),
                    candidate_commit,
                ],
                false,
                60.0,
            )?;
        }
        Ok(fetched_main)
    }

    pub(super) fn persistent_mode(&self, job: &Value) -> bool {
        self.config.branch_policy == crate::worker::agent_branch::PERSISTENT_BRANCH_POLICY
            && !text_of(job, "agent_profile").is_empty()
            && !text_of(job, "branch_publication_id").starts_with("legacy:")
    }

    pub fn prepare(
        &mut self,
        job: &Value,
        snapshot: &ReviewSnapshot,
    ) -> ProviderResult<(PathBuf, String)> {
        self.prepare_inner(job, snapshot, false)
    }

    /// Integrate current main privately before the source
    /// push/event/build.
    pub fn prepare_source(
        &mut self,
        job: &Value,
        snapshot: &ReviewSnapshot,
    ) -> ProviderResult<(PathBuf, String)> {
        self.prepare_inner(job, snapshot, true)
    }
}

pub(super) const O_NOFOLLOW_FLAG: i32 = crate::publication::durable_files::O_NOFOLLOW;

pub(super) fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

/// The current UTC instant in Python's datetime.isoformat
/// shape (for branch sync records).
pub fn utc_now_iso() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}+00:00",
        year,
        month,
        day,
        day_seconds / 3600,
        (day_seconds % 3600) / 60,
        day_seconds % 60
    )
}

pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}
