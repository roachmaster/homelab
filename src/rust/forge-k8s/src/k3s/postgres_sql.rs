//! Ingest operator-supplied PostgreSQL scripts through the existing K3s port.

use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;

fn default_database() -> String {
    "homelab".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    #[serde(default = "default_database")]
    database: String,
    sql: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostgresSqlReport {
    pub database: String,
    pub output: String,
}

pub struct PostgresSqlTask<K> {
    client: K,
    fs: Arc<dyn FsOps>,
}

impl<K> PostgresSqlTask<K> {
    pub fn new(client: K, fs: Arc<dyn FsOps>) -> Self {
        Self { client, fs }
    }
}

impl<K> Task for PostgresSqlTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = PathBuf;
    type Output = PostgresSqlReport;
    type Error = K8sError;

    fn run(&self, path: PathBuf) -> Result<PostgresSqlReport, K8sError> {
        let extension = match path.extension().and_then(|ext| ext.to_str()) {
            Some(extension @ ("sql" | "yaml" | "yml")) => extension,
            _ => {
                return Err(K8sError::Validation(
                    "expected a .sql, .yaml, or .yml file".into(),
                ))
            }
        };
        if !self.fs.is_file(path.clone())? {
            return Err(K8sError::Validation(
                "expected a regular PostgreSQL input file".into(),
            ));
        }
        let FsResponse::Len(length) = self.fs.execute(FsRequest::FileLen(path.clone()))? else {
            return Err(K8sError::Io("expected SQL input file length".into()));
        };
        if length > MAX_INPUT_BYTES {
            return Err(K8sError::Validation(
                "PostgreSQL input exceeds 8 MiB".into(),
            ));
        }

        let bytes = self.fs.read_bytes(path.clone())?;
        if bytes.len() as u64 > MAX_INPUT_BYTES {
            return Err(K8sError::Validation(
                "PostgreSQL input exceeds 8 MiB".into(),
            ));
        }
        let script = if extension == "sql" {
            Script {
                database: default_database(),
                sql: String::from_utf8(bytes)
                    .map_err(|_| K8sError::Parse("SQL file must be UTF-8".into()))?,
            }
        } else {
            serde_yaml_ng::from_slice(&bytes).map_err(|err| {
                K8sError::Parse(format!("PostgreSQL YAML at {}: {err}", path.display()))
            })?
        };
        validate_database(&script.database)?;
        if script.sql.trim().is_empty() || script.sql.contains('\0') {
            return Err(K8sError::Validation(
                "expected nonempty SQL without NUL bytes".into(),
            ));
        }

        let response = self.client.execute(K3sRequest::PostgresSql {
            database: script.database.clone(),
            sql: script.sql.into_bytes(),
        })?;
        if response.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "PostgreSQL SQL import".into(),
                exit_code: response.exit_code,
                stderr: response.stderr,
            });
        }
        Ok(PostgresSqlReport {
            database: script.database,
            output: response.stdout_str(),
        })
    }
}

pub(crate) fn validate_database(database: &str) -> Result<(), K8sError> {
    let mut bytes = database.bytes();
    if database.len() > 63
        || !bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(K8sError::Validation(
            "database must be a PostgreSQL name such as homelab, without connection parameters"
                .into(),
        ));
    }
    Ok(())
}
