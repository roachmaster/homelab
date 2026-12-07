//! Git recreates merges during rebase and can silently omit amendments made by
//! the original committer. Pin the full three-way result for divergent histories
//! containing a merge. Git still replays the individual commits and their topology.
use super::{bad, fs_error, git_failure, CheckoutError, WorkspaceCheckout};
use crate::worker::workspace_sync::{coordinator::revision, Conflict};
use forge_clients::fs::{FsRequest, FsResponse};
use forge_clients::git::GitError;

impl WorkspaceCheckout<'_> {
    pub(super) fn merge_pending(&self) -> Result<bool, CheckoutError> {
        let path = self.workspace.join(".git/MERGE_HEAD");
        self.plain(&path)?;
        self.fs.exists(path).map_err(fs_error)
    }

    fn saved_object(&self, reference: &str) -> Result<String, CheckoutError> {
        self.text(&["for-each-ref", "--format=%(objectname)", reference])
    }

    fn check_merge_input(
        &self,
        marker: &str,
        source: &str,
        onto: &str,
    ) -> Result<(), CheckoutError> {
        self.branch()?;
        let head = self.workspace.join(".git/MERGE_HEAD");
        self.plain(&head)?;
        if self.saved_object(marker)? != source
            || self.oid("HEAD")? != source
            || self
                .fs
                .execute(FsRequest::FileLen(head.clone()))
                .map_err(fs_error)?
                != FsResponse::Len(41)
            || self.fs.read_bytes(head).map_err(fs_error)? != format!("{onto}\n").as_bytes()
        {
            return Err(bad("in-progress merge differs from the lease inputs"));
        }
        Ok(())
    }

    pub(super) fn validate_repair_state(
        &self,
        ns: &str,
        main: &str,
        checkpoint: &str,
    ) -> Result<(), CheckoutError> {
        let ready = self.saved_object(&format!("{ns}/remote-ready"))?;
        let remote = self.oid(&format!("{ns}/feature"))?;
        let (stage, source, onto) = if ready.is_empty() {
            ("feature", checkpoint, remote.as_str())
        } else {
            ("main", ready.as_str(), main)
        };
        if self.rebase_branch()? {
            self.check_rebase_input(source, onto)
        } else if self.merge_pending()? {
            self.check_merge_input(&format!("{ns}/{stage}-merge-input"), source, onto)
        } else {
            Ok(())
        }
    }

    /// A real unresolved index belongs to the assigned repair. Its complete
    /// staged resolution is pinned before aborting the temporary merge so that
    /// the original branch and the chosen result both survive process loss.
    fn resolved_projection(
        &self,
        marker: &str,
        source: &str,
        onto: &str,
        main: &str,
        checkpoint: &str,
    ) -> Result<String, CheckoutError> {
        self.check_merge_input(marker, source, onto)?;
        let paths = self.conflict_paths()?;
        if !paths.is_empty() {
            return Err(CheckoutError::Conflict(Conflict {
                main_revision: main.into(),
                feature_revision: checkpoint.into(),
                paths,
            }));
        }
        self.git(&["diff", "--quiet", "--"])?;
        if !self
            .git(&["ls-files", "--others", "--exclude-standard", "-z"])?
            .is_empty()
        {
            return Err(bad("repair contains uncheckpointed files"));
        }
        self.text(&["write-tree"])
    }

    fn projection(
        &self,
        ns: &str,
        stage: &str,
        source: &str,
        onto: &str,
        main: &str,
        checkpoint: &str,
    ) -> Result<Option<String>, CheckoutError> {
        let reference = format!("{ns}/{stage}-tree");
        let marker = format!("{ns}/{stage}-merge-input");
        let saved = self.saved_object(&reference)?;
        let pending = self.merge_pending()?;
        let tree = if pending {
            self.resolved_projection(&marker, source, onto, main, checkpoint)?
        } else if !saved.is_empty() {
            if self.oid(&format!("{reference}^{{tree}}"))? != saved {
                return Err(bad("saved workspace projection is not a tree"));
            }
            return Ok(Some(saved));
        } else {
            if source == onto
                || self
                    .text(&[
                        "rev-list",
                        "--max-count=1",
                        "--merges",
                        &format!("{onto}..{source}"),
                    ])?
                    .is_empty()
            {
                return Ok(None);
            }
            let base = self.text(&["merge-base", source, onto])?;
            if !revision(&base) {
                return Err(bad("invalid merge base"));
            }
            if base == onto || base == source {
                return Ok(None);
            }
            match self.raw_git(&["merge-tree", "--write-tree", "--no-messages", source, onto]) {
                Ok(bytes) => String::from_utf8(bytes)
                    .map_err(|_| bad("invalid projected Git tree"))?
                    .trim_end()
                    .to_owned(),
                Err(GitError::NonZero { status, .. }) if status.code() == Some(1) => {
                    self.branch()?;
                    if self.oid("HEAD")? != source
                        || !self.git(&["status", "--porcelain=v1", "-z"])?.is_empty()
                    {
                        return Err(bad("nonlinear merge needs its original clean checkpoint"));
                    }
                    self.git(&["update-ref", &marker, source])?;
                    self.apply_rebase(
                        &["merge", "--no-ff", "--no-commit", onto],
                        main,
                        checkpoint,
                    )?;
                    self.resolved_projection(&marker, source, onto, main, checkpoint)?
                }
                Err(error) => return Err(git_failure(error)),
            }
        };
        if !revision(&tree)
            || self.oid(&format!("{tree}^{{tree}}"))? != tree
            || (!saved.is_empty() && saved != tree)
        {
            return Err(bad("invalid or changed projection for workspace repair"));
        }
        self.git(&["update-ref", &reference, &tree])?;
        if self.merge_pending()? {
            self.check_merge_input(&marker, source, onto)?;
            self.git(&["merge", "--abort"])?;
        }
        Ok(Some(tree))
    }

    pub(super) fn rebase_stage(
        &self,
        ns: &str,
        on_main: bool,
        original: &str,
        onto: &str,
        main: &str,
        checkpoint: &str,
    ) -> Result<(), CheckoutError> {
        let stage = if on_main { "main" } else { "feature" };
        let projection = self.projection(ns, stage, original, onto, main, checkpoint)?;
        let mut args = vec!["rebase", "--rebase-merges", "--no-autostash"];
        if projection.is_some() {
            // Replay builds the commit graph. The full integrated tree is
            // authoritative, including any resolution explicitly staged by the owner.
            args.extend(["-X", "theirs"]);
        }
        args.push(onto);
        self.apply_rebase(&args, main, checkpoint)?;
        let Some(tree) = projection else {
            return Ok(());
        };
        if self.oid("HEAD^{tree}")? != tree {
            self.branch()?;
            if !self.git(&["status", "--porcelain=v1", "-z"])?.is_empty() {
                return Err(bad("workspace changed before restoring merge amendments"));
            }
            let corrected = self.text(&[
                "commit-tree",
                &tree,
                "-p",
                &self.oid("HEAD")?,
                "-m",
                "Preserve feature merge amendments during synchronization",
            ])?;
            if !revision(&corrected) {
                return Err(bad("invalid reconciled commit"));
            }
            self.git(&["reset", "--keep", &corrected])?;
        }
        if self.oid("HEAD^{tree}")? != tree {
            return Err(bad("rebase lost an integrated feature edit"));
        }
        Ok(())
    }
}
