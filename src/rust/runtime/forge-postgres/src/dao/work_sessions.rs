//! Transaction envelopes, advisory locks, and notifications for work stores.

use tokio_postgres::types::ToSql;

use crate::work_common::{work_err, ADVISORY_LOCK_SALT, NOTIFY_CHANNEL};

pub(crate) fn run_tx<T>(
    store: &crate::work_store::PgWorkStore,
    body: impl FnOnce(&mut crate::tx::Tx<'_, '_>) -> Result<T, forge_work::WorkError>,
) -> Result<T, forge_work::WorkError> {
    store
        .transactions
        .run_work(crate::io_client::TransactionMode::Default, body)
}

pub(crate) fn run_read_tx<T>(
    store: &crate::work_store::PgWorkStore,
    body: impl FnOnce(&mut crate::tx::Tx<'_, '_>) -> Result<T, forge_work::WorkError>,
) -> Result<T, forge_work::WorkError> {
    store
        .transactions
        .run_work(crate::io_client::TransactionMode::RepeatableRead, body)
}

/// Python's sha256_canonical: the SHA-256 hex of the canonical JSON
/// encoding - object keys sorted at every depth, `,`/`:` separators,
/// non-ASCII as raw UTF-8. The writer is hand-rolled so the byte shape
/// never depends on serde_json's Map ordering.
pub(crate) fn advisory_lock(
    tx: &mut crate::tx::Tx<'_, '_>,
    owner: &str,
    project_alias: &str,
) -> Result<(), forge_work::WorkError> {
    let scope = format!("{owner}\n{project_alias}");
    let params: &[&(dyn ToSql + Sync)] = &[&scope, &ADVISORY_LOCK_SALT];
    tx.call_void(
        "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1::text, $2::bigint))",
        params,
    )
    .map_err(work_err)
}

/// Signals the job channel (pg_notify with NOTIFY_CHANNEL).
pub(crate) fn notify(tx: &mut crate::tx::Tx<'_, '_>) -> Result<(), forge_work::WorkError> {
    let params: &[&(dyn ToSql + Sync)] = &[&NOTIFY_CHANNEL];
    tx.call_void("SELECT pg_catalog.pg_notify($1, '')", params)
        .map_err(work_err)
}
