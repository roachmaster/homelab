//! Submit, status, and cancel for a project's queued builds.

use forge_postgres::Tx;
use uuid::Uuid;

use super::error::{StoreError, StoreResult};
use super::history::{build, event, with_events};
use super::rows::{row_to_build, BuildRow};
use super::session::{db_error, execute, query_one, query_opt, run_tx, SessionSource};

#[allow(clippy::too_many_arguments)]
pub(super) fn submit(
    source: &SessionSource,
    project: &(String, String),
    revision: &str,
    profile: &str,
    key: &str,
    max_builds: i32,
    approved_revision: &str,
    source_recipe: &str,
) -> StoreResult<BuildRow> {
    run_tx(source, false, |tx| {
        submit_body(
            tx,
            project,
            revision,
            profile,
            key,
            max_builds,
            approved_revision,
            source_recipe,
        )
    })
}

pub(super) fn status(
    source: &SessionSource,
    project: &(String, String),
    build_id: &str,
    after_sequence: i32,
) -> StoreResult<BuildRow> {
    run_tx(source, true, |tx| {
        let row = build(tx, project, build_id, false)?;
        with_events(tx, row, after_sequence)
    })
}

pub(super) fn cancel(
    source: &SessionSource,
    project: &(String, String),
    build_id: &str,
) -> StoreResult<BuildRow> {
    run_tx(source, false, |tx| {
        let mut row = build(tx, project, build_id, true)?;
        if row.state == "queued" || row.state == "running" {
            let id = Uuid::parse_str(build_id).map_err(db_error)?;
            let updated = query_one(
                tx,
                "UPDATE forge_game.builds SET state = 'cancelled', \
                 attempt_token = NULL, lease_until = NULL \
                 WHERE build_id = $1 RETURNING *",
                &[&id],
            )?;
            row = row_to_build(&updated)?;
            event(tx, build_id, "cancelled")?;
        }
        with_events(tx, row, 0)
    })
}

#[allow(clippy::too_many_arguments)]
fn submit_body(
    tx: &mut Tx<'_, '_>,
    project: &(String, String),
    revision: &str,
    profile: &str,
    key: &str,
    max_builds: i32,
    approved_revision: &str,
    source_recipe: &str,
) -> StoreResult<BuildRow> {
    execute(
        tx,
        "SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))",
        &[&project.0, &project.1],
    )?;
    let existing = query_opt(
        tx,
        "SELECT * FROM forge_game.builds \
         WHERE node_alias = $1 AND project_alias = $2 AND intent_key = $3 FOR UPDATE",
        &[&project.0, &project.1, &key],
    )?;
    if let Some(row) = existing {
        let row = row_to_build(&row)?;
        if (row.revision.as_str(), row.profile.as_str()) != (revision, profile) {
            return Err(StoreError::rejected(409, "idempotency_conflict"));
        }
        return with_events(tx, row, 0);
    }
    if revision != approved_revision {
        return Err(StoreError::rejected(404, "not_found"));
    }
    let count_row = query_one(
        tx,
        "SELECT count(*) AS count FROM forge_game.builds \
         WHERE node_alias = $1 AND project_alias = $2",
        &[&project.0, &project.1],
    )?;
    let count: i64 = count_row.try_get("count").map_err(db_error)?;
    if count >= i64::from(max_builds) {
        return Err(StoreError::rejected(429, "capacity"));
    }
    let build_id = Uuid::new_v4();
    let row = query_one(
        tx,
        "INSERT INTO forge_game.builds \
         (build_id, node_alias, project_alias, revision, profile, source_recipe, intent_key, state) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'queued') RETURNING *",
        &[
            &build_id,
            &project.0,
            &project.1,
            &revision,
            &profile,
            &source_recipe,
            &key,
        ],
    )?;
    let row = row_to_build(&row)?;
    event(tx, &row.build_id, "queued")?;
    with_events(tx, row, 0)
}
