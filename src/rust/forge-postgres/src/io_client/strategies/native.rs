//! Executes the DAO's prepared query in a short-lived PostgreSQL transaction.

use crate::io_client::{CrudParameter, CrudQuery};
use crate::task::{CrudError, CrudRow};
use crate::util::FIELD_BYTES;
use forge_core::io_client::IoClient;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{collections::BTreeMap, fs::OpenOptions, io::Read, path::Path, time::Duration};
use tokio_postgres::{error::SqlState, types::ToSql, Row};

pub(crate) struct NativeCrudClient;

const PRIVILEGED_ROLE: &str = "
SELECT EXISTS (
    SELECT 1 FROM pg_catalog.pg_roles AS r
     WHERE pg_catalog.pg_has_role(session_user, r.oid, 'MEMBER')
       AND (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls
            OR r.rolname IN ('pg_write_all_data', 'pg_execute_server_program',
                             'pg_read_server_files', 'pg_write_server_files'))
) OR current_user <> session_user";

impl IoClient for NativeCrudClient {
    type Request = CrudQuery;
    type Response = Vec<CrudRow>;
    type Error = CrudError;

    fn execute(&self, request: CrudQuery) -> Result<Vec<CrudRow>, CrudError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| CrudError::Unavailable)?;
        let mut config = request.connection.config.clone();
        if let Some(path) = &request.connection.password_file {
            config.password(read_password(path)?);
        }
        runtime.block_on(async {
            let (mut client, connection) =
                tokio::time::timeout(Duration::from_secs(5), super::open(&config))
                    .await
                    .map_err(|_| CrudError::Unavailable)?
                    .map_err(classify)?;
            let driver = tokio::spawn(connection);
            let result = tokio::time::timeout(
                Duration::from_secs(15),
                execute_query(&mut client, &request),
            )
            .await
            .unwrap_or(Err(if request.read_only {
                CrudError::Unavailable
            } else {
                CrudError::CommitUncertain
            }));
            drop(client);
            driver.abort();
            let _ = driver.await;
            result
        })
    }
}

async fn execute_query(
    client: &mut tokio_postgres::Client,
    query: &CrudQuery,
) -> Result<Vec<CrudRow>, CrudError> {
    let privileged: bool = client
        .query_one(PRIVILEGED_ROLE, &[])
        .await
        .map_err(classify)?
        .try_get(0)
        .map_err(|_| CrudError::Unavailable)?;
    if privileged {
        return Err(CrudError::Denied);
    }
    let tx = client
        .build_transaction()
        .read_only(query.read_only)
        .start()
        .await
        .map_err(classify)?;
    tx.query_one(
        "SELECT pg_catalog.set_config('forge.coding_owner', $1, true)",
        &[&query.owner],
    )
    .await
    .map_err(classify)?;
    let params: Vec<&(dyn ToSql + Sync)> = query
        .params
        .iter()
        .map(|value| match value {
            CrudParameter::Id(value) => value as &(dyn ToSql + Sync),
            CrudParameter::Text(value) => value,
            CrudParameter::Number(value) => value,
        })
        .collect();
    let result = tx
        .query(&query.sql, &params)
        .await
        .map_err(classify)?
        .into_iter()
        .map(|row| decode(row, &query.fields))
        .collect::<Result<_, _>>()?;
    tx.commit().await.map_err(|error| {
        if !query.read_only && error.as_db_error().is_none() {
            CrudError::CommitUncertain
        } else {
            classify(error)
        }
    })?;
    Ok(result)
}

fn decode(row: Row, fields: &[String]) -> Result<CrudRow, CrudError> {
    let id = row.try_get(0).map_err(|_| CrudError::Unavailable)?;
    let revision = row.try_get(1).map_err(|_| CrudError::Unavailable)?;
    let mut values = BTreeMap::new();
    for (index, field) in fields.iter().enumerate() {
        let value: String = row.try_get(index + 2).map_err(|_| CrudError::Unavailable)?;
        if value.len() > FIELD_BYTES {
            return Err(CrudError::Unavailable);
        }
        values.insert(field.clone(), value);
    }
    Ok(CrudRow {
        id,
        revision,
        fields: values,
    })
}

fn read_password(path: &Path) -> Result<Vec<u8>, CrudError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC);
    let file = options.open(path).map_err(|_| CrudError::Unavailable)?;
    let info = file.metadata().map_err(|_| CrudError::Unavailable)?;
    if !info.is_file() {
        return Err(CrudError::Unavailable);
    }
    #[cfg(unix)]
    if info.permissions().mode() & 0o027 != 0 {
        return Err(CrudError::Unavailable);
    }
    let mut bytes = Vec::new();
    file.take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| CrudError::Unavailable)?;
    if bytes.is_empty() || bytes.len() > 4096 || bytes.contains(&0) {
        return Err(CrudError::Unavailable);
    }
    Ok(bytes)
}

fn classify(error: tokio_postgres::Error) -> CrudError {
    match error.code() {
        Some(&SqlState::INSUFFICIENT_PRIVILEGE) => CrudError::Denied,
        Some(
            &SqlState::UNIQUE_VIOLATION
            | &SqlState::CHECK_VIOLATION
            | &SqlState::FOREIGN_KEY_VIOLATION,
        ) => CrudError::Conflict,
        _ => CrudError::Unavailable,
    }
}
