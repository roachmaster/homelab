//! Runs real administration decisions over scripted statements in one transaction.

use crate::dao::admin::{execute_admin, prepare};
use crate::dao::AdminStatements;
use crate::io_client::BoundDelete;
use crate::manager::AdminPlan;
use crate::task::{
    AdminAction, AdminColumn, AdminColumnType, AdminError, AdminKeyValue, AdminOutcome,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
};

const TARGET: &str = r#""app"."notes""#;
const LOCK: &str = r#"LOCK TABLE ONLY "app"."notes" IN ROW EXCLUSIVE MODE"#;

type Key = BTreeMap<String, String>;
type Columns = Vec<(String, String)>;

enum Step {
    Execute(&'static str, Result<(), AdminError>),
    Safety(bool),
    Columns(Columns),
    Delete(Result<Option<Key>, AdminError>),
}

struct TransactionDouble(RefCell<VecDeque<Step>>);

impl TransactionDouble {
    fn next(&self) -> Step {
        self.0
            .borrow_mut()
            .pop_front()
            .expect("unexpected database statement")
    }
}

impl AdminStatements for TransactionDouble {
    async fn execute(&self, sql: &str) -> Result<(), AdminError> {
        match self.next() {
            Step::Execute(expected, result) => {
                assert_eq!(sql, expected);
                result
            }
            _ => panic!("expected a different statement"),
        }
    }

    async fn table_is_safe(&self, sql: &str, target: &str) -> Result<bool, AdminError> {
        assert_eq!(target, TARGET);
        assert!(sql.contains("pg_catalog.pg_constraint"));
        assert!(sql.contains("NOT c.relrowsecurity"));
        match self.next() {
            Step::Safety(value) => Ok(value),
            _ => panic!("expected a different statement"),
        }
    }

    async fn primary_key(&self, sql: &str, target: &str) -> Result<Columns, AdminError> {
        assert_eq!(target, TARGET);
        assert!(sql.contains("i.indisprimary AND i.indisvalid"));
        assert!(sql.contains("ORDER BY k.pos"));
        match self.next() {
            Step::Columns(columns) => Ok(columns),
            _ => panic!("expected a different statement"),
        }
    }

    async fn delete(&self, statement: BoundDelete) -> Result<Option<Key>, AdminError> {
        assert_eq!(statement.names, ["region", "id"]);
        assert_eq!(statement.values, ["north'west", "42"]);
        assert_eq!(
            statement.sql,
            r#"DELETE FROM ONLY "app"."notes" WHERE "region" = $1::text::pg_catalog.text AND "id" = $2::text::pg_catalog.int8 RETURNING "region"::text, "id"::text"#
        );
        match self.next() {
            Step::Delete(outcome) => outcome,
            _ => panic!("expected a different statement"),
        }
    }
}

fn run(
    action: AdminAction,
    steps: impl IntoIterator<Item = Step>,
) -> Result<AdminOutcome, AdminError> {
    let operation = prepare(AdminPlan {
        target: TARGET.into(),
        action,
    })
    .unwrap();
    let transaction = TransactionDouble(RefCell::new(steps.into_iter().collect()));
    let outcome = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(execute_admin(&transaction, operation));
    assert!(
        transaction.0.borrow().is_empty(),
        "planned statements were not consumed"
    );
    outcome
}

fn deletion(steps: impl IntoIterator<Item = Step>) -> Result<AdminOutcome, AdminError> {
    run(
        AdminAction::DeleteRow {
            key: [
                ("id".into(), AdminKeyValue::Integer(42)),
                ("region".into(), AdminKeyValue::Text("north'west".into())),
            ]
            .into(),
        },
        steps,
    )
}

fn lock() -> Step {
    Step::Execute(LOCK, Ok(()))
}

fn catalog_key() -> Step {
    Step::Columns(vec![
        ("region".into(), "text".into()),
        ("id".into(), "bigint".into()),
    ])
}

#[test]
fn catalog_checks_precede_the_exact_delete_and_preserve_absence() {
    let key: Key = [
        ("region".into(), "north'west".into()),
        ("id".into(), "42".into()),
    ]
    .into();
    for expected in [Some(key), None] {
        assert_eq!(
            deletion([
                lock(),
                Step::Safety(true),
                catalog_key(),
                Step::Delete(Ok(expected.clone()))
            ]),
            Ok(AdminOutcome::RowDeleted(expected))
        );
    }
}

#[test]
fn each_rejection_stops_the_remaining_statements() {
    assert_eq!(
        deletion([Step::Execute(LOCK, Err(AdminError::Denied))]),
        Err(AdminError::Denied)
    );
    assert_eq!(
        deletion([lock(), Step::Safety(false)]),
        Err(AdminError::Invalid(
            "delete requires a table without RLS or dependent delete actions"
        ))
    );
    assert!(matches!(
        deletion([
            lock(),
            Step::Safety(true),
            Step::Columns(vec![("id".into(), "bigint".into())])
        ]),
        Err(AdminError::Invalid(_))
    ));
    assert_eq!(
        deletion([
            lock(),
            Step::Safety(true),
            catalog_key(),
            Step::Delete(Err(AdminError::Conflict))
        ]),
        Err(AdminError::Conflict)
    );
}

#[test]
fn ddl_executes_one_statement_and_returns_the_selected_result() {
    assert_eq!(
        run(
            AdminAction::AddColumn {
                column: AdminColumn {
                    name: "label".into(),
                    kind: AdminColumnType::Text,
                    identity: false,
                    not_null: true,
                }
            },
            [Step::Execute(
                r#"ALTER TABLE ONLY "app"."notes" ADD COLUMN "label" text NOT NULL"#,
                Ok(())
            )]
        ),
        Ok(AdminOutcome::ColumnAdded)
    );
}
