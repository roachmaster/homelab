//! Exercise a fresh, schema-admitted backend connection after a delivery outage.
use super::*;
use crate::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementResult, TransactionBody, TransactionMode,
};
use crate::{PgConfig, Tx};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;

#[derive(Clone)]
struct Wire(Arc<Mutex<Vec<&'static str>>>);
impl SessionProvider for Wire {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        let mut calls = self.0.lock().unwrap();
        let first = calls.is_empty();
        calls.push("connect");
        if first {
            Err(AdapterError::Unavailable("fixture socket offline".into()))
        } else {
            Ok(Box::new(self.clone()))
        }
    }
}
impl SessionClient for Wire {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        assert_eq!(mode, TransactionMode::Default);
        body(&mut Tx::new(self))?;
        self.0.lock().unwrap().push("commit");
        Ok(())
    }
}
impl StatementClient for Wire {
    fn execute(&mut self, s: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let col = match s.sql {
            "SELECT forge_schema_api.admit($1,$2)" => {
                self.0.lock().unwrap().push("admit");
                FixtureColumn::new("admit", Type::TEXT, &"ready")
            }
            "SELECT forge_coding_worker_api.claim_dispatch($1,$2,$3,$4,$5)" => {
                self.0.lock().unwrap().push("claim");
                FixtureColumn::new(
                    "claim_dispatch",
                    Type::JSONB,
                    &json!({"disposition":"resolved"}),
                )
            }
            other => panic!("unexpected PostgreSQL operation {other}"),
        };
        Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
            vec![col],
        ))))
    }
}
struct AdviceSink<'a>(&'a Wire);
impl IoClient for AdviceSink<'_> {
    type Request = Advice;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, a: Advice) -> Result<(), DeliveryError> {
        assert_eq!(a, Advice::RetryAfter(Duration::from_secs(2)));
        self.0 .0.lock().unwrap().push("delayed NAK");
        Ok(())
    }
}
struct Ack<'a>(&'a Wire);
impl IoClient for Ack<'_> {
    type Request = AcknowledgeTask;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, _: AcknowledgeTask) -> Result<(), DeliveryError> {
        self.0 .0.lock().unwrap().push("ACK");
        Ok(())
    }
}
#[test]
fn outage_naks_without_claim_and_redelivery_reopens_before_acknowledging() {
    let wire = Wire(Arc::default());
    let sessions = DatabaseSessionFactory::with_transport(
        PgConfig {
            user: "forge_coding_worker".into(),
            ..PgConfig::new("owner")
        },
        Arc::new(wire.clone()),
    );
    let task_id = Uuid::new_v4();
    let profiles: Vec<String> = vec!["grok-primary".into()];
    let incarnation = Uuid::new_v4();
    let event = DeliveryEvent {
        event_id: Uuid::new_v4(),
        schema_version: 1,
        kind: DeliveryKind::TaskDispatch {
            task_id,
            profile: profiles[0].clone(),
        },
    };
    let connection = Default::default();
    let turn = || {
        let claim = DeliveryClaim {
            sessions: &sessions,
            connection: &connection,
            worker: "fixture",
            incarnation,
            profiles: &profiles,
        };
        TaskDeliveryConsumer::new(
            WatchedClaim::new(claim, AdviceSink(&wire), Duration::from_secs(60), 2).unwrap(),
            Ack(&wire),
        )
        .consume(event.clone())
    };
    assert!(matches!(turn(), Err(DeliveryError::Unavailable(_))));
    assert_eq!(&*wire.0.lock().unwrap(), &["connect", "delayed NAK"]);
    assert!(matches!(
        turn(),
        Ok(TaskDeliveryOutcome::Resolved {
            acknowledgment: Ok(())
        })
    ));
    assert_eq!(
        &*wire.0.lock().unwrap(),
        &[
            "connect",
            "delayed NAK",
            "connect",
            "admit",
            "admit",
            "claim",
            "commit",
            "ACK"
        ]
    );
    assert!(matches!(
        turn(),
        Ok(TaskDeliveryOutcome::Resolved {
            acknowledgment: Ok(())
        })
    ));
    let calls = wire.0.lock().unwrap();
    assert_eq!(calls.iter().filter(|v| **v == "connect").count(), 2);
    assert_eq!(
        &calls[calls.len() - 4..],
        &["admit", "claim", "commit", "ACK"]
    );
}
