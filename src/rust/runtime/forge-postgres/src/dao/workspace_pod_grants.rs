//! The supervisor role reads active intents, acquires one irreversible Pod
//! binding per lease, projects authoritative verified publish receipts, and
//! atomically settles `published` dispositions with `branch.published` kernel
//! events + `FORGE_GUARDIANS` outbox wakeups in a single PostgreSQL transaction.
use crate::dao::kernel_branch_publish::record_branch_published_in_tx;
use crate::io_client::{execute_transaction, TransactionMode};
use crate::{boot::DatabaseSessionFactory, AdapterError};
use forge_core::{io_client::IoClient, provider::Factory};
use forge_work::branch_publish::{BranchPublishRecordInput, SOURCE_WORKSPACE_PUBLISH};
use forge_work::worker::workspace_sync::{
    GrantStoreRequest, GrantStoreResult, PendingWriter, WriterIntent,
};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub struct PgWriterGrants(pub(crate) DatabaseSessionFactory);

impl PgWriterGrants {
    pub fn new(sessions: DatabaseSessionFactory) -> Self {
        Self(sessions)
    }

    fn record_published_atomic(
        &self,
        lease: Uuid,
        job: Uuid,
        pod: Uuid,
        evidence: &serde_json::Value,
    ) -> Result<GrantStoreResult, AdapterError> {
        let now_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
            .ok_or_else(|| AdapterError::Protocol("system clock unavailable".into()))?;
        execute_transaction(&self.0, TransactionMode::Default, |tx| {
            let Some(settled) = tx.call_json(
                "SELECT forge_workspace_supervisor_api.record_published($1,$2,$3,$4)",
                &[&lease, &job, &pod, evidence],
            )?
            else {
                return Ok(GrantStoreResult::Recorded(false));
            };
            let req_str = |key: &str| -> Result<String, AdapterError> {
                settled
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        AdapterError::Protocol(format!(
                            "missing `{key}` in workspace publish settlement"
                        ))
                    })
            };
            let owner_id = req_str("owner_id")?;
            let project_alias = req_str("project_alias")?;
            let agent = req_str("agent")?;
            let repository = req_str("repository")?;
            let ref_name = req_str("ref_name")?;
            let before_oid = req_str("before_oid")?;
            let after_oid = req_str("after_oid")?;
            let tree_sha = req_str("tree_sha")?;
            let verification_digest = req_str("verification_digest")?;
            record_branch_published_in_tx(
                tx,
                &owner_id,
                BranchPublishRecordInput {
                    project_alias,
                    repository,
                    ref_name,
                    before_oid,
                    after_oid,
                    source: SOURCE_WORKSPACE_PUBLISH.into(),
                    agent: Some(agent.clone()),
                    actor_id: format!("forge-ws-{agent}"),
                    tree_sha: Some(tree_sha),
                    verification_digest: Some(verification_digest),
                    delivery_id: None,
                },
                now_unix_ms,
            )
            .map_err(|err| AdapterError::Protocol(err.to_string()))?;
            Ok(GrantStoreResult::Recorded(true))
        })
    }

    fn process(&self, request: GrantStoreRequest) -> Result<GrantStoreResult, AdapterError> {
        match request {
            GrantStoreRequest::Record {
                lease,
                job,
                pod,
                evidence,
            } if evidence["outcome"]["status"] == "published" => {
                self.record_published_atomic(lease, job, pod, &evidence)
            }
            GrantStoreRequest::Probe {
                lease,
                job,
                pod,
                unknown,
            } => {
                let mut db = self.0.create()?;
                let reply = db.call_text(
                    "SELECT forge_workspace_supervisor_api.probe($1,$2,$3,$4)",
                    &[&lease, &job, &pod, &unknown],
                )?;
                match reply.as_deref() {
                    Some("observed" | "tracking" | "already_alerted" | "fenced") => {
                        Ok(GrantStoreResult::Probed { new_alert: false })
                    }
                    Some("new_alert") => Ok(GrantStoreResult::Probed { new_alert: true }),
                    _ => Err(AdapterError::Protocol(
                        "invalid workspace probe acknowledgment".into(),
                    )),
                }
            }
            GrantStoreRequest::Pending => {
                let mut db = self.0.create()?;
                let rows = db.query_rows(
                    "SELECT * FROM forge_workspace_supervisor_api.pending()",
                    &[],
                )?;
                let mut writers = Vec::with_capacity(rows.len());
                for row in rows {
                    let raw: serde_json::Value = row.try_get("intent")?;
                    let intent: WriterIntent = serde_json::from_value(raw)
                        .map_err(|_| AdapterError::Protocol("invalid workspace intent".into()))?;
                    if intent.lease != row.try_get::<_, Uuid>("lease")? {
                        return Err(AdapterError::Protocol(
                            "workspace lease differs from intent".into(),
                        ));
                    }
                    writers.push(PendingWriter {
                        generation: row.try_get("generation")?,
                        intent,
                        job_uid: row.try_get("job_uid")?,
                        pod_uid: row.try_get("pod_uid")?,
                    });
                }
                Ok(GrantStoreResult::Pending(writers))
            }
            GrantStoreRequest::Record {
                lease,
                job,
                pod,
                evidence,
            } => {
                let mut db = self.0.create()?;
                db.call_bool(
                    if evidence["outcome"]["status"] == "oom_killed" {
                        "SELECT forge_workspace_supervisor_api.record_oom($1,$2,$3,$4)"
                    } else if evidence["outcome"]["status"] == "prepared"
                        && evidence["outcome"]["checkout"].get("bundle").is_some()
                    {
                        "SELECT forge_workspace_supervisor_api.record_prepared($1,$2,$3,$4)"
                    } else {
                        "SELECT forge_workspace_supervisor_api.record_stop($1,$2,$3,$4)"
                    },
                    &[&lease, &job, &pod, &evidence],
                )
                .map(GrantStoreResult::Recorded)
            }
            GrantStoreRequest::Bind { lease, job, pod } => {
                let mut db = self.0.create()?;
                db.call_json(
                    "SELECT forge_workspace_supervisor_api.writer_grant_with_claim($1,$2,$3)",
                    &[&lease, &job, &pod],
                )
                .map(GrantStoreResult::Bound)
            }
            GrantStoreRequest::VerifiedPublishReceipt { lease, job, pod } => {
                let mut db = self.0.create()?;
                db.call_json(
                    "SELECT forge_workspace_supervisor_api.verified_publish_receipt($1,$2,$3)",
                    &[&lease, &job, &pod],
                )
                .map(GrantStoreResult::VerifiedPublishReceipt)
            }
        }
    }
}

impl IoClient for PgWriterGrants {
    type Request = GrantStoreRequest;
    type Response = GrantStoreResult;
    type Error = String;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, String> {
        self.process(request).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io_client::{
        DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
        StatementResult, TransactionBody,
    };
    use crate::{PgConfig, Tx};
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio_postgres::types::Type;

    struct ScriptedSession {
        replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
        sqls: Mutex<Vec<String>>,
        committed: Mutex<usize>,
        rolled_back: Mutex<usize>,
    }

    impl ScriptedSession {
        fn new() -> Self {
            Self {
                replies: Mutex::new(VecDeque::new()),
                sqls: Mutex::new(Vec::new()),
                committed: Mutex::new(0),
                rolled_back: Mutex::new(0),
            }
        }
        fn push(&self, reply: Result<StatementResult, AdapterError>) {
            self.replies.lock().unwrap().push_back(reply);
        }
    }

    struct Handle(Arc<ScriptedSession>);

    impl StatementClient for Handle {
        fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
            self.0.sqls.lock().unwrap().push(stmt.sql.to_owned());
            self.0
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected SQL in ScriptedSession")
        }
    }

    impl SessionClient for Handle {
        fn transaction(
            &mut self,
            _mode: TransactionMode,
            body: &mut TransactionBody<'_>,
        ) -> Result<(), AdapterError> {
            let result = body(&mut Tx::new(self));
            if result.is_ok() {
                *self.0.committed.lock().unwrap() += 1;
            } else {
                *self.0.rolled_back.lock().unwrap() += 1;
            }
            result
        }
    }

    impl SessionProvider for ScriptedSession {
        fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
            unreachable!("use Arc wrapper")
        }
    }

    struct ArcProvider(Arc<ScriptedSession>);
    impl SessionProvider for ArcProvider {
        fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
            Ok(Box::new(Handle(Arc::clone(&self.0))))
        }
    }

    #[test]
    fn record_published_commits_order_and_kernel_outbox_in_one_transaction_and_rolls_back_on_error()
    {
        let session = Arc::new(ScriptedSession::new());
        let mut cfg = PgConfig::new("mission-control");
        cfg.user = "forge_workspace_supervisor".into();
        let grants = PgWriterGrants(DatabaseSessionFactory::with_provider(
            cfg,
            Arc::new(ArcProvider(Arc::clone(&session))),
        ));
        let lease = Uuid::new_v4();
        let job = Uuid::new_v4();
        let pod = Uuid::new_v4();
        let receipt_id = Uuid::new_v4();
        let settlement = Some(json!({
            "owner_id": "mission-control",
            "project_alias": "homelab",
            "agent": "agy",
            "repository": "roachmaster/homelab",
            "ref_name": "refs/heads/feature/agy",
            "before_oid": "1".repeat(40),
            "after_oid": "2".repeat(40),
            "tree_sha": "3".repeat(40),
            "verification_digest": "4".repeat(64),
            "receipt_id": receipt_id,
            "replayed": false,
        }));
        let evidence = json!({
            "pod": {"metadata": {"uid": pod}},
            "outcome": {
                "status": "published",
                "ref_name": "refs/heads/feature/agy",
                "before_oid": "1".repeat(40),
                "after_oid": "2".repeat(40),
                "tree_sha": "3".repeat(40),
                "verification_digest": "4".repeat(64),
            }
        });

        // 1. Atomic commit path: record_published + set_config + load_head + INSERT orchestrations + sub_events + outbox
        session.push(Ok(StatementResult::OptionalRow(Some(
            DatabaseRow::fixture(vec![FixtureColumn::new(
                "record_published",
                Type::JSONB,
                &settlement,
            )]),
        ))));
        session.push(Ok(StatementResult::Affected(1)));
        session.push(Ok(StatementResult::Rows(Vec::new())));
        session.push(Ok(StatementResult::Affected(1)));
        session.push(Ok(StatementResult::Affected(1)));
        session.push(Ok(StatementResult::Affected(1)));

        let result = grants
            .execute(GrantStoreRequest::Record {
                lease,
                job,
                pod,
                evidence: evidence.clone(),
            })
            .unwrap();
        assert!(matches!(result, GrantStoreResult::Recorded(true)));
        assert_eq!(*session.committed.lock().unwrap(), 1);
        assert_eq!(*session.rolled_back.lock().unwrap(), 0);
        {
            let sqls = session.sqls.lock().unwrap();
            assert_eq!(
                sqls[0],
                "SELECT forge_workspace_supervisor_api.record_published($1,$2,$3,$4)"
            );
            assert!(sqls[1].contains("set_config('forge.kernel_owner'"));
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

        // 2. Rollback path: if kernel outbox insert fails, the single tx rolls back cleanly.
        session.push(Ok(StatementResult::OptionalRow(Some(
            DatabaseRow::fixture(vec![FixtureColumn::new(
                "record_published",
                Type::JSONB,
                &settlement,
            )]),
        ))));
        session.push(Ok(StatementResult::Affected(1)));
        session.push(Ok(StatementResult::Rows(Vec::new())));
        session.push(Ok(StatementResult::Affected(1)));
        session.push(Ok(StatementResult::Affected(1)));
        session.push(Err(AdapterError::Protocol(
            "simulated outbox failure".into(),
        )));

        let err = grants
            .execute(GrantStoreRequest::Record {
                lease,
                job,
                pod,
                evidence,
            })
            .err()
            .expect("kernel outbox failure must abort the settlement transaction");
        assert!(err.contains("simulated outbox failure"), "{err}");
        assert_eq!(*session.committed.lock().unwrap(), 1);
        assert_eq!(*session.rolled_back.lock().unwrap(), 1);
    }
}
