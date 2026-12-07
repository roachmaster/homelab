//! Constructs peer, review, and workspace providers with separately scoped sessions.

use crate::candidate_source::{PeerCandidateSource, ReviewCandidateSource};
use crate::context_providers::{
    BuildContextProvider, CandidateSources, PeerContextProvider, ReviewContextProvider,
    SourceRevisions,
};
use crate::worker::WorkerApi;
use forge_work::worker::error::WorkerError;
use forge_work::worker::ports_worker::{PeerContextPort, ReviewContextPort};

use std::sync::Arc;

use forge_work::worker::config::WorkerConfig;
use forge_work::worker::worker::{PeerContextFactory, ReviewContextFactory};

pub type ConnectFn = Arc<dyn Fn() -> Result<WorkerApi, WorkerError> + Send + Sync>;

pub fn peer_context_factory(connect: ConnectFn) -> PeerContextFactory {
    Box::new(move |config: &WorkerConfig| {
        let api = (connect)().ok()?;
        let source = PeerCandidateSource {
            state_root: config.state_root.clone(),
            projects: config.projects.clone(),
            git: Box::new(forge_work::worker::ports_runtime::CommandGitRunner::default()),
        };
        Some(Box::new(PeerContextProvider::new(
            api,
            Some(source),
            Box::new(forge_work::worker::ports_runtime::CommandGitRunner::default()),
        )) as Box<dyn PeerContextPort>)
    })
}

pub fn review_context_factory(connect: ConnectFn) -> ReviewContextFactory {
    Box::new(move |config: &WorkerConfig| {
        let api = (connect)().ok()?;
        let build = config.build_results_root.as_ref().and_then(|results| {
            (connect)()
                .ok()
                .map(|build_api| BuildContextProvider::new(build_api, &config.state_root, results))
        });
        Some(Box::new(ReviewContextProvider::new(
            api,
            build,
            Box::new(forge_work::worker::ports_runtime::CommandGitRunner::default()),
        )) as Box<dyn ReviewContextPort>)
    })
}

/// The default workspace factory with both delegated providers
/// wired (the E6 factory default leaves them None).
pub fn workspace_factory(connect: ConnectFn) -> forge_work::worker::worker::WorkspaceFactory {
    Box::new(move |config: &WorkerConfig| {
        let api = (connect)()?;
        let candidate = ReviewCandidateSource {
            state_root: config.state_root.clone(),
            git: Box::new(forge_work::worker::ports_runtime::CommandGitRunner::default()),
        };
        Ok(Box::new(
            forge_work::worker::workspace_provider::WorkspaceProvider::new(
                config.clone(),
                Box::new(forge_work::worker::ports_runtime::CommandGitRunner::default()),
                Some(Box::new(CandidateSources(candidate))),
                Some(Box::new(SourceRevisions(api))),
            ),
        )
            as Box<
                dyn forge_work::worker::ports_runtime::WorkspacePort,
            >)
    })
}
