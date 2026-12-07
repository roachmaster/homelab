//! Adapts reviewed sources and merged revisions to the workspace provider ports.

use std::path::Path;

use forge_work::worker::error::WorkerError;
use forge_work::worker::lease::Lease;

use crate::candidate_source::ReviewCandidateSource;
use crate::worker::WorkerApi;
use crate::worker_adapter::map_err;

/// The workspace provider's candidate-source port over the
/// repair candidate source (work_candidate_source).
pub struct CandidateSources(pub ReviewCandidateSource);

impl forge_work::worker::workspace_provider::CandidateSourcePort for CandidateSources {
    fn ensure(&mut self, lease: &Lease, repository: &Path) -> Result<(), WorkerError> {
        self.0.ensure(lease, repository)
    }
}

/// The workspace provider's source-revision port over the
/// worker API's durable merged heads.
pub struct SourceRevisions(pub WorkerApi);

impl forge_work::worker::workspace_provider::SourceRevisionPort for SourceRevisions {
    fn projects(&mut self) -> Result<Vec<(String, String)>, WorkerError> {
        self.0.project_revisions().map_err(map_err)
    }
}
