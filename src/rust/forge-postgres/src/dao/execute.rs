//! Owner-scoped SQL preparation and committed CRUD outcome mapping.

use crate::io_client::{CrudClient, CrudConnection, CrudParameter, CrudQuery};
use crate::manager::{CrudPlan, ResourcePolicy};
use crate::task::{CrudError, CrudOutcome};
use crate::util::quote_identifier;
use std::sync::Arc;

pub(crate) struct CrudDao {
    client: Arc<CrudClient>,
    connection: Arc<CrudConnection>,
}

impl CrudDao {
    pub(crate) fn new(client: Arc<CrudClient>, connection: Arc<CrudConnection>) -> Self {
        Self { client, connection }
    }

    pub(crate) fn execute(
        &self,
        policy: &ResourcePolicy,
        owner: &str,
        plan: CrudPlan,
    ) -> Result<CrudOutcome, CrudError> {
        let (sql, params, shape) = prepare(policy, owner, plan)?;
        let mut rows = self.client.execute(CrudQuery {
            connection: Arc::clone(&self.connection),
            owner: owner.into(),
            sql,
            params,
            fields: policy.fields.clone(),
            read_only: matches!(shape, Shape::Read),
        })?;
        match shape {
            Shape::Create => rows
                .pop()
                .map(CrudOutcome::Created)
                .ok_or(CrudError::Unavailable),
            Shape::Read => Ok(CrudOutcome::Read(rows)),
            Shape::Update => rows
                .pop()
                .map(CrudOutcome::Updated)
                .ok_or(CrudError::Conflict),
            Shape::Delete => Ok(CrudOutcome::Deleted(rows.pop().map(|row| row.id))),
        }
    }
}

pub(super) enum Shape {
    Create,
    Read,
    Update,
    Delete,
}

fn bind(params: &mut Vec<CrudParameter>, value: CrudParameter) -> String {
    params.push(value);
    format!("${}", params.len())
}

pub(super) fn prepare(
    policy: &ResourcePolicy,
    owner_id: &str,
    plan: CrudPlan,
) -> Result<(String, Vec<CrudParameter>, Shape), CrudError> {
    let ResourcePolicy {
        table,
        key,
        owner,
        revision,
        deleted_at,
        ..
    } = policy;
    let mut params = vec![CrudParameter::Text(owner_id.into())];
    let mut where_clause = format!("{owner} = $1");
    if let Some(column) = deleted_at {
        where_clause.push_str(&format!(" AND {column} IS NULL"));
    }
    let projection = [key.clone(), revision.clone()]
        .into_iter()
        .chain(
            policy
                .fields
                .iter()
                .map(|field| quote_identifier(field).expect("validated column")),
        )
        .collect::<Vec<_>>()
        .join(", ");
    let (sql, shape) = match plan {
        CrudPlan::Insert { id, fields } => {
            let bound_id = bind(&mut params, CrudParameter::Id(id));
            let mut columns = vec![key.clone(), owner.clone(), revision.clone()];
            let mut values = vec![bound_id, "$1".into(), "1".into()];
            for (field, value) in fields {
                columns.push(quote_identifier(&field).ok_or(CrudError::Invalid)?);
                values.push(bind(&mut params, CrudParameter::Text(value)));
            }
            (
                format!(
                    "INSERT INTO {table} ({}) VALUES ({}) RETURNING {projection}",
                    columns.join(", "),
                    values.join(", ")
                ),
                Shape::Create,
            )
        }
        CrudPlan::Lookup { id } => {
            let at = bind(&mut params, CrudParameter::Id(id));
            (
                format!(
                    "SELECT {projection} FROM ONLY {table} WHERE {where_clause} AND {key} = {at}"
                ),
                Shape::Read,
            )
        }
        CrudPlan::Page { after, limit } => {
            if let Some(after) = after {
                let at = bind(&mut params, CrudParameter::Id(after));
                where_clause.push_str(&format!(" AND {key} > {at}"));
            }
            let bound = bind(&mut params, CrudParameter::Number(i64::from(limit)));
            (format!("SELECT {projection} FROM ONLY {table} WHERE {where_clause} ORDER BY {key} LIMIT {bound}"), Shape::Read)
        }
        CrudPlan::Update {
            id,
            revision: expected,
            fields,
        } => {
            let id = bind(&mut params, CrudParameter::Id(id));
            let expected = bind(&mut params, CrudParameter::Number(expected));
            let mut changes = vec![format!("{revision} = {revision} + 1")];
            for (field, value) in fields {
                let column = quote_identifier(&field).ok_or(CrudError::Invalid)?;
                let at = bind(&mut params, CrudParameter::Text(value));
                changes.push(format!("{column} = {at}"));
            }
            (
                format!("UPDATE ONLY {table} SET {} WHERE {where_clause} AND {key} = {id} AND {revision} = {expected} RETURNING {projection}", changes.join(", ")),
                Shape::Update,
            )
        }
        CrudPlan::Delete { id, soft } => {
            let id = bind(&mut params, CrudParameter::Id(id));
            let statement = if soft {
                let marker = deleted_at.as_ref().ok_or(CrudError::Invalid)?;
                format!("UPDATE ONLY {table} SET {marker} = CURRENT_TIMESTAMP, {revision} = {revision} + 1")
            } else {
                format!("DELETE FROM ONLY {table}")
            };
            (
                format!("{statement} WHERE {where_clause} AND {key} = {id} RETURNING {projection}"),
                Shape::Delete,
            )
        }
    };
    Ok((sql, params, shape))
}
