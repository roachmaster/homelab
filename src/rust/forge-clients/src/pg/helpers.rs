//! Domain `psql` SQL/file input type, connection validation, and argument formatters for `pg`.

use super::{PgConnection, PsqlOptions};
use crate::process::ProcessError;
use crate::tool::{validate_flag_safe_token, validate_non_empty_arg, validate_non_empty_path};
use std::path::PathBuf;

/// SQL source for `psql` execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PsqlInput {
    Sql(String),
    File(PathBuf),
}

pub(crate) fn validate_psql_options(options: &PsqlOptions) -> Result<(), ProcessError> {
    if let Some(host) = &options.connection.host {
        validate_flag_safe_token("pg.connection.host", host)?;
    }
    if options.connection.port == Some(0) {
        return Err(ProcessError::InvalidRequest(
            "pg.connection.port must be non-zero".into(),
        ));
    }
    if let Some(user) = &options.connection.user {
        validate_flag_safe_token("pg.connection.user", user)?;
    }
    if let Some(dbname) = &options.connection.dbname {
        validate_flag_safe_token("pg.connection.dbname", dbname)?;
    }
    match &options.input {
        PsqlInput::Sql(sql) => validate_non_empty_arg("pg.psql.sql", sql),
        PsqlInput::File(path) => validate_non_empty_path("pg.psql.file", path),
    }
}

pub(crate) fn push_psql_connection(
    argv: &mut Vec<String>,
    options: &PsqlOptions,
) -> Result<(), ProcessError> {
    let conn: &PgConnection = &options.connection;
    if let Some(host) = &conn.host {
        argv.push("-h".to_string());
        argv.push(host.clone());
    }
    if let Some(port) = conn.port {
        argv.push("-p".to_string());
        argv.push(port.to_string());
    }
    if let Some(user) = &conn.user {
        argv.push("-U".to_string());
        argv.push(user.clone());
    }
    if let Some(dbname) = &conn.dbname {
        argv.push("-d".to_string());
        argv.push(dbname.clone());
    }
    Ok(())
}

pub(crate) fn push_psql_input(
    argv: &mut Vec<String>,
    options: &PsqlOptions,
) -> Result<(), ProcessError> {
    match &options.input {
        PsqlInput::Sql(sql) => {
            argv.push("-c".to_string());
            argv.push(sql.clone());
        }
        PsqlInput::File(path) => {
            argv.push("-f".to_string());
            argv.push(path.to_string_lossy().into_owned());
        }
    }
    Ok(())
}
