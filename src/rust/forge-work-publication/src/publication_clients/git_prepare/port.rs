use forge_work_worker::review_ports::{ReviewError, ReviewGitPort, ReviewSnapshot};
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::super::git_repo::*;
use super::super::snapshot::*;
use super::super::*;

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
