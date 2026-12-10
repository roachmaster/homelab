//! PostgreSQL `OutboxRequest` adapter (`PgKernelOutbox`) over `forge_kernel.outbox`.

use super::kernel_store::PgKernelStore;
use crate::config::PgConfig;
use crate::io_client::TransactionClient;
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{DeliveryError, OutboxRequest, OutboxResponse, RelayRetry};
use forge_work::kernel::{KernelOutboxAdapter, VisibilityBoundary, DEFAULT_OUTBOX_LEASE_TTL_SECS};
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

/// Outcome of one dual-relay turn where legacy and kernel relays are strictly isolated.
#[derive(Debug)]
pub struct DualRelayTurn {
    pub legacy: Result<usize, DeliveryError>,
    pub kernel: Option<Result<usize, DeliveryError>>,
    pub kernel_log: Option<String>,
}

/// Run the legacy outbox relay unconditionally and step the kernel outbox relay on its own
/// independent retry schedule so a failing kernel row never blocks legacy task or release wakeups.
pub fn step_dual_relays<L, K>(
    now: Instant,
    kernel_retry: &mut RelayRetry,
    next_kernel: &mut Instant,
    mut run_legacy: L,
    mut run_kernel: K,
) -> DualRelayTurn
where
    L: FnMut() -> Result<usize, DeliveryError>,
    K: FnMut() -> Result<usize, DeliveryError>,
{
    let legacy = run_legacy();
    let mut kernel = None;
    let mut kernel_log = None;
    if now >= *next_kernel {
        match run_kernel() {
            Ok(published) => {
                kernel_retry.reset();
                *next_kernel = now;
                kernel = Some(Ok(published));
            }
            Err(error) => {
                if !kernel_retry.recovering() {
                    kernel_log = Some(format!("forge-event-relay kernel outbox: {error}"));
                }
                *next_kernel = now + kernel_retry.failure_delay();
                kernel = Some(Err(error));
            }
        }
    }
    DualRelayTurn {
        legacy,
        kernel,
        kernel_log,
    }
}

/// Scoped PostgreSQL outbox client driving `OutboxRelay` from `forge_kernel.outbox`.
pub struct PgKernelOutbox {
    adapter: KernelOutboxAdapter<PgKernelStore>,
}

impl PgKernelOutbox {
    pub fn new(config: PgConfig) -> Self {
        let store = PgKernelStore::new(config, VisibilityBoundary::Internal);
        Self {
            adapter: KernelOutboxAdapter::new(store),
        }
    }

    pub fn with_transactions(
        owner_id: impl Into<String>,
        transactions: Arc<dyn TransactionClient>,
    ) -> Self {
        let store =
            PgKernelStore::with_transactions(owner_id, VisibilityBoundary::Internal, transactions);
        Self {
            adapter: KernelOutboxAdapter::new(store),
        }
    }

    pub fn with_session_and_clock(
        owner_id: impl Into<String>,
        transactions: Arc<dyn TransactionClient>,
        relay_session: Uuid,
        clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        let store =
            PgKernelStore::with_transactions(owner_id, VisibilityBoundary::Internal, transactions);
        Self {
            adapter: KernelOutboxAdapter::with_session_and_clock(
                store,
                relay_session,
                DEFAULT_OUTBOX_LEASE_TTL_SECS,
                clock_ms,
            ),
        }
    }

    pub fn owner_id(&self) -> &str {
        self.adapter.inner().owner_id()
    }

    pub const fn relay_session(&self) -> Uuid {
        self.adapter.relay_session()
    }
}

impl IoClient for PgKernelOutbox {
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        self.adapter.execute(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AdapterError;
    use crate::io_client::{
        DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
        TransactionMode,
    };
    use crate::tx::Tx;
    use chrono::Utc;
    use forge_work::event_delivery::{DeliveryKind, PublishReceipt, TASK_STREAM};
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use tokio_postgres::types::Type;

    struct ScriptedOutboxTx {
        replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    }

    impl ScriptedOutboxTx {
        fn new() -> Self {
            Self {
                replies: Mutex::new(VecDeque::new()),
            }
        }

        fn push(&self, reply: Result<StatementResult, AdapterError>) {
            self.replies.lock().unwrap().push_back(reply);
        }
    }

    struct Handle<'a>(&'a ScriptedOutboxTx);

    impl StatementClient for Handle<'_> {
        fn execute(&mut self, _stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
            self.0
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected SQL in ScriptedOutboxTx")
        }
    }

    impl TransactionClient for ScriptedOutboxTx {
        fn execute(
            &self,
            _mode: TransactionMode,
            body: &mut TransactionBody<'_>,
        ) -> Result<(), AdapterError> {
            let mut h = Handle(self);
            let mut tx = Tx::new(&mut h);
            body(&mut tx)
        }
    }

    #[test]
    fn pg_kernel_outbox_reserves_confirms_and_prunes_delivery_events() {
        let tx = Arc::new(ScriptedOutboxTx::new());
        let relay_session = Uuid::new_v4();
        let corr_id = Uuid::new_v4();
        let ev_id = Uuid::new_v4();
        let ts = Utc::now();
        let owner = "mission-control".to_string();
        let stream = TASK_STREAM.to_string();
        let subject = "forge.tasks.dispatch.codex".to_string();
        let payload = json!({
            "schema_version": 1,
            "event_id": ev_id.to_string(),
            "kind": "task_dispatch",
            "task_id": corr_id.to_string(),
            "profile": "codex"
        });
        let none_ts: Option<chrono::DateTime<Utc>> = None;
        let some_sess: Option<Uuid> = Some(relay_session);
        let some_res: Option<chrono::DateTime<Utc>> = Some(ts);
        let row = DatabaseRow::fixture(vec![
            FixtureColumn::new("outbox_seq", Type::INT8, &7i64),
            FixtureColumn::new("owner_id", Type::TEXT, &owner),
            FixtureColumn::new("correlation_id", Type::UUID, &corr_id),
            FixtureColumn::new("sub_event_id", Type::UUID, &ev_id),
            FixtureColumn::new("stream_name", Type::TEXT, &stream),
            FixtureColumn::new("subject", Type::TEXT, &subject),
            FixtureColumn::new("payload", Type::JSONB, &payload),
            FixtureColumn::new("relay_session", Type::UUID, &some_sess),
            FixtureColumn::new("reserved_until", Type::TIMESTAMPTZ, &some_res),
            FixtureColumn::new("confirmed_at", Type::TIMESTAMPTZ, &none_ts),
            FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
        ]);

        // Pending: set_config + UPDATE ... RETURNING
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Rows(vec![row])));
        // Confirm: set_config + UPDATE ... confirmed_at
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));
        // Prune: set_config + DELETE ...
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));

        let outbox = PgKernelOutbox::with_session_and_clock(
            "mission-control",
            tx,
            relay_session,
            Arc::new(|| 1_700_000_000_000),
        );
        let OutboxResponse::Pending(events) = outbox
            .execute(OutboxRequest::Pending { limit: 16 })
            .unwrap()
        else {
            panic!("expected Pending");
        };
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_id, ev_id);
        assert_eq!(
            events[0].kind,
            DeliveryKind::TaskDispatch {
                task_id: corr_id,
                profile: "codex".into(),
            }
        );

        let confirmed = outbox
            .execute(OutboxRequest::Confirm {
                event_id: ev_id,
                receipt: PublishReceipt {
                    stream: TASK_STREAM.into(),
                    sequence: 42,
                },
            })
            .unwrap();
        assert_eq!(confirmed, OutboxResponse::Confirmed);

        let pruned = outbox
            .execute(OutboxRequest::PruneConfirmed { limit: 16 })
            .unwrap();
        assert_eq!(pruned, OutboxResponse::Pruned(1));
    }

    #[test]
    fn finding8_step_dual_relays_isolates_kernel_errors_from_legacy_dispatch() {
        let mut kernel_retry = RelayRetry::default();
        let t0 = Instant::now();
        let mut next_kernel = t0;

        // Turn 1: kernel relay fails with an invalid event error; legacy relay STILL publishes 3 events!
        let turn1 = step_dual_relays(
            t0,
            &mut kernel_retry,
            &mut next_kernel,
            || Ok(3),
            || Err(DeliveryError::InvalidEvent("corrupt kernel outbox row")),
        );
        assert_eq!(turn1.legacy.unwrap(), 3);
        assert!(matches!(
            turn1.kernel,
            Some(Err(DeliveryError::InvalidEvent(_)))
        ));
        assert!(turn1.kernel_log.is_some());
        assert!(kernel_retry.recovering());
        assert!(next_kernel > t0);

        // Turn 2 (during kernel backoff window): kernel relay is skipped; legacy still drains 2 events!
        let mut kernel_called = false;
        let turn2 = step_dual_relays(
            t0,
            &mut kernel_retry,
            &mut next_kernel,
            || Ok(2),
            || {
                kernel_called = true;
                Ok(0)
            },
        );
        assert_eq!(turn2.legacy.unwrap(), 2);
        assert!(turn2.kernel.is_none());
        assert!(!kernel_called);
    }
}
