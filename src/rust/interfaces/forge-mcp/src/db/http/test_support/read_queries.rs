//! Scripted SQL transport for component tests of the installed MCP read gateway.
//! Unexpected statements, unsound catalog predicates and misplaced pagination fail the test.
use crate::db::backend::{Cell, Param, QueryOutcome, SqlQueryRequest, ToolError};
use forge_core::io_client::IoClient;
use std::sync::Mutex;

#[derive(Default)]
pub struct Queries(Mutex<Vec<SqlQueryRequest>>);

impl Queries {
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl IoClient for Queries {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;

    fn execute(&self, q: SqlQueryRequest) -> Result<QueryOutcome, ToolError> {
        let out = if q.sql == "SELECT id FROM fixture ORDER BY id" {
            assert!(q.server_side && q.params.is_empty() && q.limit == 1);
            assert!(matches!(q.offset, 0 | 1));
            QueryOutcome {
                columns: vec!["id".into()],
                rows: vec![vec![Cell::Int(1 + q.offset)]],
                has_more: q.offset == 0,
            }
        } else if q.sql.contains("FROM information_schema.tables AS t") {
            assert!(q
                .sql
                .contains("pg_catalog.has_schema_privilege(n.oid, 'USAGE')"));
            assert!(q
                .sql
                .contains("pg_catalog.has_any_column_privilege(c.oid, 'SELECT')"));
            assert!(q.sql.contains("ORDER BY table_schema, table_name"));
            let [Param::Text(Some(schema)), Param::Int(2), Param::Int(0)] = q.params.as_slice()
            else {
                panic!("unexpected catalog list parameters");
            };
            let rows = match schema.as_str() {
                "observed" => vec![vec![Cell::Text(schema.clone()), Cell::Text("items".into())]],
                "hidden" => vec![],
                _ => panic!("unexpected catalog schema"),
            };
            QueryOutcome {
                columns: vec!["table_schema".into(), "table_name".into()],
                rows,
                has_more: false,
            }
        } else if q.sql.contains("FROM information_schema.columns AS cols") {
            assert!(q
                .sql
                .contains("pg_catalog.has_schema_privilege(n.oid, 'USAGE')"));
            assert!(q.sql.contains(
                "pg_catalog.has_column_privilege(c.oid, cols.ordinal_position::smallint, 'SELECT')"
            ));
            let [Param::Text(Some(schema)), Param::Text(Some(table))] = q.params.as_slice() else {
                panic!("unexpected catalog description parameters");
            };
            let rows = match (schema.as_str(), table.as_str()) {
                ("observed", "items") => {
                    vec![vec![Cell::Text("id".into()), Cell::Text("integer".into())]]
                }
                ("hidden", "notes") => vec![],
                _ => panic!("unexpected catalog relation"),
            };
            QueryOutcome {
                columns: vec!["column_name".into(), "data_type".into()],
                rows,
                has_more: false,
            }
        } else {
            panic!("unexpected SQL at the read boundary: {}", q.sql);
        };
        self.0.lock().unwrap().push(q);
        Ok(out)
    }
}
