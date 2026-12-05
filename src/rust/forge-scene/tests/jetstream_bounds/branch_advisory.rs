//! The relay records the original event and broker incident before replying.
//! PostgreSQL's real row visibility and replay locking are covered by the paired suite.
use super::*;
use forge_postgres::{
    boot::delivery_advisory::{consume_advisory, AdvisoryDelivery, AdvisoryPull},
    jetstream_outbox::{PgDeliveryAlerts, PgOutbox},
};
use serde_json::json;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Diagnostic {
    id: String,
    pool: String,
    sequence: i64,
    attempts: i64,
    event: Uuid,
}

#[derive(Default)]
struct State {
    ready: bool,
    accept_write: bool,
    lose_next_ack: bool,
    calls: Vec<&'static str>,
    pending: Option<Diagnostic>,
    commits: Vec<Diagnostic>,
}
#[derive(Default, Clone)]
struct Ports(Arc<Mutex<State>>);

impl SessionProvider for Ports {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(self.clone()))
    }
}
impl SessionClient for Ports {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        assert_eq!(mode, TransactionMode::Default);
        let result = body(&mut Tx::new(self));
        let mut s = self.0.lock().unwrap();
        if let Some(write) = s.pending.take() {
            if result.is_ok() {
                s.commits.push(write);
                s.calls.push("commit diagnostic");
            }
        }
        result
    }
}
impl StatementClient for Ports {
    fn execute(&mut self, q: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let mut s = self.0.lock().unwrap();
        let row = match q.sql {
            "SELECT forge_schema_api.admit($1,$2)" => {
                FixtureColumn::new("admit", Type::TEXT, &"ready")
            }
            "SELECT forge_event_relay_api.delivery_alerts_ready()" => {
                s.calls.push("storage ready");
                FixtureColumn::new("ready", Type::BOOL, &s.ready)
            }
            "SELECT forge_event_relay_api.record_max_delivery($1,$2,$3,$4,$5)" => {
                assert_eq!(q.parameters.len(), 5);
                s.calls.push("write diagnostic");
                if s.accept_write {
                    s.pending = Some(Diagnostic {
                        id: parameter(&q, 0, Type::TEXT),
                        pool: parameter(&q, 1, Type::TEXT),
                        sequence: parameter(&q, 2, Type::INT8),
                        attempts: parameter(&q, 3, Type::INT8),
                        event: parameter(&q, 4, Type::UUID),
                    });
                }
                FixtureColumn::new("accepted", Type::BOOL, &s.accept_write)
            }
            unexpected => panic!("unexpected relay SQL {unexpected}"),
        };
        Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
            vec![row],
        ))))
    }
}

struct Message {
    ports: Ports,
    payload: Vec<u8>,
}
impl AdvisoryPull for Ports {
    fn pull(
        &self,
        wait: Duration,
    ) -> Result<Option<Box<dyn AdvisoryDelivery + '_>>, DeliveryError> {
        assert_eq!(wait, Duration::from_millis(100));
        self.0.lock().unwrap().calls.push("pull");
        let payload = serde_json::to_vec(&json!({"type":"io.nats.jetstream.advisory.v1.max_deliver",
            "stream":"FORGE_TASKS","consumer":PROFILE,"stream_seq":87,"deliveries":8,"id":"incident-21"})).unwrap();
        Ok(Some(Box::new(Message {
            ports: self.clone(),
            payload,
        })))
    }
}
impl AdvisoryDelivery for Message {
    fn subject(&self) -> &str {
        "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.grok-primary"
    }
    fn payload(&self) -> &[u8] {
        &self.payload
    }
    fn original_event(&self, pool: &str, sequence: u64) -> Result<Option<String>, DeliveryError> {
        assert_eq!((pool, sequence), (PROFILE, 87));
        self.ports.0.lock().unwrap().calls.push("read original");
        Ok(Some(EVENT.to_string()))
    }
    fn acknowledge(&self) -> Result<(), DeliveryError> {
        let mut s = self.ports.0.lock().unwrap();
        s.calls.push("ack");
        if std::mem::take(&mut s.lose_next_ack) {
            return Err(DeliveryError::Publisher("lost ACK".into()));
        }
        Ok(())
    }
    fn retry_after(&self, delay: Duration) -> Result<(), DeliveryError> {
        assert_eq!(delay, Duration::from_secs(5));
        self.ports.0.lock().unwrap().calls.push("delayed NAK");
        Ok(())
    }
}

impl Ports {
    fn store(&self) -> PgDeliveryAlerts {
        let mut config = PgConfig::new("mission-control");
        config.user = "forge_event_relay".into();
        PgDeliveryAlerts(PgOutbox::with_sessions(
            DatabaseSessionFactory::with_transport(config, Arc::new(self.clone())),
        ))
    }
}

#[test]
fn relay_reports_the_original_task_event_and_replays_a_lost_ack_after_commit() {
    let steps=Steps::<Ports>::new()
        .given("Forge can monitor JetStream max-deliver advisories alongside durable task state",|p,_|{
            let mut s=p.0.lock().unwrap();
            s.ready=true; s.accept_write=true; s.lose_next_ack=true; Ok(())})
        .when("a malformed or contract-failing delivery exhausts its max_deliver ceiling without acknowledgment",|p,_|{
            let err=consume_advisory(p,&p.store()).unwrap_err();
            ensure(err.to_string().contains("lost ACK"),"first broker ACK should lose its reply")?;
            consume_advisory(p,&p.store()).map_err(|e|e.to_string())})
        .then("the advisory handler records a durable dead-letter diagnostic and alert against the affected event",|p,_|{
            let state=p.0.lock().unwrap();
            let expected=Diagnostic{id:"incident-21".into(),pool:PROFILE.into(),sequence:87,attempts:8,event:EVENT};
            ensure(state.commits==[expected.clone(),expected],"replay sent a different advisory, event or pool to the store")})
        .then("the task never remains silently stranded in queued state without visibility",|p,_|{
            ensure(p.0.lock().unwrap().calls==["storage ready","pull","read original","write diagnostic","commit diagnostic","ack","delayed NAK",
              "storage ready","pull","read original","write diagnostic","commit diagnostic","ack"],"advisory was acknowledged before its trace back to the original task event committed")});
    verify_scenarios(
        FEATURE,
        &steps,
        &["Exhausting max_deliver escalates a poison notification into durable inspection"],
    )
    .unwrap();
}

#[test]
fn unavailable_alert_storage_defers_pulls_and_unconfirmed_writes_leave_the_message_eligible() {
    let p = Ports::default();
    let store = p.store();
    assert!(consume_advisory(&p, &store).is_err());
    assert_eq!(p.0.lock().unwrap().calls, ["storage ready"]);
    p.0.lock().unwrap().ready = true;
    assert_eq!(
        consume_advisory(&p, &store).unwrap_err(),
        DeliveryError::Contract("unconfirmed delivery diagnostic")
    );
    let s = p.0.lock().unwrap();
    assert!(s.commits.is_empty());
    assert_eq!(
        s.calls,
        [
            "storage ready",
            "storage ready",
            "pull",
            "read original",
            "write diagnostic",
            "delayed NAK"
        ]
    );
}
