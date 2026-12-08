//! Build and event rows decoded from `forge_game`.

#[cfg(feature = "server")]
use forge_postgres::io_client::{ColumnError, DatabaseRow};
#[cfg(feature = "server")]
use uuid::Uuid;

#[cfg(feature = "server")]
use super::error::{StoreError, StoreResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub sequence: i32,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRow {
    pub build_id: String,
    pub node_alias: String,
    pub project_alias: String,
    pub revision: String,
    pub profile: String,
    pub source_recipe: String,
    pub intent_key: String,
    pub state: String,
    pub attempts: i32,
    pub attempt_token: Option<String>,
    pub artifact_digest: Option<String>,
    pub artifact_bytes: Option<i64>,
    pub events: Vec<EventRow>,
}

#[cfg(feature = "server")]
pub(super) fn row_to_build(row: &DatabaseRow) -> StoreResult<BuildRow> {
    let col = |error: ColumnError| StoreError::Db(error.to_string());
    let build_id: Uuid = row.try_get("build_id").map_err(col)?;
    let attempt_token: Option<Uuid> = row.try_get("attempt_token").map_err(col)?;
    let artifact_bytes: Option<i32> = row.try_get("artifact_bytes").map_err(col)?;
    Ok(BuildRow {
        build_id: build_id.to_string(),
        node_alias: row.try_get("node_alias").map_err(col)?,
        project_alias: row.try_get("project_alias").map_err(col)?,
        revision: row.try_get("revision").map_err(col)?,
        profile: row.try_get("profile").map_err(col)?,
        source_recipe: row.try_get("source_recipe").map_err(col)?,
        intent_key: row.try_get("intent_key").map_err(col)?,
        state: row.try_get("state").map_err(col)?,
        attempts: row.try_get("attempts").map_err(col)?,
        attempt_token: attempt_token.map(|token| token.to_string()),
        artifact_digest: row.try_get("artifact_digest").map_err(col)?,
        artifact_bytes: artifact_bytes.map(i64::from),
        events: Vec::new(),
    })
}
