//! Build lookup and append-only event history on `forge_game`.

use forge_postgres::Tx;
use uuid::Uuid;

use super::error::{StoreError, StoreResult};
use super::rows::{row_to_build, BuildRow, EventRow};
use super::session::{db_error, execute, query, query_opt};

pub(super) fn event(tx: &mut Tx<'_, '_>, build_id: &str, state: &str) -> StoreResult<()> {
    let id = Uuid::parse_str(build_id).map_err(db_error)?;
    execute(
        tx,
        "INSERT INTO forge_game.build_events (build_id, sequence, state) \
         SELECT $1, COALESCE(MAX(sequence), 0) + 1, $2 \
         FROM forge_game.build_events WHERE build_id = $1",
        &[&id, &state],
    )?;
    Ok(())
}

pub(super) fn build(
    tx: &mut Tx<'_, '_>,
    project: &(String, String),
    build_id: &str,
    lock: bool,
) -> StoreResult<BuildRow> {
    let id = Uuid::parse_str(build_id).map_err(|_| StoreError::rejected(404, "not_found"))?;
    let sql = if lock {
        "SELECT * FROM forge_game.builds \
         WHERE node_alias = $1 AND project_alias = $2 AND build_id = $3 FOR UPDATE"
    } else {
        "SELECT * FROM forge_game.builds \
         WHERE node_alias = $1 AND project_alias = $2 AND build_id = $3"
    };
    let row = query_opt(tx, sql, &[&project.0, &project.1, &id])?
        .ok_or_else(|| StoreError::rejected(404, "not_found"))?;
    row_to_build(&row)
}

pub(super) fn with_events(
    tx: &mut Tx<'_, '_>,
    mut row: BuildRow,
    after_sequence: i32,
) -> StoreResult<BuildRow> {
    let id = Uuid::parse_str(&row.build_id).map_err(db_error)?;
    let rows = query(
        tx,
        "SELECT sequence, state FROM forge_game.build_events \
         WHERE build_id = $1 AND sequence > $2 ORDER BY sequence LIMIT 50",
        &[&id, &after_sequence],
    )?;
    row.events = rows
        .iter()
        .map(|row| {
            Ok(EventRow {
                sequence: row.try_get("sequence").map_err(db_error)?,
                state: row.try_get("state").map_err(db_error)?,
            })
        })
        .collect::<StoreResult<Vec<_>>>()?;
    Ok(row)
}
