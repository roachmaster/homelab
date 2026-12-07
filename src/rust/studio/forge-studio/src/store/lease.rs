//! Claim, renew, and finish the worker lease on a running build.

use forge_postgres::Tx;
use uuid::Uuid;

use super::error::StoreResult;
use super::history::event;
use super::rows::{row_to_build, BuildRow};
use super::session::{db_error, execute, query, query_one, query_opt, run_tx, SessionSource};

pub const MAX_ATTEMPTS: i32 = 3;
pub const LEASE_SECONDS: i32 = 30;

pub(super) fn claim(source: &SessionSource) -> StoreResult<Option<BuildRow>> {
    run_tx(source, false, claim_body)
}

pub(super) fn renew(source: &SessionSource, claim: &BuildRow) -> StoreResult<bool> {
    run_tx(source, false, |tx| {
        let id = Uuid::parse_str(&claim.build_id).map_err(db_error)?;
        let token = claim
            .attempt_token
            .as_deref()
            .and_then(|value| Uuid::parse_str(value).ok());
        let changed = execute(
            tx,
            "UPDATE forge_game.builds \
             SET lease_until = clock_timestamp() + $1 * INTERVAL '1 second' \
             WHERE build_id = $2 AND attempt_token = $3 AND state = 'running' \
             AND lease_until > clock_timestamp()",
            &[&LEASE_SECONDS, &id, &token],
        )?;
        Ok(changed == 1)
    })
}

pub(super) fn finish(
    source: &SessionSource,
    claim: &BuildRow,
    artifact: Option<(&str, i64)>,
) -> StoreResult<bool> {
    run_tx(source, false, |tx| {
        let state = if artifact.is_some() {
            "succeeded"
        } else {
            "failed"
        };
        let (digest, size) = match artifact {
            Some((digest, size)) => (Some(digest), Some(size as i32)),
            None => (None, None),
        };
        let id = Uuid::parse_str(&claim.build_id).map_err(db_error)?;
        let token = claim
            .attempt_token
            .as_deref()
            .and_then(|value| Uuid::parse_str(value).ok());
        let changed = execute(
            tx,
            "UPDATE forge_game.builds SET state = $1, artifact_digest = $2, \
             artifact_bytes = $3, attempt_token = NULL, lease_until = NULL \
             WHERE build_id = $4 AND attempt_token = $5 AND state = 'running' \
             AND lease_until > clock_timestamp()",
            &[&state, &digest, &size, &id, &token],
        )?;
        if changed != 1 {
            return Ok(false);
        }
        event(tx, &claim.build_id, state)?;
        Ok(true)
    })
}

fn claim_body(tx: &mut Tx<'_, '_>) -> StoreResult<Option<BuildRow>> {
    let expired = query(
        tx,
        "SELECT build_id, attempts FROM forge_game.builds \
         WHERE state = 'running' AND lease_until <= clock_timestamp() \
         ORDER BY lease_until, build_id LIMIT 32 FOR UPDATE SKIP LOCKED",
        &[],
    )?;
    for row in &expired {
        let id: Uuid = row.try_get("build_id").map_err(db_error)?;
        let attempts: i32 = row.try_get("attempts").map_err(db_error)?;
        let state = if attempts >= MAX_ATTEMPTS {
            "failed"
        } else {
            "queued"
        };
        execute(
            tx,
            "UPDATE forge_game.builds SET state = $1, \
             attempt_token = NULL, lease_until = NULL WHERE build_id = $2",
            &[&state, &id],
        )?;
        event(tx, &id.to_string(), state)?;
    }
    let next = query_opt(
        tx,
        "SELECT build_id FROM forge_game.builds \
         WHERE state = 'queued' ORDER BY created_at, build_id LIMIT 1 \
         FOR UPDATE SKIP LOCKED",
        &[],
    )?;
    let Some(next) = next else { return Ok(None) };
    let id: Uuid = next.try_get("build_id").map_err(db_error)?;
    let token = Uuid::new_v4();
    let claim = query_one(
        tx,
        "UPDATE forge_game.builds \
         SET state = 'running', attempts = attempts + 1, attempt_token = $1, \
         lease_until = clock_timestamp() + $2 * INTERVAL '1 second' \
         WHERE build_id = $3 RETURNING *",
        &[&token, &LEASE_SECONDS, &id],
    )?;
    let claim = row_to_build(&claim)?;
    event(tx, &claim.build_id, "running")?;
    Ok(Some(claim))
}
