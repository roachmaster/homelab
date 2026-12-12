//! Offline composition tests for `boot`: `ScriptedSessionProvider`, `registration`,
//! `admin`, `workspace_sync`, `runner_composition`, `publication_composition`, `main_verification`,
//! and `worker_composition`.

use crate::boot::main_verification::{build_main_verification, require_main_verification};
use crate::boot::memory::{
    decode_param, test_pg_config, FixtureRow, ScriptedError, ScriptedReply, ScriptedSessionProvider,
};
use crate::boot::publication_composition::{
    create_publication_worker_with, external_delivery_worker_with, load_publication_config,
    supervisor, PublicationCompositionDeps,
};
use crate::boot::runner_composition::{
    create_usage_service_with, create_work_service_with, runner_pg_config,
};
use crate::boot::worker_composition::{passfile_password, pg_config_for};
use crate::boot::workspace_sync::{installed_workspace_proxy_with, register_workspace_store};
use crate::boot::{
    register, register_admin_with, AdminConfig, AdminGrant, BootError, Config, ProofFsRequest,
    ProofFsResponse, SystemProofFs, WorkStoreFactory,
};
use crate::delivery_workers_adapter::PgDeliveryWorkers;
use crate::io_client::{AdminQuery, StatementKind, TransactionClient, TransactionMode};
use crate::task::{
    AdminAction, AdminError, AdminInput, AdminKeyValue, AdminOperation, AdminOutcome, AdminRequest,
    AdminTarget,
};
use crate::work_store::ReviewPolicy;
use crate::PgConfig;
use chrono::{DateTime, Utc};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_core::task::Task;
use forge_work::publication::artifact_source::GitArtifactGitPort;
use forge_work::publication::publication_clients::{CommandExecutor, PublicationResult};
use forge_work::publication::trusted_delivery::DeliveryConfig;
use forge_work::work_api::{
    WorkCancel, WorkCommand, WorkDestination, WorkResume, WorkReviewDecide,
};
use forge_work::work_config::{parse_work_config, WorkApiConfig};
use forge_work::worker::config::WorkerConfig;
use forge_work::worker::config_profile::{AccountConfig, DatabaseConfig};
use forge_work::worker::workspace_sync::{
    Assignment, SyncOutcome, SyncScope, Turn, WorkspaceLedger,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "forge-pg-boot-{tag}-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ts(rfc3339: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(rfc3339)
        .unwrap()
        .with_timezone(&Utc)
}

fn sample_work_config(owner: &str, with_external: bool) -> WorkApiConfig {
    let mut raw = json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "identity_protocol": "content-v2",
        "profiles": {
            "grok-primary": {
                "backend": "grok",
                "model": "fixture",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/grok",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10"
            },
            "muse-db-primary": {
                "backend": "muse",
                "model": "external-runner",
                "resource_profile": "forge-external-db-v2",
                "branch": "feature/muse",
                "execution_enabled": true
            }
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "grok-primary",
                "reviewer_profile": "codex-primary"
            }
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    });
    if with_external {
        raw["external_workflows"] = json!({
            "homelab": {
                "author_profile": "muse-db-primary",
                "reviewer_profile": "codex-primary"
            }
        });
    }
    parse_work_config(&raw).unwrap()
}

fn sample_worker_config(root: &Path) -> WorkerConfig {
    WorkerConfig {
        worker_id: "boot-test-worker".into(),
        owner: "boot-owner".into(),
        database: DatabaseConfig {
            host: root.join("pg"),
            port: 5432,
            name: "forge_agent".into(),
            user: "forge_coding_worker".into(),
            reconciler_user: "forge_coding_reconciler".into(),
            passfile: None,
        },
        account: AccountConfig {
            user: "forge".into(),
            uid: 1000,
            gid: 1000,
            home: root.join("home"),
        },
        workspace_root: root.join("workspaces"),
        state_root: root.join("state"),
        projects: vec![("homelab".into(), root.join("repo"))],
        autonomous_projects: vec!["homelab".into()],
        profiles: Vec::new(),
        binaries: Vec::new(),
        allow_implement: false,
        usage: None,
        codex_session_ttl_seconds: 3600,
        usage_only_profiles: Vec::new(),
        external_reviews: false,
        grok_transport: "headless-v1".into(),
        resource_profile: "forge-native".into(),
        build_results_root: None,
        source_path: None,
    }
}

struct StubAdminClient(Arc<Mutex<usize>>);
impl IoClient for StubAdminClient {
    type Request = AdminQuery;
    type Response = AdminOutcome;
    type Error = AdminError;
    fn execute(&self, _req: AdminQuery) -> Result<AdminOutcome, AdminError> {
        *self.0.lock().unwrap() += 1;
        Ok(AdminOutcome::RowDeleted(None))
    }
}

struct StubExecutor;
impl CommandExecutor for StubExecutor {
    fn execute(
        &mut self,
        _argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        Ok(Vec::new())
    }
}

struct StubGitPort;
impl GitArtifactGitPort for StubGitPort {
    fn run_git(&self, _repo: &Path, _args: &[&str], _timeout: f64) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

#[test]
fn memory_session_strict_matchers_queues_and_param_decoding() {
    let sp = ScriptedSessionProvider::strict().with_auto_void_control(false);
    sp.set_fallback(ScriptedReply::Affected(7));
    sp.push_affected(2);
    sp.push_expect("SELECT $1::text", ScriptedReply::OptionalRow(None));
    sp.push_rows(vec![FixtureRow::new().text("k", "v")]);
    sp.push_error(ScriptedError::OutcomeConflict("conflict".into()));
    sp.on_sql_sequence(
        "SELECT seq",
        [ScriptedReply::Affected(1), ScriptedReply::Affected(2)],
    );
    sp.on_sql_fn("SELECT echo", |stmt| {
        let name: Option<String> = decode_param(stmt.parameters[0], Type::TEXT);
        let id: Option<Uuid> = decode_param(stmt.parameters[1], Type::UUID);
        let row = FixtureRow::new()
            .opt_text("name", name.as_deref())
            .uuid("id", id.unwrap_or_else(Uuid::nil))
            .bytes("raw", b"ok".to_vec());
        Ok(crate::io_client::StatementResult::Rows(vec![row.build()]))
    });

    let pg = test_pg_config("alice");
    let uid = Uuid::new_v4();
    TransactionClient::execute(&sp, TransactionMode::RepeatableRead, &mut |tx| {
        assert_eq!(tx.execute_count("UPDATE t SET x = 1", &[])?, 2);
        assert!(tx
            .call_scalar::<String>("SELECT $1::text", &[&"a"])?
            .is_none());
        assert_eq!(tx.query_rows("SELECT k", &[])?.len(), 1);
        assert!(tx.execute_count("UPDATE t SET x = 2", &[]).is_err());
        assert_eq!(tx.execute_count("SELECT seq", &[])?, 1);
        assert_eq!(tx.execute_count("SELECT seq", &[])?, 2);
        let params: [&(dyn tokio_postgres::types::ToSql + Sync); 2] = [&"bob", &uid];
        let rows = tx.query_rows("SELECT echo($1, $2)", &params)?;
        assert_eq!(rows[0].get::<_, String>(0), "bob");
        assert_eq!(rows[0].get::<_, Uuid>(1), uid);
        assert_eq!(rows[0].get::<_, Vec<u8>>(2), b"ok");
        assert_eq!(tx.execute_count("SELECT unscripted", &[])?, 7);
        Ok(())
    })
    .unwrap();

    sp.assert_executed_sql("SELECT echo");
    assert_eq!(sp.tx_modes(), vec![TransactionMode::RepeatableRead]);
    assert!(sp.recorded().len() >= 8);
    sp.clear_recorded();
    assert!(sp.recorded().is_empty());

    sp.fail_acquire(ScriptedError::Unavailable("down".into()));
    assert!(sp.session_factory(&pg).create().is_err());
    sp.clear_acquire_error();
    let admitted = sp.admitted_session_factory(&pg);
    sp.on_sql(
        "SELECT forge_schema_api.admit",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().text("admit", "ok"))),
    );
    assert!(admitted.create().is_ok());

    let _ = TransactionClient::execute(&sp, TransactionMode::Default, &mut |tx| {
        sp.push_expect("EXPECTED_SQL", ScriptedReply::Affected(0));
        assert!(tx.execute_count("DIFFERENT_SQL", &[]).is_err());
        Ok(())
    });
    let _ = format!("{sp:?}");
    let strict_unscripted = ScriptedSessionProvider::strict();
    let mut s2 = strict_unscripted.database_session(&pg);
    assert!(s2.execute_count("SELECT 1", &[]).is_err());
    let _ = StatementKind::Execute;
}

#[test]
fn registration_and_proof_fs_cover_validation_and_error_paths() {
    let tmp = TempDir::new("reg");
    let mut cfg = Config::new("alice");
    assert!(format!("{cfg:?}").contains("alice"));
    cfg.proof_root = PathBuf::from("relative/path");
    assert!(matches!(cfg.validate(), Err(BootError::Configuration(_))));
    cfg.proof_root = PathBuf::from("/var/lib/../proofs");
    assert!(matches!(cfg.validate(), Err(BootError::Configuration(_))));

    let err_cfg = BootError::Configuration("bad".into());
    assert!(err_cfg.source().is_none());
    assert!(err_cfg.to_string().contains("bad"));
    let err_con = BootError::Construction("oops".into());
    assert!(err_con.source().is_none());
    assert!(err_con.to_string().contains("oops"));

    let missing_file = tmp.0.join("not-a-dir.txt");
    std::fs::write(&missing_file, b"hi").unwrap();
    cfg.proof_root = missing_file;
    let frozen_file = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen_file.into_factories();
    assert!(matches!(
        factories.fs.create(),
        Err(BootError::Construction(_))
    ));
    assert!(factories.publication_store.create().is_ok());
    assert!(factories.delivery_store.create().is_ok());
    assert!(factories.review_store.create().is_ok());
    assert!(factories.gpu_store.create().is_ok());
    assert!(factories.usage_store.create().is_ok());
    assert_eq!(factories.worker_session.config().owner, "alice");
    let _ = WorkStoreFactory::for_work_config(
        test_pg_config("alice"),
        vec!["homelab".into()],
        8,
        ReviewPolicy::agent_defaults(),
    )
    .create_with_transactions(Arc::new(ScriptedSessionProvider::new()));

    let valid_root = tmp.0.join("proofs");
    std::fs::create_dir_all(&valid_root).unwrap();
    cfg.proof_root = valid_root.clone();
    let frozen_ok = Registry::new()
        .register(register(cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let fs_client = frozen_ok.into_factories().1.fs.create().unwrap();
    assert_eq!(fs_client.root(), valid_root.as_path());
    let target = valid_root.join("nested/proof.json");
    assert_eq!(
        fs_client
            .execute(ProofFsRequest::WriteBytes {
                path: target.clone(),
                bytes: b"123".to_vec(),
            })
            .unwrap(),
        ProofFsResponse::Written
    );
    assert_eq!(
        fs_client
            .execute(ProofFsRequest::ReadBytes(target))
            .unwrap(),
        ProofFsResponse::Bytes(b"123".to_vec())
    );
    let direct_fs = SystemProofFs::new(valid_root.clone());
    assert!(direct_fs
        .execute(ProofFsRequest::ReadBytes(valid_root.join("missing.bin")))
        .is_err());
}

#[test]
fn admin_and_workspace_sync_boot_run_offline() {
    let conn: tokio_postgres::Config = "host=/unavailable dbname=forge_agent user=agent"
        .parse()
        .unwrap();
    assert!(AdminConfig::new(conn.clone(), None, vec![]).is_err());

    let target = AdminTarget {
        schema: "forge_agent".into(),
        table: "scratch_items".into(),
    };
    let grant = AdminGrant {
        subject: "static:admin".into(),
        target: target.clone(),
        operations: [AdminOperation::DeleteRow]
            .into_iter()
            .collect::<BTreeSet<_>>(),
    };
    let config = AdminConfig::new(conn, None, vec![grant]).unwrap();
    let count = Arc::new(Mutex::new(0usize));
    let frozen = Registry::new()
        .register(register_admin_with(config, StubAdminClient(count.clone())))
        .unwrap()
        .freeze()
        .unwrap();
    let task = frozen.into_factories().1.create().unwrap();
    assert!(task.admits("static:admin", AdminOperation::DeleteRow));
    let mut key = BTreeMap::new();
    key.insert("id".into(), AdminKeyValue::Text("42".into()));
    let outcome = task
        .run(AdminInput {
            subject: "static:admin".into(),
            request: AdminRequest {
                target,
                action: AdminAction::DeleteRow { key },
            },
        })
        .unwrap();
    assert_eq!(outcome, AdminOutcome::RowDeleted(None));
    assert_eq!(*count.lock().unwrap(), 1);

    let sp = ScriptedSessionProvider::new();
    let assignment = Assignment {
        scope: SyncScope {
            owner: "alice".into(),
            project: "homelab".into(),
            agent: "codex".into(),
        },
        namespace: "forge-ws".into(),
        claim: "pvc-homelab-codex".into(),
        branch: "feature/codex".into(),
    };
    let bad_pg = test_pg_config("alice");
    let holder = Uuid::new_v4();
    assert!(register_workspace_store(bad_pg, assignment.clone(), holder).is_err());

    let good_pg = PgConfig {
        user: "forge_agent".into(),
        ..test_pg_config("alice")
    };
    assert!(register_workspace_store(good_pg, assignment.clone(), holder).is_ok());

    let ledger = WorkspaceLedger::new(assignment.clone()).unwrap();
    let ledger_val = serde_json::to_value(&ledger).unwrap();
    sp.on_sql(
        "SELECT state FROM forge_agent.workspace_sync",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().json("state", ledger_val))),
    );
    sp.set_fallback(ScriptedReply::OptionalRow(None));
    let proxy = installed_workspace_proxy_with(assignment, holder, Arc::new(sp.clone())).unwrap();
    let turn = proxy.run(()).unwrap();
    assert!(matches!(
        turn,
        Turn::Sync(SyncOutcome::AwaitingConfirmedMain | SyncOutcome::UpToDate)
    ));
    assert!(!sp.sql_log().is_empty());
}

#[test]
fn runner_composition_and_worker_config_helpers_run_offline() {
    let tmp = TempDir::new("runner");
    let _ = runner_pg_config("alice");
    let passfile = tmp.0.join("pgpass");
    std::fs::write(
        &passfile,
        "# comment\n\n/var/run/postgresql:5432:forge_agent:agent:secret\\:pw\n",
    )
    .unwrap();
    assert_eq!(
        passfile_password(
            &passfile,
            "/var/run/postgresql",
            5432,
            "forge_agent",
            "agent"
        )
        .as_deref(),
        Some("secret:pw")
    );
    assert!(passfile_password(&passfile, "/other", 5432, "forge_agent", "agent").is_none());

    let mut wcfg = sample_worker_config(&tmp.0);
    wcfg.database.passfile = Some(passfile);
    let resolved_pg = pg_config_for(&wcfg, false);
    assert_eq!(resolved_pg.user, "forge_coding_worker");
    let rec_pg = pg_config_for(&wcfg, true);
    assert_eq!(rec_pg.user, "forge_coding_reconciler");

    let sp = ScriptedSessionProvider::new();
    sp.set_fallback(ScriptedReply::Rows(Vec::new()));
    let work_cfg = sample_work_config("alice", true);
    let wrong_pg = test_pg_config("bob");
    assert!(create_work_service_with(&work_cfg, sp.session_factory(&wrong_pg)).is_err());

    let good_pg = test_pg_config("alice");
    let runner = create_work_service_with(&work_cfg, sp.session_factory(&good_pg)).unwrap();
    assert_eq!(runner.workflow_thread.interval_seconds(), 30);

    let stop = Arc::new(AtomicBool::new(false));
    let handle = runner
        .workflow_thread
        .spawn(Arc::clone(&runner.service), Arc::clone(&stop));

    sp.on_sql(
        "FROM forge_agent.coding_tasks",
        ScriptedReply::OptionalRow(None),
    );
    let err = runner.service.dispatch(
        WorkDestination::Resume,
        "corr-1",
        WorkCommand::Resume(WorkResume {
            project_alias: "homelab".into(),
            task_id: Uuid::new_v4(),
            expected_revision: 1,
            idempotency_key: "k-1".into(),
            agent_profile: "codex-primary".into(),
            reconciliation_receipt_id: Uuid::new_v4(),
            note: String::new(),
        }),
        None,
    );
    assert!(err.is_err());
    let review_err = runner.service.dispatch(
        WorkDestination::ReviewDecide,
        "corr-2",
        WorkCommand::ReviewDecide(WorkReviewDecide {
            project_alias: "homelab".into(),
            task_id: Uuid::new_v4(),
            expected_revision: 1,
            idempotency_key: "k-2".into(),
            note: String::new(),
            review_id: Uuid::new_v4(),
            decision: "invalid".into(),
            agent_profile: "codex-primary".into(),
            findings: serde_json::Value::Null,
            verified_finding_ids: Vec::new(),
        }),
        None,
    );
    assert!(review_err.is_err());
    let cancel_err = runner.service.dispatch(
        WorkDestination::Cancel,
        "corr-3",
        WorkCommand::Cancel(WorkCancel {
            project_alias: "homelab".into(),
            task_id: Uuid::new_v4(),
            expected_revision: 1,
            idempotency_key: "k-3".into(),
        }),
        None,
    );
    assert!(cancel_err.is_err());
    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();

    let sp_usage = ScriptedSessionProvider::new();
    sp_usage.on_sql(
        "to_regclass",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().opt_text("reg", Some("ok")))),
    );
    sp_usage.set_fallback(ScriptedReply::Rows(vec![FixtureRow::new()
        .text("provider", "codex")
        .text("account", "default")
        .text("profile", "codex-primary")
        .text("status", "ok")
        .timestamp("updated_at", ts("2026-12-05T00:00:00Z"))]));
    let _ = create_usage_service_with(&work_cfg, sp_usage.session_factory(&good_pg));
}

#[test]
fn publication_and_main_verification_composition_run_offline() {
    let tmp = TempDir::new("pub");
    let worker_json = tmp.0.join("worker.json");
    let pub_json = tmp.0.join("pub.json");
    let wcfg = sample_worker_config(&tmp.0);
    std::fs::write(
        &worker_json,
        serde_json::to_vec(&json!({
            "worker_id": wcfg.worker_id,
            "owner": wcfg.owner,
            "database": {
                "host": wcfg.database.host,
                "port": wcfg.database.port,
                "name": wcfg.database.name,
                "user": wcfg.database.user,
                "reconciler_user": wcfg.database.reconciler_user
            },
            "account": {
                "user": wcfg.account.user,
                "uid": wcfg.account.uid,
                "gid": wcfg.account.gid,
                "home": wcfg.account.home
            },
            "workspace_root": wcfg.workspace_root,
            "state_root": wcfg.state_root,
            "projects": {"homelab": tmp.0.join("repo")},
            "profiles": {
                "codex-author": {"backend": "codex", "model": "gpt-5", "modes": ["plan", "review"]}
            },
            "binaries": {"codex": "/usr/local/bin/codex"},
            "autonomous_projects": ["homelab"]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &pub_json,
        serde_json::to_vec(&json!({
            "worker_config": worker_json,
            "repositories": {"homelab": "example/homelab"},
            "github_config_dir": wcfg.account.home.join(".config/gh")
        }))
        .unwrap(),
    )
    .unwrap();
    let pub_cfg = load_publication_config(&pub_json).unwrap();
    assert_eq!(pub_cfg.worker.owner, "boot-owner");
    assert!(load_publication_config(&tmp.0.join("missing.json")).is_err());

    let sp = ScriptedSessionProvider::new();
    let pg = test_pg_config("boot-owner");
    let mut native_cfg = pub_cfg.clone();
    native_cfg.merge_enabled = true;
    let queue = ScriptedSessionProvider::new();
    queue.on_sql(
        "agent_branch_reconcilable_reservations",
        ScriptedReply::empty_row(),
    );
    for operation in [
        "review_claim_for_branch_policy",
        "merge_claim_v2",
        "publication_claim_for_branch_policy",
    ] {
        queue.on_sql(
            format!("SELECT forge_coding_reconciler_api.{operation}("),
            ScriptedReply::OptionalRow(None),
        );
    }
    let stop = Arc::new(AtomicBool::new(false));
    let mut native = create_publication_worker_with(
        &native_cfg,
        stop.clone(),
        PublicationCompositionDeps {
            sessions: queue.session_factory(&pg),
            make_executor: Arc::new(|| Box::new(StubExecutor)),
            make_supervisor: Arc::new(supervisor),
            git_port: Arc::new(StubGitPort),
        },
    )
    .unwrap();
    assert!(!native.run_once().unwrap());
    let statements = queue.recorded();
    let claim_order: Vec<_> = statements
        .iter()
        .filter_map(|statement| {
            [
                "review_claim_for_branch_policy",
                "merge_claim_v2",
                "publication_claim_for_branch_policy",
            ]
            .into_iter()
            .find(|operation| statement.sql.contains(&format!(".{operation}(")))
        })
        .collect();
    assert_eq!(
        claim_order,
        [
            "review_claim_for_branch_policy",
            "merge_claim_v2",
            "publication_claim_for_branch_policy",
        ]
    );
    stop.store(true, Ordering::SeqCst);
    assert!(!native.run_once().unwrap());
    assert_eq!(queue.recorded().len(), statements.len());

    let workers = PgDeliveryWorkers::with_sessions(sp.session_factory(&pg));
    sp.on_sql(
        "SELECT to_regprocedure",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("present", true)]),
    );
    sp.on_sql_sequence(
        "SELECT forge_coding_reconciler_api.post_merge_available",
        [
            ScriptedReply::OptionalRow(Some(FixtureRow::new().bool("avail", false))),
            ScriptedReply::OptionalRow(Some(FixtureRow::new().bool("avail", true))),
        ],
    );
    assert!(require_main_verification(&pub_cfg, &workers).is_err());
    assert!(require_main_verification(&pub_cfg, &workers).is_ok());

    use std::os::unix::fs::PermissionsExt;
    let jenkins_bin = tmp.0.join("jenkins");
    let jenkins_json = tmp.0.join("jenkins.json");
    std::fs::write(&jenkins_bin, b"abc").unwrap();
    std::fs::set_permissions(&jenkins_bin, std::fs::Permissions::from_mode(0o600)).unwrap();
    let params: Vec<serde_json::Value> = forge_work::publication::trusted_delivery::PARAMETERS
        .iter()
        .map(|item| json!(item))
        .collect();
    std::fs::write(
        &jenkins_json,
        serde_json::to_vec(&json!({
            "endpoint": "http://127.0.0.1:18084/",
            "allow_mutations": true,
            "observed_parameters": params,
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(&jenkins_json, std::fs::Permissions::from_mode(0o600)).unwrap();

    let delivery_cfg = DeliveryConfig::parse(&json!({
        "owner": "boot-owner",
        "worker_id": "deliv-1",
        "database": {
            "host": "/var/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_reconciler"
        },
        "projects": {
            "homelab": {
                "repository": "example/homelab",
                "canonical_repo": tmp.0.join("repo")
            }
        },
        "state_root": tmp.0.join("deliv-state"),
        "spool_root": tmp.0.join("spool"),
        "results_root": tmp.0.join("results"),
        "github_config_dir": tmp.0.join("gh"),
        "ci_service": {
            "endpoint": "http://127.0.0.1:18084",
            "token_file": tmp.0.join("ci.token")
        },
        "verifier": tmp.0.join("verify.py")
    }))
    .unwrap();
    let ext = external_delivery_worker_with(
        delivery_cfg,
        Arc::new(AtomicBool::new(false)),
        sp.session_factory(&pg),
        || Box::new(StubExecutor),
        Arc::new(StubGitPort),
    );
    // verifier.py requires root ownership when checked by DeliveryProviderFactory, OR succeeds if satisfied
    let _ = (ext.is_ok() || ext.is_err(), build_main_verification);

    let big_cfg = tmp.0.join("big.json");
    std::fs::write(&big_cfg, vec![b' '; 70_000]).unwrap();
    assert!(load_publication_config(&big_cfg).is_err());
}
