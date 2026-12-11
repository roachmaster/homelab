//! Drive the installed schema task through a transport limited to the owned PG16 socket.
//! A database-side DDL failure occurs after the migration transaction has written a table.
use super::{Database, SOURCE};
use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
use forge_core::{io_client::IoClient, task::Task};
use forge_k8s::{
    k3s::schema_pipeline::{SchemaAction, SchemaTask},
    K3sRequest, K3sResponse, K8sError,
};
use forge_postgres::pg_fixture::{pg16_available, sql_dir};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use std::{cell::RefCell, fs, sync::Arc};

struct FixturePod<'a> {
    db: &'a Database,
    operations: &'a RefCell<Vec<(String, bool)>>,
}
impl IoClient for FixturePod<'_> {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, req: K3sRequest) -> Result<K3sResponse, K8sError> {
        let K3sRequest::PostgresSchema {
            database, pod, sql, ..
        } = req
        else {
            panic!("schema preflight requested an unexpected cluster operation");
        };
        assert!(matches!(database.as_str(), "postgres" | "forge_agent"));
        assert_eq!(pod, "postgres-0");
        let sql = String::from_utf8(sql).unwrap();
        let preflight = sql.contains("\\set forge_schema_preflight on");
        self.operations
            .borrow_mut()
            .push((database.clone(), preflight));
        let path = self.db.cluster.root.join("schema-order.sql");
        fs::write(&path, format!("\\connect {database}\n{sql}")).unwrap();
        let (exit_code, stdout, stderr) = self
            .db
            .cluster
            .run_sql_script(&path, "postgres")
            .map_err(K8sError::Validation)?;
        Ok(K3sResponse {
            exit_code,
            stdout: stdout.into_bytes(),
            stderr,
        })
    }
}

#[derive(Default)]
struct World {
    db: Option<Database>,
    operations: RefCell<Vec<(String, bool)>>,
    failed_during_preflight: bool,
}
const FAIL_AFTER_DDL: &str = r#"
CREATE FUNCTION public.fail_fixture_migration() RETURNS event_trigger LANGUAGE plpgsql AS $$
BEGIN
    IF current_database()='forge_agent' AND to_regclass('forge_agent.schema_migrations') IS NOT NULL THEN
        RAISE EXCEPTION 'fixture DDL rejected after the ledger was created';
    END IF;
END; $$;
CREATE EVENT TRIGGER fixture_migration_refusal ON ddl_command_end WHEN TAG IN ('CREATE TABLE')
EXECUTE FUNCTION public.fail_fixture_migration();
"#;

#[test]
#[ignore = "protected main requires disposable PostgreSQL 16"]
fn failed_ddl_is_rolled_back_before_forge_can_advance_the_rollout() {
    assert!(
        pg16_available(),
        "protected preflight requires disposable PostgreSQL 16"
    );
    let steps=Steps::<World>::new()
        .given("the migration runner can execute transactional DDL preflight against staging or dry-run locks",|w,_|{
            let db=Database::new(false)?;
            let admin=db.runtime.block_on(db.cluster.connect("postgres"))?;
            db.sql(&admin,FAIL_AFTER_DDL)?;
            w.db=Some(db);
            Ok(())
        })
        .when("a migration script fails validation, checksum verification, or lock acquisition timeout",|w,_|{
            let db=w.db.as_ref().unwrap();
            let task=SchemaTask::new(FixturePod{db,operations:&w.operations},Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default()))));
            let error=task.run((sql_dir(),SchemaAction::Apply{pod:"postgres-0".into()})).unwrap_err();
            w.failed_during_preflight=matches!(error,K8sError::CommandFailed{ref command,ref stderr,..} if command=="schema phase preflight" && stderr.contains("fixture DDL rejected after the ledger was created"));
            Ok(())
        })
        .then("the transaction rolls back completely and no service deployment is updated",|w,_|{
            let db=w.db.as_ref().unwrap();
            let admin=db.runtime.block_on(db.cluster.connect("postgres"))?;
            let row=db.runtime.block_on(admin.query_one("SELECT to_regclass('forge_agent.schema_migrations') IS NULL, pg_try_advisory_xact_lock(20261111,1)",&[])).map_err(|e|e.to_string())?;
            ensure(w.failed_during_preflight && row.get::<_,bool>(0) && row.get::<_,bool>(1)
                && *w.operations.borrow()==[("postgres".into(),false),("forge_agent".into(),true)],
                "partial migration escaped rollback, retained its lock or issued a downstream mutation")
        });
    assert_eq!(
        verify_scenarios(
            SOURCE,
            &steps,
            &["Failed migration preflight halts rollout before mutating schema or pods"]
        )
        .unwrap()
        .scenarios,
        1
    );
}
