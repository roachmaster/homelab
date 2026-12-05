//! Supported binary admission against the designated socket-only PostgreSQL 16 fixture.
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_postgres::{
    boot::register_worker,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    PgConfig,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use std::{sync::Barrier, thread};
use tokio::runtime::Runtime;

const SOURCE: &str = include_str!("../features/forge_postgres_schema_rollout_safety.feature");
const DOWNGRADE: &str =
    "Contract-phase migrations refuse automatic downgrade to an incompatible binary";
const LEADERS: &str =
    "Concurrent service pods wait for the single migration leader before serving traffic";

struct Database {
    cluster: DisposablePostgresCluster,
    runtime: Runtime,
}
impl Database {
    fn new(migrated: bool) -> Result<Self, String> {
        let cluster = if migrated {
            DisposablePostgresCluster::start()?
        } else {
            DisposablePostgresCluster::start_provisioned()?
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { cluster, runtime })
    }
    fn open(&self, role: &str) -> Result<forge_postgres::PgSession, String> {
        let mut cfg = PgConfig::new("rollout-probe");
        cfg.host = self.cluster.root.to_string_lossy().into_owned();
        cfg.user = role.into();
        let factory = Registry::new()
            .register(register_worker(cfg).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?
            .into_factories()
            .1;
        factory.create().map_err(|e| e.to_string())
    }
    fn query_from(&self, role: &str) -> Result<i32, String> {
        self.open(role)?
            .call_scalar::<i32>("SELECT 42", &[])
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "missing result".into())
    }
    fn sql(&self, client: &tokio_postgres::Client, sql: &str) -> Result<(), String> {
        self.runtime
            .block_on(client.batch_execute(sql))
            .map_err(|e| e.to_string())
    }
}
#[derive(Default)]
struct World {
    db: Option<Database>,
    before: Vec<Result<i32, String>>,
    after: Vec<Result<i32, String>>,
    versions: Option<(i64, i64, i32)>,
    compatible: Option<String>,
    cached: Option<forge_postgres::PgSession>,
}
fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given("Forge can record minimum compatible binary versions alongside applied schema migrations",|w,_|{
            let db=Database::new(true)?;
            w.before.push(db.query_from("forge_coding_worker"));
            let owner=db.runtime.block_on(db.cluster.connect("postgres"))?;
            db.sql(&owner,"BEGIN; SET LOCAL ROLE forge_agent_owner; SELECT pg_advisory_xact_lock(20261111,1); INSERT INTO forge_agent.schema_migrations(version,name) VALUES(10001,'test_additive'); COMMIT")?;
            w.before.push(db.query_from("forge_coding_worker"));
            w.cached=Some(db.open("forge_coding_worker")?);
            db.sql(&owner,"BEGIN; SET LOCAL ROLE forge_agent_owner; SELECT pg_advisory_xact_lock(20261111,1); INSERT INTO forge_agent.schema_migrations(version,name) VALUES(10002,'test_contract'); INSERT INTO forge_schema_api.binary_contracts VALUES(10002,2); COMMIT")?;
            w.db=Some(db);Ok(())
        })
        .when("an operator or failed rollout attempts to start an older binary incompatible with the current migration level",|w,_|{
            let db=w.db.as_ref().unwrap();
            w.after.push(db.query_from("forge_coding_worker"));
            let old=w.cached.as_mut().unwrap().call_scalar::<i32>("SELECT 42",&[]).map_err(|e|e.to_string()).and_then(|n|n.ok_or_else(||"missing result".into()));
            w.after.push(old);
            let peer=db.runtime.block_on(db.cluster.connect("forge_coding_worker"))?;
            w.compatible=Some(db.runtime.block_on(peer.query_one("SELECT forge_schema_api.admit(10002,2)",&[])).map_err(|e|e.to_string())?.get(0));
            Ok(())
        })
        .then("Forge refuses the unsafe binary downgrade and requires a forward repair release",|w,_|{
            ensure(w.before==[Ok(42),Ok(42)] && w.after.len()==2 && w.after.iter().all(|r|r.as_ref().is_err_and(|e|e.contains("forward binary repair"))) && w.compatible.as_deref()==Some("ready"),"old binary must stay compatible after expand, and be refused only after contract")
        })
        .given("PostgreSQL advisory locks can serialize migration execution across starting pods",|w,_|{
            w.db=Some(Database::new(false)?); Ok(())
        })
        .when("multiple role pods start alongside a pending migration",|w,_|{
            let db=w.db.as_ref().unwrap();
            let roles=["forge_coding_worker","forge_coding_reconciler"];
            let leader=db.runtime.block_on(db.cluster.connect("postgres"))?;
            db.sql(&leader,"BEGIN; SELECT pg_advisory_xact_lock(20261111,1)")?;
            let barrier=Barrier::new(3);
            thread::scope(|scope|->Result<(),String>{
                let apply=||{barrier.wait();db.cluster.apply_and_verify()};
                let a=scope.spawn(apply);
                let b=scope.spawn(apply);
                barrier.wait();
                for role in roles {w.before.push(db.query_from(role));}
                db.sql(&leader,"COMMIT")?;
                a.join().unwrap()?; b.join().unwrap()?;
                Ok(())
            })?;
            db.sql(&leader,"BEGIN; SELECT pg_advisory_xact_lock(20261111,1)")?;
            for role in roles {w.before.push(db.query_from(role));}
            db.sql(&leader,"COMMIT")?;
            for role in roles {w.after.push(db.query_from(role));}
            let row=db.runtime.block_on(leader.query_one("SELECT count(*), count(DISTINCT version),count(*) FILTER (WHERE version=73)::int FROM forge_agent.schema_migrations",&[])).map_err(|e|e.to_string())?;
            w.versions=Some((row.get(0),row.get(1),row.get(2)));
            Ok(())
        })
        .then("exactly one migration runner applies the DDL while peer pods hold readiness until the target schema version is committed",|w,_|{
            ensure(w.before.len()==4 && w.before[..2].iter().all(Result::is_err) && w.before[2..].iter().all(|r|r.as_ref().is_err_and(|e|e.contains("migration in progress"))) && w.after==[Ok(42),Ok(42)] && w.versions.is_some_and(|(all,distinct,admission)| all==distinct && admission==1),"concurrent applies must share history and neither peer may serve during migration")
        })
}
#[test]
#[ignore = "protected main requires disposable PostgreSQL 16"]
fn admitted_role_sessions_follow_committed_schema_and_abi() {
    assert!(
        pg16_available(),
        "protected rollout verification requires disposable PostgreSQL 16"
    );
    verify_scenarios(SOURCE, &steps(), &[DOWNGRADE, LEADERS]).unwrap();
}

#[test]
#[ignore = "protected main requires disposable PostgreSQL 16"]
fn a_migration_cannot_cross_a_live_business_transaction() {
    assert!(pg16_available());
    let db = Database::new(true).unwrap();
    let inspector = db.runtime.block_on(db.cluster.connect("postgres")).unwrap();
    let can_migrate = || {
        db.runtime
            .block_on(inspector.query_one("SELECT pg_try_advisory_xact_lock(20261111,1)", &[]))
            .unwrap()
            .get::<_, bool>(0)
    };
    let mut session = db.open("forge_agent").unwrap();
    thread::scope(|scope| {
        let (started, waiting) = std::sync::mpsc::sync_channel(1);
        let (resume, blocked) = std::sync::mpsc::sync_channel(1);
        let reader = scope.spawn(move || {
            session.in_tx(|tx| {
                let rows =
                    tx.call_scalar::<i64>("SELECT count(*) FROM forge_agent.workspace_sync", &[])?;
                started.send(rows).unwrap();
                blocked.recv().unwrap();
                Ok(())
            })
        });
        assert_eq!(waiting.recv().unwrap(), Some(0));
        let crossed = can_migrate();
        resume.send(()).unwrap();
        reader.join().unwrap().unwrap();
        assert!(
            !crossed,
            "exclusive migration crossed live workspace observation"
        );
    });
    assert!(can_migrate(), "reader retained its lock after commit");
}

#[path = "schema_rollout/preflight.rs"]
mod preflight;
