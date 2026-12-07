//! Schema admission for transports that own an asynchronous PostgreSQL connection.
use crate::dao::schema_admission::{self, ADMIT, BINARY_ABI, REQUIRED_MIGRATION};
use crate::error::AdapterError;
use std::time::Duration;
use tokio_postgres::GenericClient;

pub(super) async fn check(client: &impl GenericClient, role: &str) -> Result<(), AdapterError> {
    if !schema_admission::managed_role(role) {
        return Ok(());
    }
    let row = tokio::time::timeout(
        Duration::from_secs(5),
        client.query_one(ADMIT, &[&REQUIRED_MIGRATION, &BINARY_ABI]),
    )
    .await
    .map_err(|_| AdapterError::Unavailable("schema admission timed out".into()))??;
    schema_admission::verify_status(row.try_get::<_, Option<&str>>(0)?)
}
