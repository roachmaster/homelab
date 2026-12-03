//! Outbox session reuse and recovery through the normal injected session factory.

use bytes::BytesMut;
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{OutboxRequest, OutboxResponse};
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

use crate::boot::DatabaseSessionFactory;
use crate::io_client::{
    SessionClient, SessionProvider, Statement, StatementClient, StatementKind, StatementResult,
    TransactionBody, TransactionMode,
};
use crate::jetstream_outbox::PgOutbox;
use crate::{AdapterError, PgConfig};

#[derive(Debug, Default)]
struct Calls {
    acquired: usize,
    reservations: Vec<(usize, Uuid)>,
    released: Vec<usize>,
}

struct TestProvider(Arc<Mutex<Calls>>);

struct TestSession {
    id: usize,
    calls: Arc<Mutex<Calls>>,
}

impl SessionProvider for TestProvider {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        let mut calls = self.0.lock().unwrap();
        calls.acquired += 1;
        Ok(Box::new(TestSession {
            id: calls.acquired,
            calls: self.0.clone(),
        }))
    }
}

impl StatementClient for TestSession {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError> {
        assert_eq!(statement.kind, StatementKind::Rows);
        assert_eq!(
            statement.sql,
            "SELECT * FROM forge_event_relay_api.pending($1,$2)"
        );
        let [identity, limit] = statement.parameters else {
            panic!("invalid relay parameters")
        };
        let mut bytes = BytesMut::new();
        identity.to_sql_checked(&Type::UUID, &mut bytes).unwrap();
        let relay = Uuid::from_slice(&bytes).unwrap();
        bytes.clear();
        limit.to_sql_checked(&Type::INT4, &mut bytes).unwrap();
        assert_eq!(bytes.as_ref(), 5_i32.to_be_bytes());
        let mut calls = self.calls.lock().unwrap();
        calls.reservations.push((self.id, relay));
        if calls.reservations.len() == 2 {
            return Err(AdapterError::Unavailable("fixture disconnected".into()));
        }
        Ok(StatementResult::Rows(Vec::new()))
    }
}

impl SessionClient for TestSession {
    fn transaction(
        &mut self,
        _: TransactionMode,
        _: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        panic!("outbox started an unexpected explicit transaction");
    }
}

impl Drop for TestSession {
    fn drop(&mut self) {
        self.calls.lock().unwrap().released.push(self.id);
    }
}

#[test]
fn outbox_reconnect_preserves_relay_identity_and_uses_a_fresh_session() {
    let calls = Arc::new(Mutex::new(Calls::default()));
    let sessions = DatabaseSessionFactory::with_provider(
        PgConfig::new("fixture-owner"),
        Arc::new(TestProvider(calls.clone())),
    );
    let relay = PgOutbox::with_sessions(sessions);
    assert!(relay.execute(OutboxRequest::Pending { limit: 0 }).is_err());
    assert_eq!(calls.lock().unwrap().acquired, 0);
    let pending = || relay.execute(OutboxRequest::Pending { limit: 5 });
    assert!(matches!(pending(), Ok(OutboxResponse::Pending(events)) if events.is_empty()));
    assert!(pending()
        .unwrap_err()
        .to_string()
        .contains("fixture disconnected"));
    assert_eq!(calls.lock().unwrap().released, [1]);
    assert!(matches!(pending(), Ok(OutboxResponse::Pending(events)) if events.is_empty()));
    drop(relay);
    let calls = calls.lock().unwrap();
    let identity = calls.reservations[0].1;
    assert_eq!(
        calls.reservations,
        [(1, identity), (1, identity), (2, identity)]
    );
    assert_eq!(calls.released, [1, 2]);
}
