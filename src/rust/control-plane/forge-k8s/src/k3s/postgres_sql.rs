//! Ingest operator-supplied PostgreSQL scripts through the existing K3s port.

use super::postgres_schema::{render_tables, Table};
use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;

fn default_database() -> String {
    "homelab".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PostgresYaml {
    #[serde(default = "default_database")]
    database: String,
    sql: Option<String>,
    tables: Option<Vec<Table>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostgresRenderReport {
    pub database: String,
    pub sql: String,
}

pub struct PostgresRenderTask(pub Arc<dyn FsOps>);

impl Task for PostgresRenderTask {
    type Input = PathBuf;
    type Output = PostgresRenderReport;
    type Error = K8sError;

    fn run(&self, path: PathBuf) -> Result<PostgresRenderReport, K8sError> {
        read_script(self.0.as_ref(), &path)
    }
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
        let script = read_script(self.fs.as_ref(), &path)?;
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

fn read_script(fs: &dyn FsOps, path: &Path) -> Result<PostgresRenderReport, K8sError> {
    let extension = match path.extension().and_then(|ext| ext.to_str()) {
        Some(extension @ ("sql" | "yaml" | "yml")) => extension,
        _ => {
            return Err(K8sError::Validation(
                "expected a .sql, .yaml, or .yml file".into(),
            ))
        }
    };
    if !fs.is_file(path.to_path_buf())? {
        return Err(K8sError::Validation(
            "expected a regular PostgreSQL input file".into(),
        ));
    }
    let FsResponse::Len(length) = fs.execute(FsRequest::FileLen(path.to_path_buf()))? else {
        return Err(K8sError::Io("expected SQL input file length".into()));
    };
    if length > MAX_INPUT_BYTES {
        return Err(K8sError::Validation(
            "PostgreSQL input exceeds 8 MiB".into(),
        ));
    }

    let bytes = fs.read_bytes(path.to_path_buf())?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(K8sError::Validation(
            "PostgreSQL input exceeds 8 MiB".into(),
        ));
    }
    let script = if extension == "sql" {
        PostgresRenderReport {
            database: default_database(),
            sql: String::from_utf8(bytes)
                .map_err(|_| K8sError::Parse("SQL file must be UTF-8".into()))?,
        }
    } else {
        let document: PostgresYaml = serde_yaml_ng::from_slice(&bytes).map_err(|err| {
            K8sError::Parse(format!("PostgreSQL YAML at {}: {err}", path.display()))
        })?;
        let sql = match (document.sql, document.tables) {
            (Some(sql), None) => sql,
            (None, Some(tables)) => render_tables(&tables)?,
            _ => {
                return Err(K8sError::Validation(
                    "PostgreSQL YAML requires either tables or sql".into(),
                ))
            }
        };
        PostgresRenderReport {
            database: document.database,
            sql,
        }
    };
    validate_database(&script.database)?;
    if script.sql.trim().is_empty() || script.sql.contains('\0') {
        return Err(K8sError::Validation(
            "expected nonempty SQL without NUL bytes".into(),
        ));
    }
    Ok(script)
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
