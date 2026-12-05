//! Replay the relay after lost publication confirmation beyond the broker's duplicate window.
use super::*;
use forge_postgres::jetstream_outbox::PgOutbox;
use forge_work::event_delivery::{OutboxRelay, PublishReceipt, TASK_STREAM};
use std::collections::BTreeMap;

#[derive(Default)]
struct Publications {
    time: u64,
    recent: BTreeMap<Uuid, (u64, i64)>,
    accepted: Vec<i64>,
    confirmed: Option<i64>,
    reservation: Option<Uuid>,
    lost: bool,
}
#[derive(Clone, Default)]
struct Broker {
    queue: Wire,
    journal: Arc<Mutex<Publications>>,
}
impl IoClient for Broker {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;
    fn execute(&self, event: DeliveryEvent) -> Result<Self::Response, Self::Error> {
        assert_eq!(event, task_event(PROFILE));
        let mut journal = self.journal.lock().unwrap();
        let now = journal.time;
        if let Some(&(last, seq)) = journal.recent.get(&event.event_id) {
            if now - last <= 120 {
                return Ok(PublishReceipt {
                    stream: TASK_STREAM.into(),
                    sequence: seq as u64,
                });
            }
        }
        let seq = i64::try_from(journal.accepted.len() + 1).unwrap();
        journal.recent.insert(event.event_id, (now, seq));
        journal.accepted.push(seq);
        self.queue
            .shared
            .0
            .lock()
            .unwrap()
            .deliveries
            .push_back((seq, 1, event));
        if !journal.lost {
            journal.lost = true;
            return Err(DeliveryError::Publisher(
                "broker accepted bytes but lost its reply".into(),
            ));
        }
        Ok(PublishReceipt {
            stream: TASK_STREAM.into(),
            sequence: seq as u64,
        })
    }
}
impl SessionProvider for Broker {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(self.clone()))
    }
}
impl SessionClient for Broker {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        assert_eq!(mode, TransactionMode::Default);
        let before = {
            let journal = self.journal.lock().unwrap();
            (journal.reservation, journal.confirmed)
        };
        let result = body(&mut Tx::new(self));
        if result.is_err() {
            let mut journal = self.journal.lock().unwrap();
            (journal.reservation, journal.confirmed) = before;
        }
        result
    }
}
impl StatementClient for Broker {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let mut j = self.journal.lock().unwrap();
        match stmt.sql {
            "SELECT forge_schema_api.admit($1,$2)" => Ok(StatementResult::OptionalRow(Some(
                DatabaseRow::fixture(vec![FixtureColumn::new("admit", Type::TEXT, &"ready")]),
            ))),
            "SELECT * FROM forge_event_relay_api.pending($1,$2)" => {
                let reservation = parameter::<Uuid>(&stmt, 0, Type::UUID);
                assert!(!reservation.is_nil());
                assert_eq!(parameter::<i32>(&stmt, 1, Type::INT4), 1);
                j.reservation = Some(reservation);
                let rows = if j.confirmed.is_some() {
                    vec![]
                } else {
                    vec![DatabaseRow::fixture(vec![
                        FixtureColumn::new("event_id", Type::UUID, &EVENT),
                        FixtureColumn::new("task_id", Type::UUID, &TASK),
                        FixtureColumn::new("profile", Type::TEXT, &PROFILE),
                        FixtureColumn::new("release_version", Type::TEXT, &None::<String>),
                        FixtureColumn::new("release_roles", Type::TEXT_ARRAY, &None::<Vec<String>>),
                    ])]
                };
                Ok(StatementResult::Rows(rows))
            }
            "SELECT forge_event_relay_api.confirm($1,$2,$3,$4)" => {
                assert_eq!(j.reservation, Some(parameter::<Uuid>(&stmt, 0, Type::UUID)));
                assert_eq!(parameter::<Uuid>(&stmt, 1, Type::UUID), EVENT);
                assert_eq!(parameter::<String>(&stmt, 2, Type::TEXT), TASK_STREAM);
                let sequence = parameter::<i64>(&stmt, 3, Type::INT8);
                assert_eq!(j.accepted.last(), Some(&sequence));
                assert!(j.confirmed.replace(sequence).is_none());
                Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                    vec![FixtureColumn::new("confirm", Type::BOOL, &true)],
                ))))
            }
            unexpected => panic!("unexpected outbox operation {unexpected}"),
        }
    }
}
#[derive(Default)]
struct Replay {
    broker: Broker,
    worker: World,
    attempts: Vec<String>,
    settled: Vec<bool>,
}
impl Replay {
    fn relay(&self) -> OutboxRelay<PgOutbox, Broker> {
        let sessions = DatabaseSessionFactory::with_transport(
            PgConfig {
                user: "forge_event_relay".into(),
                ..PgConfig::new("mission-control")
            },
            Arc::new(self.broker.clone()),
        );
        OutboxRelay::new(PgOutbox::with_sessions(sessions), self.broker.clone())
    }
}
#[test]
fn expired_broker_dedup_window_replays_one_outbox_identity_through_the_installed_worker() {
    let steps=Steps::<Replay>::new()
        .given("JetStream can assign a second sequence if the relay retries after the broker duplicate window elapses",|w,_|{
            w.worker.wire=w.broker.queue.clone();
            w.worker.install();
            Ok(())
        })
        .when("a prolonged broker outage causes the relay to republish an event outside the deduplication window",|w,_|{
            w.attempts.push(w.relay().run_once(1).unwrap_err().to_string());
            {let mut j=w.broker.journal.lock().unwrap();ensure(j.confirmed.is_none(),"acknowledged a lost publication reply")?; j.time=121;}
            ensure(w.relay().run_once(1).map_err(|e|e.to_string())?==1,"pending event was lost")?;
            ensure(w.relay().run_once(1).map_err(|e|e.to_string())?==0,"confirmed event stayed pending")?;
            for _ in 0..2 {w.settled.push(w.worker.consume()?);}
            Ok(())})
        .then("the proxy's PostgreSQL claim check recognizes the already resolved event identity and acknowledges both sequences cleanly",|w,_|{
            let j=w.broker.journal.lock().unwrap();
            ensure(w.attempts.len()==1 && w.attempts[0].contains("lost its reply") && j.accepted==[1,2] && j.confirmed==Some(2)
                && w.settled==[true,true] && w.worker.history()==[
                    Effect::Pull(1),Effect::Connect,Effect::Claim,Effect::Commit,Effect::Reply(1,DeliveryReply::Acknowledge),
                    Effect::Pull(2),Effect::Claim,Effect::Commit,Effect::Reply(2,DeliveryReply::Acknowledge)
                ],"original identity, committed resolution or independent acknowledgments were lost")});
    verify_scenarios(
        FEATURE,
        &steps,
        &["Post-duplicate-window relay retries still settle idempotently at the consumer"],
    )
    .unwrap();
}
