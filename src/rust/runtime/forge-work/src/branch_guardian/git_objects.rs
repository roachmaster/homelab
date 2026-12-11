//! Local Git object construction and verification using the bounded Git client.

use super::{valid_oid, GuardianError, Revision};
use forge_clients::git::GitOps;
use std::path::Path;

/// Create and read back the rollback commit before a ref writer can publish it.
pub fn tree_exact_revert_commit(
    git: &dyn GitOps,
    repository: &Path,
    head_oid: &str,
    healthy_tree: &str,
) -> Result<Revision, GuardianError> {
    if !valid_oid(head_oid) || !valid_oid(healthy_tree) {
        return Err(GuardianError::Contract);
    }
    let run = |args: &[&str]| {
        git.run_bytes(repository, args)
            .map_err(|_| GuardianError::Port)
            .and_then(|bytes| String::from_utf8(bytes).map_err(|_| GuardianError::Contract))
    };
    let oid = run(&[
        "--no-replace-objects",
        "-c",
        "user.name=Forge Branch Guardian",
        "-c",
        "user.email=forge-branch-guardian@localhost",
        "commit-tree",
        healthy_tree,
        "-p",
        head_oid,
        "-m",
        "Restore the healthy Forge branch tree",
    ])?;
    let oid = oid.trim();
    if !valid_oid(oid) {
        return Err(GuardianError::Contract);
    }
    let observed = run(&["--no-replace-objects", "show", "-s", "--format=%T %P", oid])?;
    let mut fields = observed.split_whitespace();
    if fields.next() != Some(healthy_tree)
        || fields.next() != Some(head_oid)
        || fields.next().is_some()
    {
        return Err(GuardianError::Contract);
    }
    Ok(Revision {
        oid: oid.to_owned(),
        tree: healthy_tree.to_owned(),
    })
}
