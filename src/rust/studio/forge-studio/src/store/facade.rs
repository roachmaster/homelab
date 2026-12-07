//! Synchronous facade over one `forge-postgres` session per Studio operation.

use forge_postgres::boot::DatabaseSessionFactory;

use super::admission;
use super::error::StoreResult;
use super::lease;
use super::rows::BuildRow;
use super::session::SessionSource;

#[derive(Clone)]
pub struct Store {
    source: SessionSource,
}

impl Store {
    pub fn new(dsn: String) -> Store {
        Store {
            source: SessionSource::Dsn(dsn),
        }
    }

    /// Binds an explicit `forge-postgres` `DatabaseSessionFactory` (native or scripted).
    pub fn with_sessions(sessions: DatabaseSessionFactory) -> Store {
        Store {
            source: SessionSource::Factory(sessions),
        }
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
            &self.source,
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
        admission::status(&self.source, project, build_id, after_sequence)
    }

    pub fn cancel(&self, project: &(String, String), build_id: &str) -> StoreResult<BuildRow> {
        admission::cancel(&self.source, project, build_id)
    }

    pub fn claim(&self) -> StoreResult<Option<BuildRow>> {
        lease::claim(&self.source)
    }

    pub fn renew(&self, claim: &BuildRow) -> StoreResult<bool> {
        lease::renew(&self.source, claim)
    }

    pub fn finish(&self, claim: &BuildRow, artifact: Option<(&str, i64)>) -> StoreResult<bool> {
        lease::finish(&self.source, claim, artifact)
    }
}
