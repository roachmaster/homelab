//! Shared connection, role admission, and commit lifecycle for prepared PostgreSQL requests.

use crate::io_client::CrudConnection;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{fs::OpenOptions, io::Read, path::Path, time::Duration};
use tokio_postgres::Transaction;

const PRIVILEGED_ROLE: &str = "
SELECT EXISTS (
    SELECT 1 FROM pg_catalog.pg_roles AS r
     WHERE pg_catalog.pg_has_role(session_user, r.oid, 'MEMBER')
       AND (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls
            OR r.rolname IN ('pg_write_all_data', 'pg_execute_server_program',
                             'pg_read_server_files', 'pg_write_server_files'))
) OR current_user <> session_user";

pub(super) enum NativeError {
    Database(tokio_postgres::Error),
    Unavailable,
    Denied,
    CommitUncertain,
}

#[derive(Clone, Copy)]
pub(super) enum TransactionMode {
    ServerDefault,
    ReadOnly,
    ReadWrite,
}

pub(super) fn transact<T, E: From<NativeError>>(
    connection: &CrudConnection,
    mode: TransactionMode,
    work: impl for<'a, 'db> AsyncFnOnce(&'a Transaction<'db>) -> Result<T, E>,
) -> Result<T, E> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| NativeError::Unavailable)?;
    let mut config = connection.config.clone();
    if let Some(path) = &connection.password_file {
        config.password(read_password(path)?);
    }
    runtime.block_on(async {
        let (mut client, connection) =
            tokio::time::timeout(Duration::from_secs(5), super::open(&config))
                .await
                .map_err(|_| NativeError::Unavailable)?
                .map_err(|_| NativeError::Unavailable)?;
        let driver = tokio::spawn(connection);
        let read_only = matches!(mode, TransactionMode::ReadOnly);
        let transaction = async {
            let privileged: bool = client
                .query_one(PRIVILEGED_ROLE, &[])
                .await
                .map_err(NativeError::Database)?
                .try_get(0)
                .map_err(|_| NativeError::Unavailable)?;
            if privileged {
                return Err(NativeError::Denied.into());
            }
            let tx = match mode {
                TransactionMode::ServerDefault => client.transaction().await,
                _ => {
                    client
                        .build_transaction()
                        .read_only(read_only)
                        .start()
                        .await
                }
            }
            .map_err(NativeError::Database)?;
            let result = work(&tx).await?;
            tx.commit().await.map_err(|error| {
                if !read_only && error.as_db_error().is_none() {
                    NativeError::CommitUncertain
                } else {
                    NativeError::Database(error)
                }
            })?;
            Ok(result)
        };
        let result = match mode {
            TransactionMode::ServerDefault => transaction.await,
            _ => tokio::time::timeout(Duration::from_secs(15), transaction)
                .await
                .unwrap_or_else(|_| {
                    Err(if read_only {
                        NativeError::Unavailable.into()
                    } else {
                        NativeError::CommitUncertain.into()
                    })
                }),
        };
        drop(client);
        driver.abort();
        let _ = driver.await;
        result
    })
}

fn read_password(path: &Path) -> Result<Vec<u8>, NativeError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC);
    let file = options.open(path).map_err(|_| NativeError::Unavailable)?;
    let info = file.metadata().map_err(|_| NativeError::Unavailable)?;
    if !info.is_file() {
        return Err(NativeError::Unavailable);
    }
    #[cfg(unix)]
    if info.permissions().mode() & 0o027 != 0 {
        return Err(NativeError::Unavailable);
    }
    let mut bytes = Vec::new();
    file.take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| NativeError::Unavailable)?;
    if bytes.is_empty() || bytes.len() > 4096 || bytes.contains(&0) {
        return Err(NativeError::Unavailable);
    }
    Ok(bytes)
}
