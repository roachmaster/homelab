//! A prepared database request with an explicitly selected connection profile.

use crate::task::{CrudError, CrudRow};
use forge_core::io_client::IoClient;
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

pub(crate) type CrudClient =
    dyn IoClient<Request = CrudQuery, Response = Vec<CrudRow>, Error = CrudError> + Send + Sync;

pub(crate) struct CrudConnection {
    pub(crate) config: tokio_postgres::Config,
    pub(crate) password_file: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CrudParameter {
    Id(Uuid),
    Text(String),
    Number(i64),
}

/// Only the DAO builds these requests. A scripted client can inspect the plan.
pub struct CrudQuery {
    pub(crate) connection: Arc<CrudConnection>,
    pub(crate) owner: String,
    pub(crate) sql: String,
    pub(crate) params: Vec<CrudParameter>,
    pub(crate) fields: Vec<String>,
    pub(crate) read_only: bool,
}

#[cfg(any(test, feature = "test-doubles"))]
impl CrudQuery {
    pub fn sql(&self) -> &str {
        &self.sql
    }
    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn params(&self) -> &[CrudParameter] {
        &self.params
    }
    pub fn read_only(&self) -> bool {
        self.read_only
    }
}
