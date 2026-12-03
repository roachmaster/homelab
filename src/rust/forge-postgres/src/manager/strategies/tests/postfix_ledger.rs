//! Evidence lookup and guard ownership through the injected held-read port.

use bytes::BytesMut;
use forge_work::native_ci_postfix::PostfixLedgerPort;
use forge_work::WorkError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio_postgres::types::{ToSql, Type};
use uuid::Uuid;

use crate::dao::PostfixLedgerDao;
use crate::io_client::{HeldObservation, HeldQuery, HeldReadClient};
use crate::manager::PgPostfixLedger;

struct LockedRead {
    workflow: Uuid,
    review: Uuid,
    event: Uuid,
    observation: Result<bool, &'static str>,
    released: Arc<AtomicBool>,
}

struct Guard(Arc<AtomicBool>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn parameter_bytes(value: &(dyn ToSql + Sync), ty: &Type) -> BytesMut {
    let mut bytes = BytesMut::new();
    value.to_sql_checked(ty, &mut bytes).unwrap();
    bytes
}

impl HeldReadClient for LockedRead {
    fn acquire(&self, query: HeldQuery<'_>) -> Result<Option<HeldObservation>, String> {
        assert!(query.sql.ends_with("FOR SHARE OF e,l,o"));
        let [owner, project, workflow, event, source, review, reservation] = query.parameters
        else {
            panic!("unexpected evidence parameters");
        };
        assert_eq!(parameter_bytes(*owner, &Type::TEXT), "fixture-owner");
        assert_eq!(parameter_bytes(*project, &Type::TEXT), "homelab");
        assert_eq!(
            parameter_bytes(*workflow, &Type::UUID).as_ref(),
            self.workflow.as_bytes()
        );
        assert_eq!(
            parameter_bytes(*event, &Type::UUID).as_ref(),
            self.event.as_bytes()
        );
        assert_eq!(
            parameter_bytes(*review, &Type::UUID).as_ref(),
            self.review.as_bytes()
        );
        assert_eq!(
            parameter_bytes(*source, &Type::TEXT).as_ref(),
            self.review.to_string().as_bytes()
        );
        assert_eq!(
            parameter_bytes(*reservation, &Type::TEXT).as_ref(),
            format!("review-fix.{}", self.review).as_bytes()
        );
        Ok(self
            .observation
            .map_err(str::to_owned)?
            .then(|| HeldObservation {
                value: "fixture-digest".into(),
                guard: Box::new(Guard(self.released.clone())),
            }))
    }
}

#[test]
fn evidence_guard_survives_the_read_and_drops_with_the_workflow_handle() {
    let workflow = Uuid::new_v4();
    let review = Uuid::new_v4();
    let event = Uuid::new_v4();
    let released = Arc::new(AtomicBool::new(false));
    let ledger = PgPostfixLedger::with_dao(PostfixLedgerDao::new(Box::new(LockedRead {
        workflow,
        review,
        event,
        observation: Ok(true),
        released: released.clone(),
    })));
    let lock = ledger
        .acquire("fixture-owner", "homelab", workflow, review, event)
        .unwrap();
    assert_eq!(lock.event_id(), event);
    assert_eq!(lock.source_digest(), "fixture-digest");
    drop(ledger);
    assert!(!released.load(Ordering::SeqCst));
    drop(lock);
    assert!(released.load(Ordering::SeqCst));
}

#[test]
fn missing_evidence_and_transport_failure_have_distinct_outcomes() {
    let workflow = Uuid::new_v4();
    let review = Uuid::new_v4();
    let event = Uuid::new_v4();
    for (observation, expected) in [
        (Ok(false), WorkError::rejected(409, "retry_exhausted")),
        (
            Err("connection dropped"),
            WorkError::store("connection dropped"),
        ),
    ] {
        let released = Arc::new(AtomicBool::new(false));
        let ledger = PgPostfixLedger::with_dao(PostfixLedgerDao::new(Box::new(LockedRead {
            workflow,
            review,
            event,
            observation,
            released: released.clone(),
        })));
        let Err(error) = ledger.acquire("fixture-owner", "homelab", workflow, review, event) else {
            panic!("missing evidence produced a lock");
        };
        assert_eq!(error, expected);
        assert!(!released.load(Ordering::SeqCst));
    }
}
