//! Exercise normal database acquisition with only the wire session scripted.
use crate::boot::DatabaseSessionFactory;
use crate::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementKind, StatementResult, TransactionBody, TransactionMode,
};
use crate::{AdapterError, PgConfig};
use forge_core::provider::Factory;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{IsNull, Type};

#[derive(Clone)]
struct Transport {
    response: Option<&'static str>,
    calls: Arc<Mutex<Vec<String>>>,
}
impl SessionProvider for Transport {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(self.clone()))
    }
}
impl StatementClient for Transport {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.calls.lock().unwrap().push(statement.sql.into());
        match statement.sql {
            "SELECT forge_schema_api.admit($1,$2)" => {
                assert_eq!(statement.kind, StatementKind::OptionalRow);
                assert_eq!(statement.parameters.len(), 2);
                for (parameter, expected) in statement.parameters.iter().zip([77i32, 1]) {
                    let mut bytes = Default::default();
                    assert!(matches!(
                        parameter.to_sql_checked(&Type::INT4, &mut bytes).unwrap(),
                        IsNull::No
                    ));
                    assert_eq!(&bytes[..], &expected.to_be_bytes());
                }
                if self.response == Some("disconnected") {
                    return Err(AdapterError::Unavailable("transport disconnected".into()));
                }
                Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                    vec![FixtureColumn::new("admit", Type::TEXT, &self.response)],
                ))))
            }
            "SELECT 42" => Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                vec![FixtureColumn::new("value", Type::INT4, &42i32)],
            )))),
            other => panic!("unexpected statement {other}"),
        }
    }
}
impl SessionClient for Transport {
    fn transaction(
        &mut self,
        _: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        body(&mut crate::tx::Tx::new(self))
    }
}
#[test]
fn a_managed_session_only_reaches_its_first_query_after_schema_admission() {
    for (response, reason) in [
        (Some("ready"), None),
        (Some("migrating"), Some("migration in progress")),
        (Some("migration_required"), Some("has not committed")),
        (Some("forward_repair"), Some("forward binary repair")),
        (None, Some("invalid schema admission")),
        (Some("unknown"), Some("invalid schema admission")),
        (Some("disconnected"), Some("transport disconnected")),
    ] {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let sessions = DatabaseSessionFactory::with_transport(
            PgConfig::new("worker"),
            Arc::new(Transport {
                response,
                calls: calls.clone(),
            }),
        );
        let result = sessions
            .create()
            .and_then(|mut session| session.call_scalar::<i32>("SELECT 42", &[]));
        let observed = calls.lock().unwrap();
        assert_eq!(observed[0], "SELECT forge_schema_api.admit($1,$2)");
        if let Some(reason) = reason {
            assert!(result.unwrap_err().to_string().contains(reason));
            assert_eq!(observed.len(), 1);
        } else {
            assert_eq!(result.unwrap(), Some(42));
            assert_eq!(
                &observed[1..],
                &["SELECT forge_schema_api.admit($1,$2)", "SELECT 42"]
            );
        }
    }
}

#[test]
fn an_unmanaged_project_session_preserves_its_own_database_contract() {
    let mut config = PgConfig::new("project");
    config.user = "independent_project".into();
    let calls = Default::default();
    let transport = Transport {
        response: None,
        calls,
    };
    let sessions = DatabaseSessionFactory::with_transport(config, Arc::new(transport.clone()));
    assert_eq!(
        sessions
            .create()
            .unwrap()
            .call_scalar::<i32>("SELECT 42", &[])
            .unwrap(),
        Some(42)
    );
    assert_eq!(*transport.calls.lock().unwrap(), ["SELECT 42"]);
}

#[test]
fn repeatable_read_brackets_the_snapshot_and_discards_an_ambiguous_unlock() {
    use super::RuntimeSessions;
    use crate::io_client::TransactionClient;
    use std::collections::VecDeque;

    #[derive(Clone)]
    struct Session(Arc<Mutex<VecDeque<&'static str>>>);
    impl SessionProvider for Session {
        fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
            Ok(Box::new(self.clone()))
        }
    }
    impl StatementClient for Session {
        fn execute(&mut self, s: Statement<'_>) -> Result<StatementResult, AdapterError> {
            let action = self.0.lock().unwrap().pop_front().unwrap();
            let value = match action {
                "ready" => {
                    assert_eq!(s.sql, "SELECT forge_schema_api.admit($1,$2)");
                    FixtureColumn::new("status", Type::TEXT, &"ready")
                }
                "lock" | "busy" => {
                    assert_eq!(
                        s.sql,
                        "SELECT pg_catalog.pg_try_advisory_lock_shared(20261111,1)"
                    );
                    FixtureColumn::new("locked", Type::BOOL, &(action == "lock"))
                }
                "release" | "lost" => {
                    assert_eq!(
                        s.sql,
                        "SELECT pg_catalog.pg_advisory_unlock_shared(20261111,1)"
                    );
                    FixtureColumn::new("released", Type::BOOL, &(action == "release"))
                }
                _ => panic!("unexpected SQL {action}"),
            };
            Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                vec![value],
            ))))
        }
    }
    impl SessionClient for Session {
        fn transaction(
            &mut self,
            mode: TransactionMode,
            body: &mut TransactionBody<'_>,
        ) -> Result<(), AdapterError> {
            assert_eq!(mode, TransactionMode::RepeatableRead);
            assert_eq!(self.0.lock().unwrap().pop_front(), Some("snapshot"));
            body(&mut crate::Tx::new(self))
        }
    }
    let script = Session(Arc::new(Mutex::new(VecDeque::from([
        "ready", "busy", "ready", "lock", "snapshot", "ready", "release", "ready", "lock",
        "snapshot", "ready", "lost",
    ]))));
    let selected = RuntimeSessions::new(&PgConfig::new("observer"), Arc::new(script.clone()));
    assert!(selected
        .execute(TransactionMode::RepeatableRead, &mut |_| panic!("busy"))
        .is_err());
    let failed = selected.execute(TransactionMode::RepeatableRead, &mut |_| {
        Err(AdapterError::Protocol("application refused".into()))
    });
    assert!(failed
        .unwrap_err()
        .to_string()
        .contains("application refused"));
    let mut connection = SessionProvider::acquire(&selected).unwrap();
    let mut calls = 0;
    assert!(connection
        .transaction(TransactionMode::RepeatableRead, &mut |_| {
            calls += 1;
            Ok(())
        })
        .unwrap_err()
        .to_string()
        .contains("ownership lost"));
    assert!(connection
        .transaction(TransactionMode::RepeatableRead, &mut |_| panic!("lost"))
        .unwrap_err()
        .to_string()
        .contains("connection closed"));
    assert_eq!(calls, 1);
    assert!(script.0.lock().unwrap().is_empty());
}
