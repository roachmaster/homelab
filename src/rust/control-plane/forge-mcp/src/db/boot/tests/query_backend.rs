//! The gateway uses the selected query client for bound and paged reads.

use crate::db::backend::{Cell, Param, QueryOutcome, SqlQueryRequest, ToolError};
use crate::db::boot::assemble_backend_with;
use forge_core::io_client::IoClient;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct QueryDouble(Mutex<Vec<SqlQueryRequest>>);

impl IoClient for QueryDouble {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;

    fn execute(&self, request: SqlQueryRequest) -> Result<QueryOutcome, ToolError> {
        self.0.lock().unwrap().push(request);
        Ok(QueryOutcome {
            columns: vec!["status".into()],
            rows: vec![vec![Cell::Text("queued".into())]],
            has_more: true,
        })
    }
}

#[test]
fn boot_injects_the_prepared_query_client_into_the_backend() {
    let double = Arc::new(QueryDouble::default());
    let backend = assemble_backend_with(double.clone()).unwrap();
    assert!(double.0.lock().unwrap().is_empty());

    let bound = "SELECT status FROM jobs WHERE owner = $1";
    let first = backend
        .run(bound, &[Param::Text(Some("agent".into()))], 4, 0, false)
        .unwrap();
    let paged = "SELECT status FROM jobs ORDER BY id";
    backend.run(paged, &[], 2, 6, true).unwrap();

    assert_eq!(first.columns, ["status"]);
    assert_eq!(first.rows, [vec![Cell::Text("queued".into())]]);
    assert!(first.has_more);
    let calls = double.0.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].sql, bound);
    assert!(matches!(calls[0].params.as_slice(), [Param::Text(Some(owner))] if owner == "agent"));
    assert_eq!(
        (calls[0].limit, calls[0].offset, calls[0].server_side),
        (4, 0, false)
    );
    assert_eq!(calls[1].sql, paged);
    assert!(calls[1].params.is_empty());
    assert_eq!(
        (calls[1].limit, calls[1].offset, calls[1].server_side),
        (2, 6, true)
    );
}
