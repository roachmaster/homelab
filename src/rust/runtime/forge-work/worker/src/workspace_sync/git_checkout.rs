//! Git operations for one admitted workspace Job. The job owns its checkout for
//! the duration of its lease. Protected verification runs outside the writer.
use super::{coordinator::revision, Assignment, Conflict, SyncAttempt};
use forge_clients::{
    fs::{FsOps, FsRequest, FsResponse},
    git::{GitError, GitOps},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod interrupted;
mod projection;

/// The Job controller persists this evidence before it requests verification.
/// It contains both fetched objects and the last clean recoverable checkout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckoutReceipt {
    pub attempt: SyncAttempt,
    pub assigned_branch: String,
    pub fetched_feature: String,
    pub checkpoint: String,
    pub candidate: String,
    pub candidate_tree: String,
    /// Complete source bytes exported by the installed writer. Older saved
    /// observations retain their original representation until re-prepared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<super::VerificationBundle>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum CheckoutError {
    Operational(String),
    Uncertain(String),
    Conflict(Conflict),
    /// Compiled-in per-agent refspec discipline refused a push targeting any
    /// ref outside `refs/heads/feature/<agent>` before any network call.
    CrossAgentRefRefused {
        agent: String,
        attempted_ref: String,
        allowed_ref: String,
    },
    /// Preparation observed a different main than the confirmed target.
    RemoteChanged {
        observed: String,
    },
    /// The assigned feature ref advanced between verification and compare-and-swap.
    /// Reconcile and verify a new checkout against the current confirmed main.
    StaleFeatureLease {
        expected: String,
        observed: String,
    },
}

/// Compiled-in per-agent canonical publish destination refspec (`refs/heads/feature/<agent>`).
pub fn canonical_agent_feature_ref(agent: &str) -> Result<String, CheckoutError> {
    match agent {
        "agy" | "codex" | "grok" | "muse" => Ok(format!("refs/heads/feature/{agent}")),
        other => Err(CheckoutError::CrossAgentRefRefused {
            agent: other.to_owned(),
            attempted_ref: format!("refs/heads/feature/{other}"),
            allowed_ref: "refs/heads/feature/(agy|codex|grok|muse)".into(),
        }),
    }
}

/// The trusted caller provides the canonical remote and scoped Git I/O. The
/// branch and all remote refspecs are derived only from the stable assignment.
pub struct WorkspaceCheckout<'a> {
    git: &'a dyn GitOps,
    fs: &'a dyn FsOps,
    workspace: PathBuf,
    remote: String,
    assignment: Assignment,
}
impl<'a> WorkspaceCheckout<'a> {
    pub fn new(
        git: &'a dyn GitOps,
        fs: &'a dyn FsOps,
        workspace: PathBuf,
        remote: String,
        assignment: Assignment,
    ) -> Result<Self, CheckoutError> {
        assignment.validate().map_err(bad)?;
        if !workspace.is_absolute()
            || remote.is_empty()
            || remote.contains(char::is_control)
            || (!Path::new(&remote).is_absolute()
                && remote != "https://github.com/roachmaster/homelab.git")
        {
            return Err(bad("invalid workspace or project remote"));
        }
        Ok(Self {
            git,
            fs,
            workspace,
            remote,
            assignment,
        })
    }
    fn raw_git(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let mut cmd = vec![
            "--no-replace-objects",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "rebase.autoStash=false",
            "-c",
            "rebase.updateRefs=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            #[cfg(target_os = "macos")]
            "core.editor=/usr/bin/true",
            #[cfg(not(target_os = "macos"))]
            "core.editor=/bin/true",
            "-c",
            "user.name=Forge workspace",
            "-c",
            "user.email=workspace@forge.invalid",
            "-c",
            "push.followTags=false",
        ];
        cmd.extend_from_slice(args);
        self.git.run_bytes(&self.workspace, &cmd)
    }
    fn git(&self, args: &[&str]) -> Result<Vec<u8>, CheckoutError> {
        self.raw_git(args).map_err(git_failure)
    }
    fn text(&self, args: &[&str]) -> Result<String, CheckoutError> {
        Ok(String::from_utf8(self.git(args)?)
            .map_err(|_| bad("invalid Git observation"))?
            .trim_end()
            .to_owned())
    }
    fn oid(&self, name: &str) -> Result<String, CheckoutError> {
        let value = self.text(&["rev-parse", "--verify", name])?;
        if !revision(&value) {
            return Err(bad("invalid Git object identity"));
        }
        Ok(value)
    }
    fn guard(&self, attempt: &SyncAttempt) -> Result<(), CheckoutError> {
        self.identity(attempt)?;
        self.trusted_metadata()?;
        self.branch()
    }
    /// Inspect local metadata before running anything capable of executing
    /// repository-configured helpers. Writer Jobs use a standalone checkout.
    fn trusted_metadata(&self) -> Result<(), CheckoutError> {
        let dir = self.workspace.join(".git");
        self.plain(&self.workspace)?;
        self.plain(&dir)?;
        if !self.fs.is_dir(dir.clone()).map_err(fs_error)? {
            return Err(bad("expected owned Git directory"));
        }
        self.plain(&dir.join("config"))?;
        for relative in [
            "commondir",
            "config.worktree",
            "objects/info/alternates",
            "objects/info/http-alternates",
            "info/grafts",
            "shallow",
        ] {
            let path = dir.join(relative);
            self.plain(&path)?;
            if self.fs.exists(path).map_err(fs_error)? {
                return Err(bad("unsupported external Git metadata"));
            }
        }
        let config = self.git(&["config", "--local", "--no-includes", "--null", "--list"])?;
        let branch_key = format!("branch.{}.", self.assignment.branch);
        let mut origin = None;
        for record in config.split(|b| *b == 0).filter(|v| !v.is_empty()) {
            let (key, value) = std::str::from_utf8(record)
                .ok()
                .and_then(|line| line.split_once('\n'))
                .ok_or_else(|| bad("invalid local Git configuration"))?;
            let allowed = match key {
                "core.repositoryformatversion" => value == "0",
                "core.bare" => value == "false",
                "core.filemode" | "core.logallrefupdates" => matches!(value, "true" | "false"),
                #[cfg(target_os = "macos")]
                "core.ignorecase" | "core.precomposeunicode" | "core.trustctime" => {
                    matches!(value, "true" | "false")
                }
                "remote.origin.url" => origin.replace(value).is_none() && value == self.remote,
                "remote.origin.tagopt" => value == "--no-tags",
                "remote.origin.fetch" => {
                    value == "+refs/heads/*:refs/remotes/origin/*"
                        || value
                            == format!(
                                "+refs/heads/{0}:refs/remotes/origin/{0}",
                                self.assignment.branch
                            )
                }
                "user.name" | "user.email" => !value.contains(char::is_control),
                _ => key
                    .strip_prefix(&branch_key)
                    .or_else(|| key.strip_prefix("branch.main."))
                    .is_some_and(|k| match k {
                        "remote" => value == "origin",
                        "merge" => {
                            value == "refs/heads/main"
                                || value == format!("refs/heads/{}", self.assignment.branch)
                        }
                        _ => false,
                    }),
            };
            if !allowed {
                return Err(bad(
                    "unsupported checkout configuration; preserving workspace",
                ));
            }
        }
        if origin.is_none() {
            return Err(bad("missing configured project remote"));
        }
        Ok(())
    }
    /// Read-only branch and rebase identity validation before stale lock recovery.
    /// An empty volume may be seeded under the exclusive writer before its first marker.
    pub(super) fn inspect_for_writer(
        &self,
        attempt: &SyncAttempt,
        repair: Option<&super::Repair>,
    ) -> Result<(), CheckoutError> {
        self.identity(attempt)?;
        if repair.is_none() {
            self.seed()?;
        }
        self.trusted_metadata()?;
        match repair {
            None => self.branch(),
            Some(repair) => {
                let ns = format!("refs/forge/workspace/{}", attempt.lease);
                let checkpoint = self.oid(&format!("{ns}/checkpoint"))?;
                let main = self.oid(&format!("{ns}/main"))?;
                if checkpoint != repair.conflict.feature_revision
                    || main != repair.conflict.main_revision
                    || main != attempt.main_revision
                {
                    return Err(bad(
                        "repair grant differs from the saved workspace checkpoint",
                    ));
                }
                self.validate_repair_state(&ns, &main, &checkpoint)?;
                Ok(())
            }
        }
    }
    fn branch(&self) -> Result<(), CheckoutError> {
        if self.text(&["symbolic-ref", "HEAD"])? != format!("refs/heads/{}", self.assignment.branch)
        {
            return Err(bad("wrong branch or detached checkout"));
        }
        Ok(())
    }
    fn identity(&self, a: &SyncAttempt) -> Result<(), CheckoutError> {
        if a.scope != self.assignment.scope || a.lease.is_nil() || !revision(&a.main_revision) {
            return Err(bad("invalid workspace lease or target"));
        }
        Ok(())
    }
    fn plain(&self, path: &Path) -> Result<(), CheckoutError> {
        match self
            .fs
            .execute(FsRequest::IsSymlink(path.into()))
            .map_err(fs_error)?
        {
            FsResponse::Bool(false) => Ok(()),
            _ => Err(bad("refusing a symlink in the workspace control path")),
        }
    }
    fn clone_into(&self, path: &Path) -> Result<Vec<u8>, GitError> {
        self.git.run_bytes(
            path,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "clone",
                "--no-local",
                "--no-tags",
                "--single-branch",
                "--branch",
                &self.assignment.branch,
                "--",
                &self.remote,
                ".",
            ],
        )
    }
    fn seed(&self) -> Result<(), CheckoutError> {
        self.plain(&self.workspace)?;
        let gitdir = self.workspace.join(".git");
        if self.fs.exists(self.workspace.clone()).map_err(fs_error)? {
            self.plain(&gitdir)?;
            if self.fs.is_dir(self.workspace.clone()).map_err(fs_error)?
                && self
                    .fs
                    .list_dir(self.workspace.clone())
                    .map_err(fs_error)?
                    .is_empty()
            {
                // Kubernetes can mount an empty existing PVC subdirectory. Never remove
                // the mountpoint or clone over preexisting dirty files after a failure.
                self.clone_into(&self.workspace).map_err(git_failure)?;
                return Ok(());
            }
            if !self.fs.is_dir(gitdir).map_err(fs_error)? {
                return Err(bad("workspace requires an owned Git directory"));
            }
            return Ok(());
        }
        let parent = self
            .workspace
            .parent()
            .ok_or_else(|| bad("no workspace parent"))?;
        let FsResponse::Path(stage) = self
            .fs
            .execute(FsRequest::CreateTempDir {
                parent: Some(parent.into()),
                prefix: ".clone-".into(),
            })
            .map_err(fs_error)?
        else {
            return Err(bad("no temporary clone directory"));
        };
        let clone = self.clone_into(&stage);
        if let Err(e) = clone {
            let error = git_failure(e);
            if !matches!(error, CheckoutError::Uncertain(_)) {
                self.fs
                    .execute(FsRequest::RemoveDirAll(stage))
                    .map_err(fs_error)?;
            }
            return Err(error);
        }
        self.fs
            .execute(FsRequest::Rename {
                from: stage,
                to: self.workspace.clone(),
            })
            .map_err(fs_error)?;
        Ok(())
    }
    fn fetch(&self) -> Result<(String, String), CheckoutError> {
        let feature = format!(
            "+refs/heads/{}:refs/forge/observed-feature",
            self.assignment.branch
        );
        self.git(&[
            "fetch",
            "--atomic",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--",
            &self.remote,
            "+refs/heads/main:refs/forge/observed-main",
            &feature,
        ])?;
        Ok((
            self.oid("refs/forge/observed-main")?,
            self.oid("refs/forge/observed-feature")?,
        ))
    }
    fn conflict_paths(&self) -> Result<Vec<String>, CheckoutError> {
        self.git(&["diff", "--name-only", "--diff-filter=U", "-z"])?
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| {
                std::str::from_utf8(s)
                    .map(str::to_owned)
                    .map_err(|_| bad("invalid conflict path"))
            })
            .collect()
    }
    fn apply_rebase(
        &self,
        args: &[&str],
        main: &str,
        checkpoint: &str,
    ) -> Result<(), CheckoutError> {
        if let Err(failure) = self.git(args) {
            if matches!(failure, CheckoutError::Uncertain(_)) {
                return Err(failure);
            }

            let paths = self.conflict_paths()?;
            if paths.is_empty() {
                return Err(failure);
            }
            return Err(CheckoutError::Conflict(Conflict {
                feature_revision: checkpoint.into(),
                main_revision: main.into(),
                paths,
            }));
        }
        Ok(())
    }

    /// Preserve dirty files, pin the original feature and remote refs under the
    /// lease, and apply both histories. An active conflict is left for its owner.
    pub fn prepare(&self, a: SyncAttempt) -> Result<CheckoutReceipt, CheckoutError> {
        self.identity(&a)?;
        self.seed()?;
        self.guard(&a)?;
        let (main, remote) = self.fetch()?;
        if main != a.main_revision {
            return Err(CheckoutError::RemoteChanged { observed: main });
        }
        let namespace = format!("refs/forge/workspace/{}", a.lease);
        let recorded = self.text(&["for-each-ref", "--format=%(refname)", &namespace])?;
        if !recorded.is_empty() {
            return Err(bad("existing lease checkpoint requires resumption"));
        }
        // Never stage an unmerged index into a new checkpoint.
        if self.merge_pending()? || !self.git(&["ls-files", "--unmerged", "-z"])?.is_empty() {
            return Err(bad("existing merge requires recovery"));
        }
        if !self
            .git(&["status", "--porcelain=v1", "-z", "--untracked-files=all"])?
            .is_empty()
        {
            self.git(&["add", "--all", "--", "."])?;
            self.git(&[
                "commit",
                "--no-verify",
                "-m",
                "Checkpoint workspace before synchronization",
            ])?;
        }
        let checkpoint = self.oid("HEAD")?;
        self.git(&[
            "fetch",
            "--atomic",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--",
            ".",
            &format!("{checkpoint}:{namespace}/checkpoint"),
            &format!("{main}:{namespace}/main"),
            &format!("{remote}:{namespace}/feature"),
        ])?;
        self.rebase_stage(&namespace, false, &checkpoint, &remote, &main, &checkpoint)?;
        self.git(&[
            "update-ref",
            &format!("{namespace}/remote-ready"),
            &self.oid("HEAD")?,
        ])?;
        self.rebase_stage(
            &namespace,
            true,
            &self.oid("HEAD")?,
            &main,
            &main,
            &checkpoint,
        )?;
        self.receipt(a, main, remote, checkpoint)
    }
    fn receipt(
        &self,
        a: SyncAttempt,
        main: String,
        remote: String,
        checkpoint: String,
    ) -> Result<CheckoutReceipt, CheckoutError> {
        self.guard(&a)?;
        self.git(&["merge-base", "--is-ancestor", &main, "HEAD"])?;
        if !self.git(&["status", "--porcelain=v1", "-z"])?.is_empty() {
            return Err(bad("checkout changed during rebase"));
        }
        Ok(CheckoutReceipt {
            attempt: a,
            assigned_branch: self.assignment.branch.clone(),
            fetched_feature: remote,
            checkpoint,
            candidate: self.oid("HEAD")?,
            candidate_tree: self.oid("HEAD^{tree}")?,
            bundle: None,
        })
    }
    fn rebase_branch(&self) -> Result<bool, CheckoutError> {
        let dir = self.workspace.join(".git/rebase-merge");
        self.plain(&self.workspace.join(".git"))?;
        self.plain(&dir)?;
        if !self.fs.is_dir(dir.clone()).map_err(fs_error)? {
            self.branch()?;
            return Ok(false);
        }
        let path = dir.join("head-name");
        self.plain(&path)?;
        if !matches!(
            self.fs
                .execute(FsRequest::FileLen(path.clone()))
                .map_err(fs_error)?,
            FsResponse::Len(1..=256)
        ) {
            return Err(bad("invalid interrupted rebase"));
        }
        if self.fs.read_bytes(path).map_err(fs_error)?
            != format!("refs/heads/{}\n", self.assignment.branch).as_bytes()
        {
            return Err(bad("interrupted rebase belongs to another branch"));
        }
        Ok(true)
    }
    /// Resume a Job after its owner stages a resolution. Check the persisted
    /// lease and the active rebase's branch and upstream before continuing.
    pub fn resume(&self, attempt: SyncAttempt) -> Result<CheckoutReceipt, CheckoutError> {
        self.identity(&attempt)?;
        self.trusted_metadata()?;
        let ns = format!("refs/forge/workspace/{}", attempt.lease);
        let checkpoint = self.oid(&format!("{ns}/checkpoint"))?;
        let main = self.oid(&format!("{ns}/main"))?;
        let remote = self.oid(&format!("{ns}/feature"))?;
        if main != attempt.main_revision {
            return Err(bad("recorded main differs from repair assignment"));
        }
        let remote_ready = !self
            .text(&[
                "for-each-ref",
                "--format=%(objectname)",
                &format!("{ns}/remote-ready"),
            ])?
            .is_empty();
        if self.rebase_branch()? {
            let original = if remote_ready {
                self.oid(&format!("{ns}/remote-ready"))?
            } else {
                checkpoint.clone()
            };
            self.check_rebase_input(&original, if remote_ready { &main } else { &remote })?;
            self.apply_rebase(&["rebase", "--continue"], &main, &checkpoint)?;
        }
        if !remote_ready {
            self.rebase_stage(&ns, false, &checkpoint, &remote, &main, &checkpoint)?;
            self.git(&[
                "update-ref",
                &format!("{ns}/remote-ready"),
                &self.oid("HEAD")?,
            ])?;
        }
        let input = self.oid(&format!("{ns}/remote-ready"))?;
        self.rebase_stage(&ns, true, &input, &main, &main, &checkpoint)?;
        self.receipt(attempt, main, remote, checkpoint)
    }
    fn check_rebase_input(&self, original: &str, upstream: &str) -> Result<(), CheckoutError> {
        for (name, expected) in [("orig-head", original), ("onto", upstream)] {
            let path = self.workspace.join(".git/rebase-merge").join(name);
            self.plain(&path)?;
            if !matches!(
                self.fs
                    .execute(FsRequest::FileLen(path.clone()))
                    .map_err(fs_error)?,
                FsResponse::Len(40..=41)
            ) || self
                .fs
                .read_bytes(path)
                .map_err(fs_error)?
                .strip_suffix(b"\n")
                .unwrap_or(&[])
                != expected.as_bytes()
            {
                return Err(bad("rebase does not match the recorded Job inputs"));
            }
        }
        Ok(())
    }
    /// The replacement writer calls this after stop proof admits its cleanup
    /// Job. Abort only the rebase that belongs to the original sync lease.
    pub fn abort_repair(&self, attempt: &SyncAttempt) -> Result<String, CheckoutError> {
        self.identity(attempt)?;
        self.trusted_metadata()?;
        let ns = format!("refs/forge/workspace/{}", attempt.lease);
        let checkpoint = self.oid(&format!("{ns}/checkpoint"))?;
        let main = self.oid(&format!("{ns}/main"))?;
        if main != attempt.main_revision {
            return Err(bad("repair abort target mismatch"));
        }
        if self.rebase_branch()? {
            let ready = self.text(&[
                "for-each-ref",
                "--format=%(objectname)",
                &format!("{ns}/remote-ready"),
            ])?;
            let remote = self.oid(&format!("{ns}/feature"))?;
            let (original, onto) = if ready.is_empty() {
                (&checkpoint, &remote)
            } else {
                (&ready, &main)
            };
            self.check_rebase_input(original, onto)?;
            self.git(&["rebase", "--abort"])?;
        } else if self.merge_pending()? {
            self.validate_repair_state(&ns, &main, &checkpoint)?;
            self.git(&["merge", "--abort"])?;
        }
        self.branch()?;
        if !self.git(&["status", "--porcelain=v1", "-z"])?.is_empty() {
            return Err(bad("uncheckpointed edits after abort"));
        }
        let head = self.oid("HEAD")?;
        if head != checkpoint {
            let midpoint = self.oid(&format!("{ns}/remote-ready"))?;
            if head != midpoint {
                return Err(bad("checkout moved after repair; preserving edits"));
            }
            self.git(&["reset", "--keep", &checkpoint])?;
        }
        if self.oid("HEAD")? != checkpoint {
            return Err(bad("pre-rebase checkpoint was not restored"));
        }
        Ok(checkpoint)
    }
    fn validate_snapshot(&self, receipt: &CheckoutReceipt) -> Result<(), CheckoutError> {
        self.guard(&receipt.attempt)?;
        let namespace = format!("refs/forge/workspace/{}", receipt.attempt.lease);
        if receipt.assigned_branch != self.assignment.branch
            || self.oid(&format!("{namespace}/feature"))? != receipt.fetched_feature
            || self.oid(&format!("{namespace}/main"))? != receipt.attempt.main_revision
            || self.oid(&format!("{namespace}/checkpoint"))? != receipt.checkpoint
            || self.oid("HEAD")? != receipt.candidate
            || self.oid("HEAD^{tree}")? != receipt.candidate_tree
            || !self.git(&["status", "--porcelain=v1", "-z"])?.is_empty()
        {
            return Err(bad("checkout no longer matches verification inputs"));
        }
        self.git(&[
            "merge-base",
            "--is-ancestor",
            &receipt.attempt.main_revision,
            &receipt.candidate,
        ])?;
        Ok(())
    }

    /// Export only the checked-out branch, including its ancestry. A single
    /// writer holds the PVC fence through publication of the captured bytes.
    pub fn export_for_verification(
        &self,
        receipt: &mut CheckoutReceipt,
    ) -> Result<(), CheckoutError> {
        self.validate_snapshot(receipt)?;
        let bytes = self
            .git
            .workspace_bundle(&self.workspace, &receipt.assigned_branch)
            .map_err(|error| match error {
                GitError::Truncated { .. } => {
                    bad("workspace bundle exceeded the verification limit")
                }
                other => git_failure(other),
            })?;
        // The verifier starts with an empty repository. A prerequisite, extra
        // reference or moved branch cannot satisfy this prepared source.
        let header = format!(
            "# v2 git bundle\n{} refs/heads/{}\n\nPACK",
            receipt.candidate, receipt.assigned_branch
        );
        if !bytes.starts_with(header.as_bytes()) {
            return Err(bad(
                "workspace bundle does not advertise the prepared feature commit",
            ));
        }
        receipt.bundle = Some(
            super::verification_input::publish(self.fs, &self.workspace, bytes)
                .map_err(|e| bad(&e))?,
        );
        Ok(())
    }

    /// Publication is admitted by the protected receipt reader. It must return
    /// success only for the exact branch, lease, commit and tree supplied here.
    pub fn publish_verified(
        &self,
        receipt: &CheckoutReceipt,
        gate: &impl forge_core::io_client::IoClient<
            Request = CheckoutReceipt,
            Response = (),
            Error = String,
        >,
    ) -> Result<(), CheckoutError> {
        let target_ref = format!("refs/heads/{}", receipt.assigned_branch);
        self.publish_verified_ref(receipt, &target_ref, gate)
    }

    /// Compiled-in per-agent refspec discipline: a writer Job may update only its
    /// own `refs/heads/feature/<agent>`. Any other ref (another agent's branch or
    /// any upper branch such as `main`, `rc`, or `release`) fails locally before
    /// any Git inspection, receipt gate, or network call.
    pub fn publish_verified_ref(
        &self,
        receipt: &CheckoutReceipt,
        target_ref: &str,
        gate: &impl forge_core::io_client::IoClient<
            Request = CheckoutReceipt,
            Response = (),
            Error = String,
        >,
    ) -> Result<(), CheckoutError> {
        let allowed_ref = canonical_agent_feature_ref(&self.assignment.scope.agent)?;
        let expected_branch = format!("feature/{}", self.assignment.scope.agent);
        if target_ref != allowed_ref
            || self.assignment.branch != expected_branch
            || receipt.assigned_branch != expected_branch
            || receipt.attempt.scope != self.assignment.scope
        {
            return Err(CheckoutError::CrossAgentRefRefused {
                agent: self.assignment.scope.agent.clone(),
                attempted_ref: target_ref.to_owned(),
                allowed_ref,
            });
        }
        self.validate_snapshot(receipt)?;
        gate.execute(receipt.clone())
            .map_err(CheckoutError::Operational)?;
        let lease = format!(
            "--force-with-lease={allowed_ref}:{}",
            receipt.fetched_feature
        );
        let refspec = format!("{}:{allowed_ref}", receipt.candidate);
        if let Err(err) = self.git(&[
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            &lease,
            "--",
            &self.remote,
            &refspec,
        ]) {
            if matches!(err, CheckoutError::Uncertain(_)) {
                return Err(err);
            }
            let (_, observed) = self.fetch()?;
            if observed == receipt.candidate {
                return Ok(());
            }
            if observed != receipt.fetched_feature {
                return Err(CheckoutError::StaleFeatureLease {
                    expected: receipt.fetched_feature.clone(),
                    observed,
                });
            }
            return Err(err);
        }
        Ok(())
    }
}
fn bad(s: &str) -> CheckoutError {
    CheckoutError::Operational(s.into())
}
fn git_failure(err: GitError) -> CheckoutError {
    match err {
        GitError::NonZero { .. } => CheckoutError::Operational(err.to_string()),
        _ => CheckoutError::Uncertain(err.to_string()),
    }
}
fn fs_error(err: forge_clients::fs::FsError) -> CheckoutError {
    CheckoutError::Operational(err.to_string())
}

#[cfg(test)]
mod offline_tests;
