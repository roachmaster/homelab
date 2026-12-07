//! Adopt an already-conflicted index after a proven writer stop. The successor
//! pins the original checkout evidence before reporting the same conflict.
use super::{bad, fs_error, CheckoutError, WorkspaceCheckout};
use crate::worker::workspace_sync::{Conflict, SyncAttempt};
use uuid::Uuid;

pub(in crate::worker::workspace_sync) struct Interrupted {
    refs: Vec<(&'static str, String)>,
    conflict: Conflict,
}

impl WorkspaceCheckout<'_> {
    pub(in crate::worker::workspace_sync) fn interrupted_conflict(
        &self,
        attempt: &SyncAttempt,
        old_lease: Uuid,
    ) -> Result<Option<Interrupted>, CheckoutError> {
        self.identity(attempt)?;
        let dir = self.workspace.join(".git/rebase-merge");
        self.plain(&dir)?;
        if !self.fs.is_dir(dir).map_err(fs_error)? && !self.merge_pending()? {
            return Ok(None);
        }
        self.trusted_metadata()?;
        let old = format!("refs/forge/workspace/{old_lease}");
        let checkpoint = self.oid(&format!("{old}/checkpoint"))?;
        let main = self.oid(&format!("{old}/main"))?;
        let feature = self.oid(&format!("{old}/feature"))?;
        if main != attempt.main_revision {
            return Err(bad("interrupted rebase belongs to another main target"));
        }
        let ready = self.text(&[
            "for-each-ref",
            "--format=%(objectname)",
            &format!("{old}/remote-ready"),
        ])?;
        let mut refs = vec![
            ("checkpoint", checkpoint.clone()),
            ("main", main.clone()),
            ("feature", feature.clone()),
        ];
        self.validate_repair_state(&old, &main, &checkpoint)?;
        if !ready.is_empty() {
            refs.push(("remote-ready", ready));
        }
        for field in [
            "feature-tree",
            "main-tree",
            "feature-merge-input",
            "main-merge-input",
        ] {
            let object = self.text(&[
                "for-each-ref",
                "--format=%(objectname)",
                &format!("{old}/{field}"),
            ])?;
            if !object.is_empty() {
                refs.push((field, object));
            }
        }
        let paths = self.conflict_paths()?;
        if paths.is_empty() {
            return Err(bad("interrupted rebase has no confirmed conflicting paths"));
        }
        let next = format!("refs/forge/workspace/{}", attempt.lease);
        let installed = self.text(&["for-each-ref", "--format=%(refname) %(objectname)", &next])?;
        if !installed.is_empty() {
            let mut expected: Vec<_> = refs
                .iter()
                .map(|(name, oid)| format!("{next}/{name} {oid}"))
                .collect();
            expected.sort();
            if installed.lines().ne(expected.iter().map(String::as_str)) {
                return Err(bad("successor checkpoint differs from interrupted inputs"));
            }
        }
        Ok(Some(Interrupted {
            refs,
            conflict: Conflict {
                feature_revision: checkpoint,
                main_revision: main,
                paths,
            },
        }))
    }
    pub(in crate::worker::workspace_sync) fn adopt_conflict(
        &self,
        attempt: &SyncAttempt,
        interrupted: Interrupted,
    ) -> Result<Conflict, CheckoutError> {
        let refs: Vec<_> = interrupted
            .refs
            .iter()
            .map(|(name, oid)| format!("{oid}:refs/forge/workspace/{}/{name}", attempt.lease))
            .collect();
        let mut args = vec![
            "fetch",
            "--atomic",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--",
            ".",
        ];
        args.extend(refs.iter().map(String::as_str));
        self.git(&args)?;
        Ok(interrupted.conflict)
    }
}
