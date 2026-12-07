use std::path::Path;

use super::super::git_repo::*;
use super::super::snapshot::*;
use super::super::*;

impl GitRepositoryProvider {
    /// The unmerged paths of a failed merge, bounded and
    /// validated exactly as the fresh-prepare path requires.
    pub(in crate::publication::publication_clients) fn conflict_paths(
        &mut self,
        repository: &Path,
    ) -> ProviderResult<Vec<String>> {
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
    pub(in crate::publication::publication_clients) fn commit_conflict_evidence(
        &mut self,
        repository: &Path,
    ) -> ProviderResult<()> {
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
}
