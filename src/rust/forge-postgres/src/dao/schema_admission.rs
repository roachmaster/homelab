//! Check the binary's compiled-in database contract before exposing the session.
use crate::error::AdapterError;
use crate::io_client::StatementClient;
use crate::tx::Tx;

pub(crate) const REQUIRED_MIGRATION: i32 = 78;
pub(crate) const BINARY_ABI: i32 = 1;
pub(crate) const ADMIT: &str = "SELECT forge_schema_api.admit($1,$2)";

pub(crate) fn admit(statements: &mut dyn StatementClient) -> Result<(), AdapterError> {
    let state =
        Tx::new(statements).call_scalar::<String>(ADMIT, &[&REQUIRED_MIGRATION, &BINARY_ABI])?;
    verify_status(state.as_deref())
}

pub(crate) fn managed_role(user: &str) -> bool {
    matches!(
        user,
        "forge_agent"
            | "forge_coding_worker"
            | "forge_coding_reconciler"
            | "forge_gpu_worker"
            | "forge_event_relay"
            | "forge_workspace_supervisor"
            | "forge_pg_proxy"
            | "muse_proxy_writer"
    )
}

pub(crate) fn verify_status(state: Option<&str>) -> Result<(), AdapterError> {
    match state {
        Some("ready") => Ok(()),
        Some("migrating") => Err(AdapterError::Unavailable(
            "schema migration in progress".into(),
        )),
        Some("migration_required") => Err(AdapterError::Unavailable(
            "required schema migration has not committed".into(),
        )),
        Some("forward_repair") => Err(AdapterError::Protocol(
            "schema contract requires a forward binary repair".into(),
        )),
        _ => Err(AdapterError::Protocol(
            "invalid schema admission response".into(),
        )),
    }
}
