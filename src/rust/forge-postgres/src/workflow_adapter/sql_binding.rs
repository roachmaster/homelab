use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use forge_work::work_error::WorkError;

use crate::work_common::work_err;

use super::WorkflowTxImpl;

pub(super) type Params = Vec<Box<dyn ToSql + Sync + Send>>;

pub(super) fn refs(params: &Params) -> Vec<&(dyn ToSql + Sync)> {
    params
        .iter()
        .map(|param| param.as_ref() as &(dyn ToSql + Sync))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Ty {
    Uuid,
    Text,
    Bool,
    Int,
    Int4,
    Json,
    Ts,
}

pub(super) fn is_int4_column(table: &str, column: &str) -> bool {
    matches!(
        (table, column),
        ("coding_workflows", "plan_revisions")
            | ("coding_workflow_reviews", "review_generation")
            | (
                "coding_reviews",
                "review_no" | "round" | "stagnant_rounds" | "infrastructure_retries"
            )
    )
}

pub(super) fn col_type(table: &str, column: &str, value: &Value) -> Ty {
    if is_int4_column(table, column) {
        return Ty::Int4;
    }
    if matches!(
        (table, column),
        ("coding_tasks", "pinned_recipe" | "defect")
            | ("coding_workflows", "snapshot")
            | ("coding_workflow_reviews", "diagnostics")
            | ("coding_workflow_actions", "intent" | "finish_receipt")
            | (
                "coding_reviews",
                "findings" | "verified_finding_ids" | "verification" | "owner_decision"
            )
    ) {
        return Ty::Json;
    }
    if column == "owner_id" || column == "worker_id" {
        return Ty::Text;
    }
    if column == "id" || column.ends_with("_id") || matches!(column, "lease_token" | "finish_token")
    {
        return Ty::Uuid;
    }
    if column.ends_with("_at") {
        return Ty::Ts;
    }
    match value {
        Value::Bool(_) => Ty::Bool,
        Value::Number(_) => Ty::Int,
        Value::Object(_) | Value::Array(_) => Ty::Json,
        Value::String(_) => Ty::Text,
        Value::Null => Ty::Text,
    }
}

pub(super) fn bind(params: &mut Params, ty: Ty, value: &Value) -> Result<(), WorkError> {
    match (ty, value) {
        (_, Value::Null) => match ty {
            Ty::Uuid => params.push(Box::new(Option::<Uuid>::None)),
            Ty::Bool => params.push(Box::new(Option::<bool>::None)),
            Ty::Int => params.push(Box::new(Option::<i64>::None)),
            Ty::Int4 => params.push(Box::new(Option::<i32>::None)),
            Ty::Json => params.push(Box::new(Option::<Value>::None)),
            _ => params.push(Box::new(Option::<String>::None)),
        },
        (Ty::Uuid, Value::String(text)) => {
            params.push(Box::new(Uuid::parse_str(text).unwrap_or_default()))
        }
        (Ty::Bool, Value::Bool(flag)) => params.push(Box::new(*flag)),
        (Ty::Int, Value::Number(number)) => {
            params.push(Box::new(number.as_i64().unwrap_or_default()))
        }
        (Ty::Int4, Value::Number(number)) => {
            let value = number
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| WorkError::store("INT4 parameter out of range"))?;
            params.push(Box::new(value));
        }
        (Ty::Json, other) => params.push(Box::new(other.clone())),
        (_, Value::String(text)) => params.push(Box::new(text.clone())),
        (_, other) => params.push(Box::new(other.to_string())),
    }
    Ok(())
}

pub(super) fn placeholder(index: usize, ty: Ty) -> String {
    match ty {
        Ty::Ts => format!("${index}::text::timestamptz"),
        Ty::Int => format!("${index}::bigint"),
        Ty::Int4 => format!("${index}::integer"),
        Ty::Json => format!("${index}::jsonb"),
        Ty::Uuid => format!("${index}::uuid"),
        _ => format!("${index}"),
    }
}

impl<'x, 't, 'c, 'o> WorkflowTxImpl<'x, 't, 'c, 'o> {
    pub(super) fn one(&mut self, sql: &str, params: &Params) -> Result<Option<Value>, WorkError> {
        self.tx.call_json(sql, &refs(params)).map_err(work_err)
    }

    pub(super) fn many(&mut self, sql: &str, params: &Params) -> Result<Vec<Value>, WorkError> {
        let rows = self.tx.query_rows(sql, &refs(params)).map_err(work_err)?;
        Ok(rows
            .iter()
            .map(|row| row.get::<usize, Option<Value>>(0).unwrap_or(Value::Null))
            .collect())
    }

    pub(super) fn exec(&mut self, sql: &str, params: &Params) -> Result<u64, WorkError> {
        self.tx.execute_count(sql, &refs(params)).map_err(work_err)
    }

    pub(super) fn insert_sql(
        &self,
        table: &str,
        row: &Value,
    ) -> Result<(String, Params), WorkError> {
        let object = row.as_object().cloned().unwrap_or_default();
        let mut columns = Vec::new();
        let mut places = Vec::new();
        let mut params: Params = Vec::new();
        for (index, (column, value)) in object.iter().enumerate() {
            let ty = col_type(table, column, value);
            columns.push(format!("\"{column}\""));
            places.push(placeholder(index + 1, ty));
            bind(&mut params, ty, value)?;
        }
        Ok((
            format!(
                "INSERT INTO forge_agent.{table}({}) VALUES({})",
                columns.join(","),
                places.join(",")
            ),
            params,
        ))
    }

    pub(super) fn insert_row(
        &mut self,
        table: &str,
        row: &Value,
        suffix: &str,
    ) -> Result<Option<Value>, WorkError> {
        let (sql, params) = self.insert_sql(table, row)?;
        let sql = format!("{sql} {suffix}");
        if suffix.contains("RETURNING") {
            self.one(&sql, &params)
        } else {
            self.exec(&sql, &params).map(|_| None)
        }
    }

    pub(super) fn update_row(
        &mut self,
        table: &str,
        where_sql: &str,
        mut where_params: Params,
        set: &Value,
    ) -> Result<u64, WorkError> {
        let object = set.as_object().cloned().unwrap_or_default();
        let mut assignments = Vec::new();
        let mut params: Params = Vec::new();
        for (column, value) in object.iter() {
            if let Some(incr) = value.get("$incr").and_then(Value::as_i64) {
                if is_int4_column(table, column) {
                    let incr = i32::try_from(incr)
                        .map_err(|_| WorkError::store("INT4 increment out of range"))?;
                    params.push(Box::new(incr));
                    assignments.push(format!(
                        "\"{column}\"=\"{column}\"+${}::integer",
                        params.len()
                    ));
                } else {
                    params.push(Box::new(incr));
                    assignments.push(format!(
                        "\"{column}\"=\"{column}\"+${}::bigint",
                        params.len()
                    ));
                }
            } else if value.get("$now").and_then(Value::as_bool) == Some(true) {
                assignments.push(format!("\"{column}\"=clock_timestamp()"));
            } else {
                let ty = col_type(table, column, value);
                bind(&mut params, ty, value)?;
                assignments.push(format!("\"{column}\"={}", placeholder(params.len(), ty)));
            }
        }
        if [
            "coding_workflows",
            "coding_tasks",
            "coding_workflow_reviews",
            "coding_workflow_actions",
            "coding_reviews",
        ]
        .contains(&table)
        {
            assignments.push("updated_at=clock_timestamp()".to_string());
        }
        // Renumber the where placeholders after the set params.
        let offset = params.len();
        let mut where_sql = where_sql.to_string();
        for index in (1..=where_params.len()).rev() {
            where_sql = where_sql.replace(&format!("${index}"), &format!("${}", index + offset));
        }
        params.append(&mut where_params);
        let sql = format!(
            "UPDATE forge_agent.{table} SET {} WHERE {where_sql}",
            assignments.join(",")
        );
        self.exec(&sql, &params)
    }
}

pub(super) fn uuid_of(value: &Value) -> Uuid {
    value
        .as_str()
        .and_then(|text| Uuid::parse_str(text).ok())
        .unwrap_or_default()
}
