//! Submit, status, and cancel for a project's queued builds.

use tokio_postgres::Transaction;
use uuid::Uuid;

use super::error::{StoreError, StoreResult};
use super::history::{build, event, with_events};
use super::rows::{row_to_build, BuildRow};
use super::session::{begin_tx, block_on, finish_tx};
use super::strategies::connect;

#[allow(clippy::too_many_arguments)]
pub(super) fn submit(
    dsn: &str,
    project: &(String, String),
    revision: &str,
    profile: &str,
    key: &str,
    max_builds: i32,
    approved_revision: &str,
    source_recipe: &str,
) -> StoreResult<BuildRow> {
    let (revision, profile, key) = (revision.to_string(), profile.to_string(), key.to_string());
    let (approved_revision, source_recipe) =
        (approved_revision.to_string(), source_recipe.to_string());
    let project = project.clone();
    let dsn = dsn.to_string();
    block_on(async move {
        let mut client = connect(&dsn).await?;
        let mut tx = begin_tx(&mut client, false).await?;
        let result = submit_body(
            &mut tx,
            &project,
            &revision,
            &profile,
            &key,
            max_builds,
            &approved_revision,
            &source_recipe,
        )
        .await;
        finish_tx(tx, result).await
    })
}

pub(super) fn status(
    dsn: &str,
    project: &(String, String),
    build_id: &str,
    after_sequence: i32,
) -> StoreResult<BuildRow> {
    let project = project.clone();
    let build_id = build_id.to_string();
    let dsn = dsn.to_string();
    block_on(async move {
        let mut client = connect(&dsn).await?;
        let mut tx = begin_tx(&mut client, true).await?;
        let result = async {
            let row = build(&mut tx, &project, &build_id, false).await?;
            with_events(&mut tx, row, after_sequence).await
        }
        .await;
        finish_tx(tx, result).await
    })
}

pub(super) fn cancel(
    dsn: &str,
    project: &(String, String),
    build_id: &str,
) -> StoreResult<BuildRow> {
    let project = project.clone();
    let build_id = build_id.to_string();
    let dsn = dsn.to_string();
    block_on(async move {
        let mut client = connect(&dsn).await?;
        let mut tx = begin_tx(&mut client, false).await?;
        let result = async {
            let mut row = build(&mut tx, &project, &build_id, true).await?;
            if row.state == "queued" || row.state == "running" {
                let id = Uuid::parse_str(&build_id)
                    .map_err(|error| StoreError::Db(error.to_string()))?;
                let updated = tx
                    .query_one(
                        "UPDATE forge_game.builds SET state = 'cancelled', \
                         attempt_token = NULL, lease_until = NULL \
                         WHERE build_id = $1 RETURNING *",
                        &[&id],
                    )
                    .await
                    .map_err(|error| StoreError::Db(error.to_string()))?;
                row = row_to_build(&updated);
                event(&mut tx, &build_id, "cancelled").await?;
            }
            with_events(&mut tx, row, 0).await
        }
        .await;
        finish_tx(tx, result).await
    })
}

#[allow(clippy::too_many_arguments)]
async fn submit_body(
    tx: &mut Transaction<'_>,
    project: &(String, String),
    revision: &str,
    profile: &str,
    key: &str,
    max_builds: i32,
    approved_revision: &str,
    source_recipe: &str,
) -> StoreResult<BuildRow> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))",
        &[&project.0, &project.1],
    )
    .await
    .map_err(|error| StoreError::Db(error.to_string()))?;
    let existing = tx
        .query_opt(
            "SELECT * FROM forge_game.builds \
             WHERE node_alias = $1 AND project_alias = $2 AND intent_key = $3 FOR UPDATE",
            &[&project.0, &project.1, &key],
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    if let Some(row) = existing {
        let row = row_to_build(&row);
        if (row.revision.as_str(), row.profile.as_str()) != (revision, profile) {
            return Err(StoreError::rejected(409, "idempotency_conflict"));
        }
        return with_events(tx, row, 0).await;
    }
    if revision != approved_revision {
        return Err(StoreError::rejected(404, "not_found"));
    }
    let count_row = tx
        .query_one(
            "SELECT count(*) AS count FROM forge_game.builds \
             WHERE node_alias = $1 AND project_alias = $2",
            &[&project.0, &project.1],
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    let count: i64 = count_row.get("count");
    if count >= i64::from(max_builds) {
        return Err(StoreError::rejected(429, "capacity"));
    }
    let build_id = Uuid::new_v4();
    let row = tx
        .query_one(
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
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    let row = row_to_build(&row);
    event(tx, &row.build_id, "queued").await?;
    with_events(tx, row, 0).await
}
