//! Build and event rows decoded from `forge_game`.

#[cfg(feature = "server")]
use uuid::Uuid;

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
pub(super) fn row_to_build(row: &tokio_postgres::Row) -> BuildRow {
    let build_id: Uuid = row.get("build_id");
    let attempt_token: Option<Uuid> = row.get("attempt_token");
    BuildRow {
        build_id: build_id.to_string(),
        node_alias: row.get("node_alias"),
        project_alias: row.get("project_alias"),
        revision: row.get("revision"),
        profile: row.get("profile"),
        source_recipe: row.get("source_recipe"),
        intent_key: row.get("intent_key"),
        state: row.get("state"),
        attempts: row.get("attempts"),
        attempt_token: attempt_token.map(|token| token.to_string()),
        artifact_digest: row.get("artifact_digest"),
        artifact_bytes: row.get::<_, Option<i32>>("artifact_bytes").map(i64::from),
        events: Vec::new(),
    }
}
