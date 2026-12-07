//! Owner-scoped Jenkins transactions and their ordered advisory locks.

use std::cell::RefCell;
use tokio_postgres::types::ToSql;

use forge_core::provider::Factory;
use forge_ci_common::store::{JenkinsStoreError, SqlValue, ADVISORY_LOCK_SALT};

use crate::boot::DatabaseSessionFactory;
use crate::error::AdapterError;
use crate::tx::Tx;

pub(crate) struct CiEventTransactions {
    sessions: DatabaseSessionFactory,
}

impl CiEventTransactions {
    pub(crate) fn new(sessions: DatabaseSessionFactory) -> Self {
        Self { sessions }
    }

    /// Preserve a domain rejection while rolling its database work back.
    pub(crate) fn run<T>(
        &self,
        body: impl FnOnce(&mut Tx) -> Result<T, JenkinsStoreError>,
    ) -> Result<T, JenkinsStoreError> {
        let mut session = self.sessions.create().map_err(unavailable)?;
        let parked = RefCell::new(None);
        let result = session.in_tx(|tx| {
            tx.execute_count("SET LOCAL lock_timeout = '4s'", &[])?;
            tx.execute_count("SET LOCAL statement_timeout = '5s'", &[])?;
            body(tx).map_err(|error| {
                *parked.borrow_mut() = Some(error);
                AdapterError::Protocol("forge-ci-common: parked store error".into())
            })
        });
        match parked.into_inner() {
            Some(error) => Err(error),
            None => result.map_err(unavailable),
        }
    }
}

pub(crate) fn lock_owner(tx: &mut Tx, owner: &str) -> Result<(), JenkinsStoreError> {
    advisory_lock(tx, format!("{owner}\n"))
}

pub(crate) fn lock_project(
    tx: &mut Tx,
    owner: &str,
    project: &str,
) -> Result<(), JenkinsStoreError> {
    advisory_lock(tx, format!("{owner}\n{project}"))
}

fn advisory_lock(tx: &mut Tx, key: String) -> Result<(), JenkinsStoreError> {
    db(tx.execute_count(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, $2))",
        &[&key, &ADVISORY_LOCK_SALT],
    ))?;
    Ok(())
}

fn unavailable(error: AdapterError) -> JenkinsStoreError {
    JenkinsStoreError::Unavailable(error.to_string())
}

pub(crate) fn db<T>(result: Result<T, AdapterError>) -> Result<T, JenkinsStoreError> {
    result.map_err(unavailable)
}

pub(crate) fn bind(values: &[SqlValue]) -> Vec<&(dyn ToSql + Sync)> {
    values
        .iter()
        .map(|value| match value {
            SqlValue::Text(text) => text as &(dyn ToSql + Sync),
            SqlValue::TextOpt(option) => option as &(dyn ToSql + Sync),
            SqlValue::TextList(list) => list as &(dyn ToSql + Sync),
            SqlValue::Int(number) => number as &(dyn ToSql + Sync),
            SqlValue::IntOpt(option) => option as &(dyn ToSql + Sync),
            SqlValue::Bool(flag) => flag as &(dyn ToSql + Sync),
        })
        .collect()
}
