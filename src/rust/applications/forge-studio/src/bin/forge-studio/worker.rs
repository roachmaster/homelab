//! Claims, builds, and publishes Studio artifacts under an active store lease.

use forge_core::io_client::IoClient;
use forge_studio::artifact;
use forge_studio::boot::{StudioStoreRequest, StudioStoreResponse};
use forge_studio::service::{Catalog, Project, PROFILE};
use forge_studio::store::{BuildRow, Store, StoreError};
use std::path::Path;
use std::time::Duration;

/// Run the production worker with the PostgreSQL and artifact adapters.
pub(super) fn run(store: &Store, catalog: &Catalog, directory: &Path) {
    loop {
        let pause = poll(
            store,
            catalog,
            |project, revision| artifact::build(&project.repository, revision, &project.directory),
            |content| artifact::publish(directory, content),
        );
        if let Some(pause) = pause {
            std::thread::sleep(pause);
        }
    }
}

pub(super) fn poll(
    store: &impl IoClient<
        Request = StudioStoreRequest,
        Response = StudioStoreResponse,
        Error = StoreError,
    >,
    catalog: &Catalog,
    build: impl FnOnce(&Project, &str) -> Result<Vec<u8>, String>,
    publish: impl FnOnce(&[u8]) -> Result<(String, i64), String>,
) -> Option<Duration> {
    let claim = match store.execute(StudioStoreRequest::Claim) {
        Ok(StudioStoreResponse::Build(Some(claim))) => claim,
        Err(StoreError::Db(_)) => return Some(Duration::from_secs(2)),
        _ => return Some(Duration::from_secs(1)),
    };
    let finish = |claim: BuildRow, artifact: Option<(String, i64)>| {
        let _ = store.execute(StudioStoreRequest::Finish {
            claim: Box::new(claim),
            artifact,
        });
    };
    let key = (claim.node_alias.clone(), claim.project_alias.clone());
    let approved = catalog.projects.get(&key).filter(|project| {
        claim.profile == PROFILE && claim.source_recipe == project.source_recipe()
    });
    let Some(project) = approved else {
        finish(claim, None);
        return None;
    };
    let Ok(content) = build(project, &claim.revision) else {
        finish(claim, None);
        return None;
    };
    if matches!(
        store.execute(StudioStoreRequest::Renew(Box::new(claim.clone()))),
        Ok(StudioStoreResponse::LeaseUpdated(true))
    ) {
        finish(claim, publish(&content).ok());
    }
    None
}

#[cfg(test)]
#[path = "worker_test.rs"]
mod tests;
