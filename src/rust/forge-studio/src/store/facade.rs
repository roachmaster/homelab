//! Synchronous facade over one Studio PostgreSQL connection per call.

use super::admission;
use super::error::StoreResult;
use super::lease;
use super::rows::BuildRow;

#[derive(Clone)]
pub struct Store {
    pub(super) dsn: String,
}

impl Store {
    pub fn new(dsn: String) -> Store {
        Store { dsn }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Preserve the public Studio submission contract and its callers"
    )]
    pub fn submit(
        &self,
        project: &(String, String),
        revision: &str,
        profile: &str,
        key: &str,
        max_builds: i32,
        approved_revision: &str,
        source_recipe: &str,
    ) -> StoreResult<BuildRow> {
        admission::submit(
            &self.dsn,
            project,
            revision,
            profile,
            key,
            max_builds,
            approved_revision,
            source_recipe,
        )
    }

    pub fn status(
        &self,
        project: &(String, String),
        build_id: &str,
        after_sequence: i32,
    ) -> StoreResult<BuildRow> {
        admission::status(&self.dsn, project, build_id, after_sequence)
    }

    pub fn cancel(&self, project: &(String, String), build_id: &str) -> StoreResult<BuildRow> {
        admission::cancel(&self.dsn, project, build_id)
    }

    pub fn claim(&self) -> StoreResult<Option<BuildRow>> {
        lease::claim(&self.dsn)
    }

    pub fn renew(&self, claim: &BuildRow) -> StoreResult<bool> {
        lease::renew(&self.dsn, claim)
    }

    pub fn finish(&self, claim: &BuildRow, artifact: Option<(&str, i64)>) -> StoreResult<bool> {
        lease::finish(&self.dsn, claim, artifact)
    }
}
