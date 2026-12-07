//! CI event admission, emission, replay, and rollback through selected sessions.

use crate::ci_event_store::PgCiEventStore;
use crate::config::PgConfig;
use forge_ci_common::config::{parse_jenkins_config, JenkinsConfig};
use forge_ci_common::events::{JenkinsEventEmit, JenkinsEventEmitParams};
use forge_ci_common::store::{JenkinsStoreError, JenkinsStorePort};
use serde_json::json;

const PROJECT: &str = "homelab";
const INSTANCE: &str = "fixture-ci";
const JOB: &str = "forge-native-candidate";

fn config() -> JenkinsConfig {
    parse_jenkins_config(&json!({
        "owner":"fixture-owner",
        "allowed_projects":[PROJECT],
        "allowed_instances":{
            INSTANCE: {"origin":"https://jenkins.invalid","hmac_secret_env":"FIXTURE_SECRET"}
        },
        "allowed_jobs":{PROJECT:[JOB]},
        "consumers":[{"name":"observer","handler":"observation","event_kinds":["build_completed"]}]
    }))
    .unwrap()
}

fn event() -> JenkinsEventEmit {
    JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: PROJECT.into(),
        jenkins_instance: INSTANCE.into(),
        job_name: JOB.into(),
        delivery_id: "fixture-completed-31".into(),
        event_kind: "build_completed".into(),
        occurred_at: "2026-12-03T00:10:00Z".into(),
        summary: "Fixture verification passed".into(),
        build_number: Some(31),
        queue_id: Some(17),
        build_result: Some("success".into()),
        commit_sha: Some("a".repeat(40)),
        branch: Some("feature/codex".into()),
        build_url: Some("https://jenkins.invalid/job/forge-native-candidate/31/".into()),
        ..Default::default()
    })
    .unwrap()
}

fn without_database() -> PgCiEventStore {
    // An unavailable connection cannot masquerade as a validation rejection.
    let mut pg = PgConfig::new("fixture-owner");
    pg.host.clear();
    PgCiEventStore::new(config(), pg)
}

#[test]
fn event_admission_checks_subscription_source_and_typed_fields_before_sql() {
    let mut store = without_database();
    let original = event();
    let denied = JenkinsStoreError::rejected(403, "denied");
    for event in [
        JenkinsEventEmit {
            project_alias: "other".into(),
            ..original.clone()
        },
        JenkinsEventEmit {
            jenkins_instance: "other".into(),
            ..original.clone()
        },
        JenkinsEventEmit {
            job_name: "other".into(),
            ..original.clone()
        },
    ] {
        assert_eq!(store.emit(&event), Err(denied.clone()));
    }
    assert_eq!(
        store.emit(&JenkinsEventEmit {
            build_url: Some("https://another.invalid/job/native/31/".into()),
            ..original.clone()
        }),
        Err(JenkinsStoreError::rejected(400, "invalid_request"))
    );
    for (event, error) in [
        (
            JenkinsEventEmit {
                build_number: Some(i64::MAX),
                ..original.clone()
            },
            "Invalid build_number",
        ),
        (
            JenkinsEventEmit {
                duration_ms: Some(i64::MAX),
                ..original.clone()
            },
            "Invalid duration_ms",
        ),
        (
            JenkinsEventEmit {
                occurred_at: "bad date".into(),
                ..original.clone()
            },
            "Invalid Jenkins timestamp",
        ),
        (
            JenkinsEventEmit {
                started_at: Some("bad date".into()),
                ..original.clone()
            },
            "Invalid Jenkins timestamp",
        ),
        (
            JenkinsEventEmit {
                action_id: Some("bad action".into()),
                ..original
            },
            "Invalid action_id",
        ),
    ] {
        assert_eq!(
            store.emit(&event),
            Err(JenkinsStoreError::Value(error.into()))
        );
    }
}

#[test]
fn scoped_reads_and_claims_reject_invalid_parameters_without_connecting() {
    let mut store = without_database();
    let denied = JenkinsStoreError::rejected(403, "denied");
    assert_eq!(
        store.list_events("other", 0, 10, None, None, None),
        Err(denied.clone())
    );
    assert_eq!(store.get_event("other", "irrelevant"), Err(denied.clone()));
    assert_eq!(
        store.get_observation(PROJECT, "unknown", JOB, "irrelevant"),
        Err(denied)
    );
    for result in [
        store.list_events(PROJECT, -1, 10, None, None, None),
        store.list_events(PROJECT, 0, 0, None, None, None),
        store.list_events(PROJECT, 0, 10, Some("../invalid"), None, None),
        store.list_events(PROJECT, 0, 10, None, None, Some("abbreviated")),
        store.get_event(PROJECT, "invalid-event"),
        store.list_deliveries(PROJECT, None, None, 0, Some("observer"), 10),
        store.list_deliveries(PROJECT, Some("bad name"), None, 0, None, 10),
    ] {
        assert!(
            matches!(result, Err(JenkinsStoreError::Value(_))),
            "{result:?}"
        );
    }
    assert_eq!(
        store.list_deliveries(PROJECT, None, Some("unknown"), 0, None, 10),
        Err(JenkinsStoreError::rejected(400, "invalid_request"))
    );
    assert!(store.claim_next(&[], "fixture", None).unwrap().is_none());
    assert!(matches!(
        store.claim_next(&["observer".into()], "fixture", Some(1)),
        Err(JenkinsStoreError::Value(_))
    ));
    assert_eq!(
        store.renew_lease("bad-row", "bad-token", None),
        Err(JenkinsStoreError::Value("Invalid delivery_row_id".into()))
    );
    let valid_row = "11111111-1111-4111-8111-111111111111";
    assert_eq!(
        store.complete_delivery(valid_row, "bad-token", &"a".repeat(64)),
        Err(JenkinsStoreError::Value("Invalid lease_token".into()))
    );
    assert_eq!(
        store.fail_delivery(valid_row, "bad-token", "fixture", true, None, None),
        Err(JenkinsStoreError::Value("Invalid lease_token".into()))
    );
}

mod emission {
    use super::*;
    use crate::boot::DatabaseSessionFactory;
    use crate::io_client::{
        DatabaseRow, FixtureColumn, ScriptedTransactions, SessionClient, SessionProvider,
        Statement, StatementClient, StatementKind, StatementResult, Step, TransactionBody,
        TransactionClient, TransactionMode,
    };
    use crate::AdapterError;
    use std::sync::Arc;
    use tokio_postgres::types::Type;

    #[derive(Clone)]
    struct Sessions(Arc<ScriptedTransactions>);

    impl SessionProvider for Sessions {
        fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
            Ok(Box::new(self.clone()))
        }
    }

    impl StatementClient for Sessions {
        fn execute(&mut self, _: Statement<'_>) -> Result<StatementResult, AdapterError> {
            panic!("Jenkins used a session statement outside its transaction");
        }
    }

    impl SessionClient for Sessions {
        fn transaction(
            &mut self,
            mode: TransactionMode,
            body: &mut TransactionBody<'_>,
        ) -> Result<(), AdapterError> {
            self.0.execute(mode, body)
        }
    }

    fn step(sql: &'static str, count: usize, rows: Vec<DatabaseRow>) -> Step {
        Step::new(sql, StatementKind::Rows, count, StatementResult::Rows(rows))
    }

    fn affected(sql: &'static str, count: usize) -> Step {
        Step::new(
            sql,
            StatementKind::Execute,
            count,
            StatementResult::Affected(1),
        )
    }

    fn begin() -> [Step; 4] {
        [
            Step::execute("SET LOCAL lock_timeout = '4s'"),
            Step::execute("SET LOCAL statement_timeout = '5s'"),
            affected("pg_advisory_xact_lock", 2),
            affected("pg_advisory_xact_lock", 2),
        ]
    }

    fn fixture(config: JenkinsConfig) -> (PgCiEventStore, Arc<ScriptedTransactions>) {
        let transactions = Arc::new(ScriptedTransactions::default());
        let factory = DatabaseSessionFactory::with_provider(
            PgConfig::new("fixture-owner"),
            Arc::new(Sessions(transactions.clone())),
        );
        (PgCiEventStore::with_sessions(config, factory), transactions)
    }

    #[test]
    fn emits_once_then_replays_without_enqueuing_and_rolls_back_a_conflict() {
        const ID: &str = "11111111-1111-4111-8111-111111111111";
        let event = event();
        let digest = event.payload_sha256();
        let (mut store, transactions) = fixture(config());
        transactions.expect(
            TransactionMode::Default,
            begin().into_iter().chain([
                step("delivery_id = $4", 4, vec![]),
                step("pending_count", 1, vec![]),
                step("next_seq", 2, vec![]),
                step(
                    "INSERT INTO forge_agent.jenkins_events",
                    27,
                    vec![DatabaseRow::fixture(vec![
                        FixtureColumn::new("event_id", Type::TEXT, &ID),
                        FixtureColumn::new("project_alias", Type::TEXT, &PROJECT),
                        FixtureColumn::new("sequence", Type::INT8, &1_i64),
                        FixtureColumn::new("payload_sha256", Type::TEXT, &digest),
                    ])],
                ),
                affected("INSERT INTO forge_agent.jenkins_event_deliveries", 6),
                affected("pg_catalog.pg_notify", 1),
            ]),
        );
        assert_eq!(
            store.emit(&event).unwrap(),
            json!({
                "event_id": ID, "project_alias": PROJECT, "sequence": 1, "payload_sha256": digest,
                "deduplicated": false, "deliveries_queued": 1,
            })
        );

        let mut row = event.semantic_payload();
        row["event_id"] = json!(ID);
        row["sequence"] = json!(1);
        row["payload_sha256"] = json!(digest);
        transactions.expect(
            TransactionMode::Default,
            begin().into_iter().chain([
                step(
                    "delivery_id = $4",
                    4,
                    vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                        "j",
                        Type::JSONB,
                        &row,
                    )])],
                ),
                step(
                    "count(*) AS count",
                    1,
                    vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                        "count",
                        Type::INT8,
                        &1_i64,
                    )])],
                ),
            ]),
        );
        assert_eq!(
            store.emit(&event).unwrap(),
            json!({
                "event_id": ID, "project_alias": PROJECT, "sequence": 1, "payload_sha256": digest,
                "deduplicated": true, "deliveries_queued": 1,
            })
        );

        transactions.expect(
            TransactionMode::Default,
            begin().into_iter().chain([step(
                "delivery_id = $4",
                4,
                vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "j",
                    Type::JSONB,
                    &row,
                )])],
            )]),
        );
        let conflict = JenkinsEventEmit {
            summary: "different event".into(),
            ..event
        };
        assert_eq!(
            store.emit(&conflict),
            Err(JenkinsStoreError::rejected(409, "idempotency_conflict"))
        );
        assert_eq!(transactions.finished(), [true, true, false]);
    }

    #[test]
    fn capacity_failure_rolls_back_before_writing_the_event_or_signaling() {
        let config = config();
        let capacity = config.max_pending_deliveries;
        let (mut store, transactions) = fixture(config);
        transactions.expect(
            TransactionMode::Default,
            begin().into_iter().chain([
                step("delivery_id = $4", 4, vec![]),
                step(
                    "pending_count",
                    1,
                    vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                        "pending_count",
                        Type::INT8,
                        &capacity,
                    )])],
                ),
            ]),
        );
        assert_eq!(
            store.emit(&event()),
            Err(JenkinsStoreError::rejected(503, "queue_full"))
        );
        assert_eq!(transactions.finished(), [false]);
    }
}
