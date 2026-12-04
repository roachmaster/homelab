//! Native PostgreSQL dial for an already prepared driver configuration.

use tokio_postgres::{tls::NoTlsStream, Client, Config, Connection, Error, NoTls, Socket};

/// Opens a prepared session; the caller owns and must drive the returned connection.
pub async fn open(config: &Config) -> Result<(Client, Connection<Socket, NoTlsStream>), Error> {
    config.connect(NoTls).await
}
