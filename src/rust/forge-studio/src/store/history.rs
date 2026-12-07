//! Build lookup and append-only event history on `forge_game`.

use tokio_postgres::Transaction;
use uuid::Uuid;

use super::error::{StoreError, StoreResult};
use super::rows::{row_to_build, BuildRow, EventRow};

pub(super) async fn event(tx: &mut Transaction<'_>, build_id: &str, state: &str) -> StoreResult<()> {
    let id = Uuid::parse_str(build_id).map_err(|error| StoreError::Db(error.to_string()))?;
    tx.execute(
        "INSERT INTO forge_game.build_events (build_id, sequence, state) \
         SELECT $1, COALESCE(MAX(sequence), 0) + 1, $2 \
         FROM forge_game.build_events WHERE build_id = $1",
        &[&id, &state],
    )
    .await
    .map_err(|error| StoreError::Db(error.to_string()))?;
    Ok(())
}

pub(super) async fn build(
    tx: &mut Transaction<'_>,
    project: &(String, String),
    build_id: &str,
    lock: bool,
) -> StoreResult<BuildRow> {
    let id = Uuid::parse_str(build_id).map_err(|_| StoreError::rejected(404, "not_found"))?;
    let query = format!(
        "SELECT * FROM forge_game.builds \
         WHERE node_alias = $1 AND project_alias = $2 AND build_id = $3{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let row = tx
        .query_opt(&query, &[&project.0, &project.1, &id])
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    row.map(|row| row_to_build(&row))
        .ok_or_else(|| StoreError::rejected(404, "not_found"))
}

pub(super) async fn with_events(
    tx: &mut Transaction<'_>,
    mut row: BuildRow,
    after_sequence: i32,
) -> StoreResult<BuildRow> {
    let id = Uuid::parse_str(&row.build_id).map_err(|error| StoreError::Db(error.to_string()))?;
    let rows = tx
        .query(
            "SELECT sequence, state FROM forge_game.build_events \
             WHERE build_id = $1 AND sequence > $2 ORDER BY sequence LIMIT 50",
            &[&id, &after_sequence],
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    row.events = rows
        .iter()
        .map(|row| EventRow {
            sequence: row.get("sequence"),
            state: row.get("state"),
        })
        .collect();
    Ok(row)
}
