//! Prepares the Studio role's native PostgreSQL session for a single operation.

use crate::store::{StoreError, StoreResult};
use std::str::FromStr;
use tokio_postgres::{Client, Config};

pub(crate) async fn connect(dsn: &str) -> StoreResult<Client> {
    let mut config = Config::from_str(dsn).map_err(|error| StoreError::Db(error.to_string()))?;
    config
        .application_name("forge-studio")
        .options("-c statement_timeout=5000 -c lock_timeout=4000");
    let connect = forge_postgres::open_native_session(&config);
    let (client, connection) = tokio::time::timeout(std::time::Duration::from_secs(4), connect)
        .await
        .map_err(|_| StoreError::Db("connection timed out".to_string()))?
        .map_err(|error| StoreError::Db(error.to_string()))?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok(client)
}
