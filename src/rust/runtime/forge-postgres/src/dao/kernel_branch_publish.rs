//! Transactional `PgKernelStore` helpers recording `branch.published` events
//! and `FORGE_GUARDIANS` outbox wakeups under the `0083`/`0084` RLS contract.

use super::kernel_store::PgKernelStore;
use crate::tx::Tx;
use forge_work::branch_publish::{
    build_branch_published_request, record_branch_published, BranchPublishRecordInput,
    BranchPublishedReceipt,
};
use forge_work::kernel::{KernelError, KernelStoreResponse, VisibilityBoundary};

/// Commit `branch.published` inside an active PostgreSQL transaction `tx`.
pub fn record_branch_published_in_tx(
    tx: &mut Tx<'_, '_>,
    owner_id: &str,
    input: BranchPublishRecordInput,
    now_unix_ms: i64,
) -> Result<BranchPublishedReceipt, KernelError> {
    let (request, correlation_id, sub_event_id, stream_name, subject) =
        build_branch_published_request(owner_id, &input, now_unix_ms)?;
    let response =
        PgKernelStore::execute_in_tx(tx, owner_id, VisibilityBoundary::Internal, request)?;
    match response {
        KernelStoreResponse::Committed(committed)
            if committed.head.correlation_id == correlation_id
                && committed.event.sub_event_id == sub_event_id
                && committed.head.overview["repository"].as_str()
                    == Some(input.repository.as_str())
                && committed.head.overview["ref_name"].as_str()
                    == Some(input.ref_name.as_str())
                && committed.head.overview["after_oid"].as_str()
                    == Some(input.after_oid.as_str()) =>
        {
            Ok(BranchPublishedReceipt {
                correlation_id,
                sub_event_id,
                stream_name,
                subject,
                replayed: committed.replayed,
            })
        }
        KernelStoreResponse::Committed(_) => Err(KernelError::Conflict(
            "branch.published identity collided with different ref state".into(),
        )),
        _ => Err(KernelError::Store(
            "unexpected kernel store response for branch.published".into(),
        )),
    }
}

/// Commit `branch.published` through a standalone `PgKernelStore` transaction.
pub fn record_branch_published_pg(
    store: &PgKernelStore,
    input: BranchPublishRecordInput,
    now_unix_ms: i64,
) -> Result<BranchPublishedReceipt, KernelError> {
    record_branch_published(store, store.owner_id(), input, now_unix_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dao::kernel_outbox::PgKernelOutbox;
    use crate::error::AdapterError;
    use crate::io_client::{
        DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
        TransactionClient, TransactionMode,
    };
    use chrono::Utc;
    use forge_core::io_client::IoClient;
    use forge_work::branch_publish::SOURCE_WORKSPACE_PUBLISH;
    use forge_work::event_delivery::{
        BranchPublishedEvent, DeliveryKind, OutboxRequest, OutboxResponse, PublishReceipt,
        GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_STREAM,
    };
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio_postgres::types::Type;
    use uuid::Uuid;

    struct ScriptedTx {
        replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
        sqls: Mutex<Vec<String>>,
        committed: Mutex<usize>,
    }

    impl ScriptedTx {
        fn new() -> Self {
            Self {
                replies: Mutex::new(VecDeque::new()),
                sqls: Mutex::new(Vec::new()),
                committed: Mutex::new(0),
            }
        }
        fn push(&self, reply: Result<StatementResult, AdapterError>) {
            self.replies.lock().unwrap().push_back(reply);
        }
    }

    struct Handle<'a>(&'a ScriptedTx);

    impl StatementClient for Handle<'_> {
        fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
            self.0.sqls.lock().unwrap().push(stmt.sql.to_owned());
            self.0
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected SQL in ScriptedTx")
        }
    }

    impl TransactionClient for ScriptedTx {
        fn execute(
            &self,
            _mode: TransactionMode,
            body: &mut TransactionBody<'_>,
        ) -> Result<(), AdapterError> {
            let mut handle = Handle(self);
            let mut tx = Tx::new(&mut handle);
            body(&mut tx)?;
            *self.committed.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[test]
    fn pg_kernel_store_and_outbox_commit_and_drain_branch_published_in_one_transaction() {
        let tx = Arc::new(ScriptedTx::new());
        let store = PgKernelStore::with_transactions(
            "mission-control",
            VisibilityBoundary::Internal,
            tx.clone(),
        );
        let before = "1".repeat(40);
        let after = "2".repeat(40);

        // Start transaction statements:
        // 1. set_config RLS, 2. load_head FOR UPDATE (empty),
        // 3. INSERT orchestrations, 4. INSERT sub_events, 5. INSERT outbox
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Rows(Vec::new())));
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));

        let receipt = record_branch_published_pg(
            &store,
            BranchPublishRecordInput {
                project_alias: "homelab".into(),
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/feature/agy".into(),
                before_oid: before.clone(),
                after_oid: after.clone(),
                source: SOURCE_WORKSPACE_PUBLISH.into(),
                agent: Some("agy".into()),
                actor_id: "forge-ws-agy".into(),
                tree_sha: Some("3".repeat(40)),
                verification_digest: Some("4".repeat(64)),
                delivery_id: None,
            },
            1_796_950_000_000,
        )
        .unwrap();
        assert!(!receipt.replayed);
        assert_eq!(receipt.stream_name, GUARDIAN_STREAM);
        assert_eq!(receipt.subject, GUARDIAN_MAIN_EVALUATE_SUBJECT);
        assert_eq!(*tx.committed.lock().unwrap(), 1);
        {
            let sqls = tx.sqls.lock().unwrap();
            assert!(sqls[0].contains("set_config('forge.kernel_owner'"));
            assert!(sqls
                .iter()
                .any(|s| s.contains("INSERT INTO forge_kernel.orchestrations")));
            assert!(sqls
                .iter()
                .any(|s| s.contains("INSERT INTO forge_kernel.sub_events")));
            assert!(sqls
                .iter()
                .any(|s| s.contains("INSERT INTO forge_kernel.outbox")));
        }

        // Now verify PgKernelOutbox reserves, decodes, confirms, and prunes `branch.published`.
        let relay_session = Uuid::new_v4();
        let ts = Utc::now();
        let owner = "mission-control".to_string();
        let stream = GUARDIAN_STREAM.to_string();
        let subject = GUARDIAN_MAIN_EVALUATE_SUBJECT.to_string();
        let payload = json!({
            "schema_version": 1,
            "event_id": receipt.sub_event_id.to_string(),
            "kind": "branch.published",
            "repository": "roachmaster/homelab",
            "ref_name": "refs/heads/feature/agy",
            "before_oid": before,
            "after_oid": after,
            "source": SOURCE_WORKSPACE_PUBLISH,
            "agent": "agy",
        });
        let none_ts: Option<chrono::DateTime<Utc>> = None;
        let some_sess: Option<Uuid> = Some(relay_session);
        let some_res: Option<chrono::DateTime<Utc>> = Some(ts);
        let row = DatabaseRow::fixture(vec![
            FixtureColumn::new("outbox_seq", Type::INT8, &11i64),
            FixtureColumn::new("owner_id", Type::TEXT, &owner),
            FixtureColumn::new("correlation_id", Type::UUID, &receipt.correlation_id),
            FixtureColumn::new("sub_event_id", Type::UUID, &receipt.sub_event_id),
            FixtureColumn::new("stream_name", Type::TEXT, &stream),
            FixtureColumn::new("subject", Type::TEXT, &subject),
            FixtureColumn::new("payload", Type::JSONB, &payload),
            FixtureColumn::new("relay_session", Type::UUID, &some_sess),
            FixtureColumn::new("reserved_until", Type::TIMESTAMPTZ, &some_res),
            FixtureColumn::new("confirmed_at", Type::TIMESTAMPTZ, &none_ts),
            FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
        ]);
        // ReserveOutbox, ConfirmOutbox, PruneOutbox (2 statements each: set_config + SQL).
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Rows(vec![row])));
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));

        let outbox = PgKernelOutbox::with_session_and_clock(
            "mission-control",
            tx.clone(),
            relay_session,
            Arc::new(|| 1_796_950_001_000),
        );
        let OutboxResponse::Pending(events) = outbox
            .execute(OutboxRequest::Pending { limit: 16 })
            .unwrap()
        else {
            panic!("expected Pending");
        };
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_id, receipt.sub_event_id);
        assert_eq!(
            events[0].kind,
            DeliveryKind::BranchPublished(BranchPublishedEvent {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/feature/agy".into(),
                before_oid: before,
                after_oid: after,
                source: SOURCE_WORKSPACE_PUBLISH.into(),
                agent: Some("agy".into()),
            })
        );
        assert_eq!(
            outbox
                .execute(OutboxRequest::Confirm {
                    event_id: receipt.sub_event_id,
                    receipt: PublishReceipt {
                        stream: GUARDIAN_STREAM.into(),
                        sequence: 1,
                    },
                })
                .unwrap(),
            OutboxResponse::Confirmed
        );
        assert_eq!(
            outbox
                .execute(OutboxRequest::PruneConfirmed { limit: 16 })
                .unwrap(),
            OutboxResponse::Pruned(1)
        );
    }
}
