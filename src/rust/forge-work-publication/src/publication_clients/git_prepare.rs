use forge_work_worker::review_ports::{ReviewError, ReviewGitPort, ReviewSnapshot};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::git_repo::*;
use super::snapshot::*;
use super::*;

impl GitRepositoryProvider {
    pub(super) fn record_sync(&mut self, record: &BranchSyncRecord) -> ProviderResult<()> {
        match &mut self.branch_provider {
            Some(provider) => provider.record_sync(record),
            None => Ok(()),
        }
    }

    pub(super) fn prepare_inner(
        &mut self,
        job: &Value,
        snapshot: &ReviewSnapshot,
        branch_first: bool,
    ) -> ProviderResult<(PathBuf, String)> {
        if snapshot.workspace_digest != text_of(job, "workspace_digest") {
            return Err(PublicationError::new("workspace_changed").into());
        }
        let directory = self
            .config
            .state_root()
            .join(uuid(job.get("publication_id"))?);
        std::fs::create_dir_all(&directory)
            .map_err(|error| ProviderError::Other(error.to_string()))?;
        let identity = json!({
            "publication_id": text_of(job, "publication_id"),
            "task_id": text_of(job, "task_id"),
            "attempt_id": text_of(job, "attempt_id"),
            "base_revision": text_of(job, "base_revision"),
            "workspace_digest": text_of(job, "workspace_digest"),
        });
        let metadata_path = directory.join("identity.json");
        if is_symlink(&directory) || is_symlink(&metadata_path) {
            return Err(PublicationError::new("publication_state_changed").into());
        }
        if metadata_path.exists() {
            let stored = std::fs::read_to_string(&metadata_path)
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            let stored: Value = crate::strict_json::strict_parse(stored.as_bytes())
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            if stored != identity {
                return Err(PublicationError::new("publication_state_changed").into());
            }
        } else {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            let mut file = options
                .open(&metadata_path)
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            let text = serde_json::to_string(&identity)
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            file.write_all(text.as_bytes())
                .map_err(|error| ProviderError::Other(error.to_string()))?;
        }
        let repository = directory.join("repository");
        if is_symlink(&repository) {
            return Err(PublicationError::new("publication_state_changed").into());
        }
        let prepared = directory.join("prepared-source.json");
        if branch_first && prepared.exists() {
            return self.prepared_receipt(&directory, &prepared, &identity, snapshot);
        }
        if repository.exists() {
            // Only this stopped, identity-bound private clone.
            std::fs::remove_dir_all(&repository)
                .map_err(|error| ProviderError::Other(error.to_string()))?;
        }
        let canonical = project_path(&self.config, text_of(job, "project_alias"))
            .ok_or_else(|| ProviderError::Other("unknown project".to_string()))?;
        let canonical_text = canonical.to_string_lossy().into_owned();
        self.git(
            None,
            &[
                "clone",
                "--quiet",
                "--no-local",
                "--no-checkout",
                "--",
                &canonical_text,
                &repository.to_string_lossy(),
            ],
            false,
            60.0,
        )?;
        let base = text_of(job, "base_revision").to_string();
        let verify_base = |provider: &mut Self, repo: Option<&Path>| -> ProviderResult<()> {
            let found = provider.git_text(
                repo,
                &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
                false,
                60.0,
            )?;
            if found != base {
                return Err(PublicationError::new("publication_base_changed").into());
            }
            Ok(())
        };
        verify_base(self, Some(&canonical))?;
        self.git(
            Some(&repository),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "--",
                &canonical_text,
                &base,
            ],
            false,
            60.0,
        )?;
        verify_base(self, Some(&repository))?;
        let branch = branch_name(job, Some(&self.config))?;
        self.git(
            Some(&repository),
            &["checkout", "--quiet", "--detach", &base],
            false,
            60.0,
        )?;
        self.git(
            Some(&repository),
            &["checkout", "--quiet", "-b", &branch],
            false,
            60.0,
        )?;
        // Empty the clone (except .git) before writing the
        // snapshot into it.
        let children: Vec<PathBuf> = std::fs::read_dir(&repository)
            .map_err(|error| ProviderError::Other(error.to_string()))?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        for child in children {
            if child
                .file_name()
                .map(|name| name == ".git")
                .unwrap_or(false)
            {
                continue;
            }
            let metadata = child
                .symlink_metadata()
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                std::fs::remove_dir_all(&child)
                    .map_err(|error| ProviderError::Other(error.to_string()))?;
            } else {
                std::fs::remove_file(&child)
                    .map_err(|error| ProviderError::Other(error.to_string()))?;
            }
        }
        for entry in &snapshot.files {
            let relative = safe_relative(&entry.path)?;
            artifact_guard(&entry.path, &entry.data)?;
            let destination = relative
                .components()
                .fold(repository.clone(), |path, part| path.join(part));
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ProviderError::Other(error.to_string()))?;
            }
            let repository_parent = repository.parent().map(|parent| parent.to_path_buf());
            for ancestor in destination.ancestors().skip(1) {
                if Some(ancestor.to_path_buf()) == repository_parent {
                    continue;
                }
                if is_symlink(ancestor) {
                    return Err(PublicationError::new("unsafe_artifact_path").into());
                }
            }
            match entry.kind.as_str() {
                "link" => {
                    let target = String::from_utf8_lossy(&entry.data).into_owned();
                    safe_link(&entry.path, &target)?;
                    std::os::unix::fs::symlink(&target, &destination)
                        .map_err(|error| ProviderError::Other(error.to_string()))?;
                }
                "file" => {
                    std::fs::write(&destination, &entry.data)
                        .map_err(|error| ProviderError::Other(error.to_string()))?;
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(
                        &destination,
                        std::fs::Permissions::from_mode(if entry.executable {
                            0o755
                        } else {
                            0o644
                        }),
                    )
                    .map_err(|error| ProviderError::Other(error.to_string()))?;
                }
                _ => return Err(PublicationError::new("unsafe_artifact_type").into()),
            }
        }
        self.git(Some(&repository), &["add", "--all", "--", "."], false, 60.0)?;
        let changed = !self
            .git(
                Some(&repository),
                &["diff", "--cached", "--name-only", "-z"],
                false,
                60.0,
            )?
            .is_empty();
        let parent_context =
            !text_of(job, "parent_task_id").is_empty() && !text_of(job, "feedback_id").is_empty();
        if !changed && (!branch_first || !parent_context) {
            return Err(PublicationError::new("no_source_changes").into());
        }
        if changed {
            let message = format!("Forge implementation {}", uuid(job.get("task_id"))?);
            self.git(
                Some(&repository),
                &["commit", "--quiet", "--no-gpg-sign", "-m", &message],
                false,
                60.0,
            )?;
        }
        let authored = self.git_text(Some(&repository), &["rev-parse", "HEAD"], false, 60.0)?;
        let authored_tree = self.git_text(
            Some(&repository),
            &["rev-parse", "HEAD^{tree}"],
            false,
            60.0,
        )?;
        let remote = self.remote_url(text_of(job, "project_alias"));
        let persistent = self.persistent_mode(job);
        let fetched_at = utc_now_iso();
        if persistent {
            self.sync_agent_cache_clone(
                text_of(job, "project_alias"),
                text_of(job, "agent_profile"),
                &branch,
                &remote,
                None,
                None,
            )?;
            self.record_sync(&BranchSyncRecord {
                project_alias: text_of(job, "project_alias").to_string(),
                agent_profile: text_of(job, "agent_profile").to_string(),
                branch_name: Some(branch.clone()),
                sync_status: Some("rebasing".to_string()),
                last_task_id: job
                    .get("task_id")
                    .and_then(Value::as_str)
                    .map(|text| text.to_string()),
                last_correlation_id: job
                    .get("correlation_id")
                    .and_then(Value::as_str)
                    .map(|text| text.to_string()),
                ..Default::default()
            })?;
        }
        self.git(
            Some(&repository),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--",
                &remote,
                "refs/heads/main",
            ],
            true,
            120.0,
        )?;
        let main = self.git_text(Some(&repository), &["rev-parse", "FETCH_HEAD"], false, 60.0)?;
        let mut conflicts: Vec<String> = Vec::new();
        let mut integration_mode = "current-main-three-way-v1";
        if persistent && changed {
            match self.git(
                Some(&repository),
                &["rebase", "--quiet", "FETCH_HEAD"],
                false,
                60.0,
            ) {
                Ok(_) => integration_mode = "trunk-rebase-v1",
                Err(_) => {
                    self.recover_dirty_git_state(&repository);
                    self.git(
                        Some(&repository),
                        &["checkout", "--quiet", "-B", &branch, &authored],
                        false,
                        60.0,
                    )?;
                    if !branch_first {
                        self.record_sync(&BranchSyncRecord {
                            project_alias: text_of(job, "project_alias").to_string(),
                            agent_profile: text_of(job, "agent_profile").to_string(),
                            branch_name: Some(branch.clone()),
                            sync_status: Some("conflict".to_string()),
                            fetched_main_sha: Some(main.clone()),
                            fetched_main_at: Some(fetched_at.clone()),
                            conflict_paths: Some(Vec::new()),
                            last_task_id: job
                                .get("task_id")
                                .and_then(Value::as_str)
                                .map(|text| text.to_string()),
                            last_correlation_id: job
                                .get("correlation_id")
                                .and_then(Value::as_str)
                                .map(|text| text.to_string()),
                        })?;
                        return Err(PublicationError::new("main_merge_conflict").into());
                    }
                    if self
                        .git(
                            Some(&repository),
                            &["merge", "--no-edit", "--no-gpg-sign", "FETCH_HEAD"],
                            false,
                            60.0,
                        )
                        .is_err()
                    {
                        conflicts = self.conflict_paths(&repository)?;
                        self.commit_conflict_evidence(&repository)?;
                    }
                }
            }
        } else {
            // Three-way integration is owned exclusively by
            // this private clone. The native worktree and its
            // admitted base/receipt stay unchanged.
            if self
                .git(
                    Some(&repository),
                    &["merge", "--no-edit", "--no-gpg-sign", "FETCH_HEAD"],
                    false,
                    60.0,
                )
                .is_err()
            {
                if !branch_first {
                    return Err(PublicationError::new("main_merge_conflict").into());
                }
                conflicts = self.conflict_paths(&repository)?;
                self.commit_conflict_evidence(&repository)?;
            }
        }
        let head = self.git_text(Some(&repository), &["rev-parse", "HEAD"], false, 60.0)?;
        if !is_sha(&head) {
            return Err(PublicationError::new("invalid_publication_commit").into());
        }
        self.verify(&repository, &head)?;
        self.git(
            Some(&repository),
            &["merge-base", "--is-ancestor", &main, &head],
            false,
            60.0,
        )?;
        if persistent {
            if conflicts.is_empty() {
                self.sync_agent_cache_clone(
                    text_of(job, "project_alias"),
                    text_of(job, "agent_profile"),
                    &branch,
                    &remote,
                    Some(&head),
                    Some(&repository),
                )?;
            }
            self.record_sync(&BranchSyncRecord {
                project_alias: text_of(job, "project_alias").to_string(),
                agent_profile: text_of(job, "agent_profile").to_string(),
                branch_name: Some(branch.clone()),
                sync_status: Some(
                    if conflicts.is_empty() {
                        "synced_with_main"
                    } else {
                        "conflict"
                    }
                    .to_string(),
                ),
                fetched_main_sha: Some(main.clone()),
                fetched_main_at: Some(fetched_at.clone()),
                conflict_paths: Some(conflicts.clone()),
                last_task_id: job
                    .get("task_id")
                    .and_then(Value::as_str)
                    .map(|text| text.to_string()),
                last_correlation_id: job
                    .get("correlation_id")
                    .and_then(Value::as_str)
                    .map(|text| text.to_string()),
            })?;
        }
        if branch_first {
            let candidate_tree = self.git_text(
                Some(&repository),
                &["rev-parse", "HEAD^{tree}"],
                false,
                60.0,
            )?;
            crate::durable_files::durable_json(
                &prepared,
                &json!({
                    "version": 2,
                    "integration": integration_mode,
                    "identity": identity,
                    "authored_commit": authored,
                    "authored_tree": authored_tree,
                    "candidate_commit": head,
                    "candidate_tree": candidate_tree,
                    "expected_main": main,
                    "conflict_paths": conflicts,
                }),
                0o600,
            )
            .map_err(ProviderError::Other)?;
        }
        if !conflicts.is_empty() {
            return Err(PublicationError::Conflict(SourceConflict {
                repository,
                candidate_commit: head,
                authored_commit: authored,
                integration_base: main,
                conflict_paths: conflicts,
            })
            .into());
        }
        Ok((repository, head))
    }

    /// The unmerged paths of a failed merge, bounded and
    /// validated exactly as the fresh-prepare path requires.
    pub(super) fn conflict_paths(&mut self, repository: &Path) -> ProviderResult<Vec<String>> {
        let raw = self.git(
            Some(repository),
            &["diff", "--name-only", "--diff-filter=U", "-z"],
            false,
            60.0,
        )?;
        let mut paths = Vec::new();
        for part in raw.split(|byte| *byte == 0) {
            if part.is_empty() {
                continue;
            }
            let path = String::from_utf8(part.to_vec())
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            paths.push(path);
        }
        if paths.is_empty() {
            return Err(PublicationError::new("main_merge_unavailable").into());
        }
        if paths.len() > 32 {
            return Err(PublicationError::new("main_merge_conflicts_out_of_scope").into());
        }
        for path in &paths {
            safe_relative(path)?;
        }
        Ok(paths)
    }

    /// Preserve actual unresolved markers and nonconflicting
    /// main files, with both genuine parents. This is never
    /// approval or CI evidence.
    pub(super) fn commit_conflict_evidence(&mut self, repository: &Path) -> ProviderResult<()> {
        self.git(Some(repository), &["add", "--all", "--", "."], false, 60.0)?;
        self.git(
            Some(repository),
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Unverified Forge current-main integration conflict; resolve before review",
            ],
            false,
            60.0,
        )?;
        Ok(())
    }

    /// The branch-first receipt path: an existing prepared
    /// source is re-verified, never silently upgraded into
    /// another candidate.
    pub(super) fn prepared_receipt(
        &mut self,
        directory: &Path,
        prepared: &Path,
        identity: &Value,
        snapshot: &ReviewSnapshot,
    ) -> ProviderResult<(PathBuf, String)> {
        let raw = crate::durable_files::read_private(prepared, 65536, Some(nix_uid()))
            .map_err(ProviderError::Other)?;
        let receipt: Value = crate::strict_json::strict_parse(&raw)
            .map_err(|error| ProviderError::Other(error.to_string()))?;
        let state_changed =
            || ProviderError::from(PublicationError::new("publication_state_changed"));
        if receipt.get("identity") != Some(identity) {
            return Err(state_changed());
        }
        let head = text_of(&receipt, "candidate_commit").to_string();
        let main = text_of(&receipt, "expected_main").to_string();
        if !is_sha(&head) || !is_sha(&main) {
            return Err(state_changed());
        }
        let repository = directory.join("repository");
        let tested = directory.join("repository.tested");
        let selected = if directory.join("local-seed-install.json").exists() && tested.exists() {
            tested
        } else {
            repository
        };
        if is_symlink(&selected) || !selected.is_dir() {
            return Err(state_changed());
        }
        self.verify(&selected, &head)?;
        let mut expected: BTreeMap<String, [String; 2]> = BTreeMap::new();
        for entry in &snapshot.files {
            let mode = if entry.kind == "link" {
                "120000"
            } else if entry.executable {
                "100755"
            } else {
                "100644"
            };
            let mut blob = Vec::new();
            blob.extend_from_slice(format!("blob {}\0", entry.data.len()).as_bytes());
            blob.extend_from_slice(&entry.data);
            expected.insert(
                entry.path.clone(),
                [
                    mode.to_string(),
                    forge_work_worker::review_candidate::sha1_hex(&blob),
                ],
            );
        }
        let version = receipt.get("version").cloned().unwrap_or(Value::Null);
        let version_number = version.as_i64();
        let authored = if version_number == Some(1) {
            head.clone()
        } else {
            text_of(&receipt, "authored_commit").to_string()
        };
        if !matches!(version_number, Some(1) | Some(2)) || !is_sha(&authored) {
            return Err(state_changed());
        }
        let actual = self.tree_entries(&selected, &authored)?;
        if actual != expected
            || self.git_text(Some(&selected), &["rev-parse", "FETCH_HEAD"], false, 60.0)? != main
        {
            return Err(state_changed());
        }
        if version_number == Some(2) {
            let integration = text_of(&receipt, "integration");
            if !["current-main-three-way-v1", "trunk-rebase-v1"].contains(&integration)
                || self.git_text(
                    Some(&selected),
                    &["rev-parse", &format!("{authored}^{{tree}}")],
                    false,
                    60.0,
                )? != text_of(&receipt, "authored_tree")
                || self.git_text(
                    Some(&selected),
                    &["rev-parse", &format!("{head}^{{tree}}")],
                    false,
                    60.0,
                )? != text_of(&receipt, "candidate_tree")
            {
                return Err(state_changed());
            }
            if integration == "current-main-three-way-v1" {
                self.git(
                    Some(&selected),
                    &["merge-base", "--is-ancestor", &authored, &head],
                    false,
                    60.0,
                )?;
            }
            self.git(
                Some(&selected),
                &["merge-base", "--is-ancestor", &main, &head],
                false,
                60.0,
            )?;
            let paths_value = receipt
                .get("conflict_paths")
                .and_then(Value::as_array)
                .ok_or_else(state_changed)?;
            if paths_value.len() > 32 || paths_value.iter().any(|path| !path.is_string()) {
                return Err(state_changed());
            }
            let paths: Vec<String> = paths_value
                .iter()
                .map(|path| path.as_str().unwrap_or_default().to_string())
                .collect();
            for path in &paths {
                safe_relative(path)?;
            }
            if !paths.is_empty() {
                return Err(PublicationError::Conflict(SourceConflict {
                    repository: selected,
                    candidate_commit: head,
                    authored_commit: authored,
                    integration_base: main,
                    conflict_paths: paths,
                })
                .into());
            }
        }
        Ok((selected, head))
    }

    pub(super) fn tree_entries(
        &mut self,
        repository: &Path,
        head: &str,
    ) -> ProviderResult<BTreeMap<String, [String; 2]>> {
        let raw = self.git(
            Some(repository),
            &["ls-tree", "-r", "-z", "--full-tree", head],
            false,
            60.0,
        )?;
        let mut result = BTreeMap::new();
        for row in raw.split(|byte| *byte == 0) {
            if row.is_empty() {
                continue;
            }
            let tab = row
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| ProviderError::Other("malformed ls-tree row".to_string()))?;
            let descriptor = std::str::from_utf8(&row[..tab])
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            let mut parts = descriptor.split(' ');
            let mode = parts.next().unwrap_or_default().to_string();
            let kind = parts.next().unwrap_or_default();
            let blob = parts.next().unwrap_or_default().to_string();
            if kind != "blob" {
                return Err(PublicationError::new("publication_state_changed").into());
            }
            let path = String::from_utf8(row[tab + 1..].to_vec())
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            result.insert(path, [mode, blob]);
        }
        Ok(result)
    }

    pub fn verify(&mut self, repository: &Path, expected: &str) -> PublicationResult<()> {
        let head = self.git_text(Some(repository), &["rev-parse", "HEAD"], false, 60.0)?;
        let status = self.git(
            Some(repository),
            &["status", "--porcelain", "--untracked-files=all"],
            false,
            60.0,
        )?;
        if head != expected || !status.is_empty() {
            return Err(PublicationError::new("verified_source_changed"));
        }
        Ok(())
    }

    pub fn remote_head(&mut self, job: &Value) -> ProviderResult<Option<String>> {
        let branch = branch_name(job, Some(&self.config))?;
        let remote = self.remote_url(text_of(job, "project_alias"));
        let raw = self.git(
            None,
            &[
                "ls-remote",
                "--heads",
                "--",
                &remote,
                &format!("refs/heads/{branch}"),
            ],
            true,
            60.0,
        )?;
        let text = String::from_utf8_lossy(&raw).trim().to_string();
        if text.is_empty() {
            return Ok(None);
        }
        let values: Vec<&str> = text.split_whitespace().collect();
        if values.len() != 2 || !is_sha(values[0]) || values[1] != format!("refs/heads/{branch}") {
            return Err(PublicationError::new("remote_branch_identity_changed").into());
        }
        Ok(Some(values[0].to_string()))
    }

    pub fn push(
        &mut self,
        job: &Value,
        repository: &Path,
        head: &str,
        expected_remote_head: Option<&str>,
        reservation: Option<&Value>,
        pull_requests: Option<&mut dyn PublicationPullRequestsPort>,
    ) -> ProviderResult<()> {
        self.verify(repository, head)?;
        let branch = branch_name(job, Some(&self.config))?;
        let remote = self.remote_url(text_of(job, "project_alias"));
        if let Some(reservation) = reservation {
            if let Some(provider) = &mut self.branch_provider {
                provider.verify_owner(reservation)?;
            }
            if let Some(pull_requests) = pull_requests {
                let mut listing_job = job.clone();
                listing_job["branch_name"] = json!(branch);
                let open_prs = pull_requests.list_open(&listing_job)?;
                let active = reservation
                    .get("active_pr_url")
                    .and_then(Value::as_str)
                    .map(|text| text.to_string());
                match active {
                    None => {
                        if !open_prs.is_empty() {
                            return Err(PublicationError::new("branch_open_pr_conflict").into());
                        }
                    }
                    Some(active) => {
                        if open_prs.len() != 1
                            || open_prs[0].get("html_url").and_then(Value::as_str)
                                != Some(active.as_str())
                        {
                            return Err(PublicationError::new("branch_open_pr_conflict").into());
                        }
                    }
                }
            }
            let lease_expected = expected_remote_head.unwrap_or("");
            let lease_arg = format!("--force-with-lease=refs/heads/{branch}:{lease_expected}");
            self.git(
                Some(repository),
                &[
                    "push",
                    "--quiet",
                    &lease_arg,
                    "--",
                    &remote,
                    &format!("{head}:refs/heads/{branch}"),
                ],
                true,
                120.0,
            )?;
            return Ok(());
        }
        self.git(
            Some(repository),
            &[
                "push",
                "--quiet",
                "--",
                &remote,
                &format!("{head}:refs/heads/{branch}"),
            ],
            true,
            120.0,
        )?;
        Ok(())
    }
}

/// The effective uid (os.geteuid): std has no getter, so it
/// is read from the Uid line of /proc/self/status (the second
/// field is the effective uid).
#[cfg(not(target_os = "macos"))]
pub(super) fn nix_uid() -> u32 {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                let fields: Vec<&str> = rest.split_whitespace().collect();
                if let Some(effective) = fields.get(1) {
                    if let Ok(uid) = effective.parse::<u32>() {
                        return uid;
                    }
                }
            }
        }
    }
    u32::MAX
}

#[cfg(target_os = "macos")]
pub(super) fn nix_uid() -> u32 {
    crate::durable_files::effective_uid()
}

impl ReviewGitPort for GitRepositoryProvider {
    fn git_bytes(&mut self, repo: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, ReviewError> {
        self.git(repo, args, false, 60.0).map_err(ReviewError::from)
    }

    fn verify(&mut self, repo: &Path, head: &str) -> Result<(), ReviewError> {
        Ok(self.verify(repo, head)?)
    }

    fn prepare(
        &mut self,
        job: &Value,
        snapshot: &ReviewSnapshot,
    ) -> Result<(PathBuf, String), ReviewError> {
        self.prepare(job, snapshot).map_err(ReviewError::from)
    }

    fn prepare_source(
        &mut self,
        job: &Value,
        snapshot: &ReviewSnapshot,
    ) -> Result<(PathBuf, String), ReviewError> {
        self.prepare_source(job, snapshot)
            .map_err(ReviewError::from)
    }
}
