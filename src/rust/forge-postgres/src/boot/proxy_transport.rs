//! Composes the proxy's admitted query and notification transports.

use std::sync::Arc;

use crate::io_client::{PgProxyDatabase, ProxyNotificationClient, ProxyQueryClient};
use crate::proxy::{passwords, ProxyConfig, ProxyError};

pub(crate) fn proxy_clients(
    config: ProxyConfig,
) -> Result<(Arc<ProxyQueryClient>, Arc<dyn ProxyNotificationClient>), ProxyError> {
    let passwords = passwords(&config)?;
    let database = Arc::new(PgProxyDatabase::new(config, passwords)?);
    Ok((database.clone(), database))
}
