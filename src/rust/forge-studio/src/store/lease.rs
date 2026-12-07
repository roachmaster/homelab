//! Claim, renew, and finish the worker lease on a running build.

use tokio_postgres::Transaction;
use uuid::Uuid;

use super::error::{StoreError, StoreResult};
use super::history::event;
use super::rows::{row_to_build, BuildRow};
use super::session::{begin_tx, block_on, finish_tx};
use super::strategies::connect;

pub const MAX_ATTEMPTS: i32 = 3;
pub const LEASE_SECONDS: i32 = 30;

pub(super) fn claim(dsn: &str) -> StoreResult<Option<BuildRow>> {
    let dsn = dsn.to_string();
    block_on(async move {
        let mut client = connect(&dsn).await?;
        let mut tx = begin_tx(&mut client, false).await?;
        let result = claim_body(&mut tx).await;
        finish_tx(tx, result).await
    })
}

pub(super) fn renew(dsn: &str, claim: &BuildRow) -> StoreResult<bool> {
    let claim = claim.clone();
    let dsn = dsn.to_string();
    block_on(async move {
        let mut client = connect(&dsn).await?;
        let tx = begin_tx(&mut client, false).await?;
        let result = async {
            let id = Uuid::parse_str(&claim.build_id)
                .map_err(|error| StoreError::Db(error.to_string()))?;
            let token = claim
                .attempt_token
                .as_deref()
                .and_then(|value| Uuid::parse_str(value).ok());
            let changed = tx
                .execute(
                    "UPDATE forge_game.builds \
                     SET lease_until = clock_timestamp() + $1 * INTERVAL '1 second' \
                     WHERE build_id = $2 AND attempt_token = $3 AND state = 'running' \
                     AND lease_until > clock_timestamp()",
                    &[&LEASE_SECONDS, &id, &token],
                )
                .await
                .map_err(|error| StoreError::Db(error.to_string()))?;
            Ok(changed == 1)
        }
        .await;
        finish_tx(tx, result).await
    })
}

pub(super) fn finish(
    dsn: &str,
    claim: &BuildRow,
    artifact: Option<(&str, i64)>,
) -> StoreResult<bool> {
    let claim = claim.clone();
    let artifact = artifact.map(|(digest, size)| (digest.to_string(), size));
    let dsn = dsn.to_string();
    block_on(async move {
        let mut client = connect(&dsn).await?;
        let mut tx = begin_tx(&mut client, false).await?;
        let result = async {
            let state = if artifact.is_some() {
                "succeeded"
            } else {
                "failed"
            };
            let (digest, size) = match &artifact {
                Some((digest, size)) => (Some(digest.clone()), Some(*size as i32)),
                None => (None, None),
            };
            let id = Uuid::parse_str(&claim.build_id)
                .map_err(|error| StoreError::Db(error.to_string()))?;
            let token = claim
                .attempt_token
                .as_deref()
                .and_then(|value| Uuid::parse_str(value).ok());
            let changed = tx
                .execute(
                    "UPDATE forge_game.builds SET state = $1, artifact_digest = $2, \
                     artifact_bytes = $3, attempt_token = NULL, lease_until = NULL \
                     WHERE build_id = $4 AND attempt_token = $5 AND state = 'running' \
                     AND lease_until > clock_timestamp()",
                    &[&state, &digest, &size, &id, &token],
                )
                .await
                .map_err(|error| StoreError::Db(error.to_string()))?;
            if changed != 1 {
                return Ok(false);
            }
            event(&mut tx, &claim.build_id, state).await?;
            Ok(true)
        }
        .await;
        finish_tx(tx, result).await
    })
}

async fn claim_body(tx: &mut Transaction<'_>) -> StoreResult<Option<BuildRow>> {
    let expired = tx
        .query(
            "SELECT build_id, attempts FROM forge_game.builds \
             WHERE state = 'running' AND lease_until <= clock_timestamp() \
             ORDER BY lease_until, build_id LIMIT 32 FOR UPDATE SKIP LOCKED",
            &[],
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    for row in &expired {
        let id: Uuid = row.get("build_id");
        let attempts: i32 = row.get("attempts");
        let state = if attempts >= MAX_ATTEMPTS {
            "failed"
        } else {
            "queued"
        };
        tx.execute(
            "UPDATE forge_game.builds SET state = $1, \
             attempt_token = NULL, lease_until = NULL WHERE build_id = $2",
            &[&state, &id],
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
        event(tx, &id.to_string(), state).await?;
    }
    let next = tx
        .query_opt(
            "SELECT build_id FROM forge_game.builds \
             WHERE state = 'queued' ORDER BY created_at, build_id LIMIT 1 \
             FOR UPDATE SKIP LOCKED",
            &[],
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    let Some(next) = next else { return Ok(None) };
    let id: Uuid = next.get("build_id");
    let token = Uuid::new_v4();
    let claim = tx
        .query_one(
            "UPDATE forge_game.builds \
             SET state = 'running', attempts = attempts + 1, attempt_token = $1, \
             lease_until = clock_timestamp() + $2 * INTERVAL '1 second' \
             WHERE build_id = $3 RETURNING *",
            &[&token, &LEASE_SECONDS, &id],
        )
        .await
        .map_err(|error| StoreError::Db(error.to_string()))?;
    let claim = row_to_build(&claim);
    event(tx, &claim.build_id, "running").await?;
    Ok(Some(claim))
}
