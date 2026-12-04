//! Validates and prepares the trusted PostgreSQL connection profile at bootstrap.

use crate::io_client::CrudConnection;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio_postgres::config::Host;

pub(super) fn prepare(
    mut config: tokio_postgres::Config,
    password_file: Option<PathBuf>,
    application: &str,
) -> Option<Arc<CrudConnection>> {
    let single_host = match config.get_hosts() {
        [Host::Unix(path)] => path.is_absolute(),
        [Host::Tcp(host)] => {
            matches!(host.as_str(), "127.0.0.1" | "::1")
                || (password_file.is_some() && crate::util::is_service_dns(host))
        }
        _ => false,
    };
    if !single_host
        || !config.get_hostaddrs().is_empty()
        || config.get_user().is_none()
        || config.get_dbname().is_none()
        || password_file
            .as_ref()
            .is_some_and(|path| !path.is_absolute() || config.get_password().is_some())
    {
        return None;
    }
    config.connect_timeout(Duration::from_secs(3))
        .application_name(application)
        .options("-c search_path=pg_catalog -c statement_timeout=5000 -c lock_timeout=2000 -c idle_in_transaction_session_timeout=10000");
    Some(Arc::new(CrudConnection {
        config,
        password_file,
    }))
}
